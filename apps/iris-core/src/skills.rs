use crate::{core::Core, reminders, storage::Turn};
use chrono::{DateTime, Local, Utc};
use reminder_intent::Request;

#[path = "reminder_intent.rs"]
mod reminder_intent;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

#[path = "search_plan.rs"]
mod search_plan;

pub struct Skills<'a> {
    pub core: &'a Core,
    pub turn: &'a Turn,
    pub cancel: &'a CancellationToken,
    pub web: bool,
    query: Option<String>,
    reminder: Option<(String, DateTime<Utc>)>,
    pub answer: Option<LocalAnswer>,
}

pub struct LocalAnswer {
    pub text: String,
    pub metadata: Value,
}

impl LocalAnswer {
    fn new(name: &str, status: &str, text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            metadata: json!({"name":name, "status":status}),
        }
    }
}

// Only strip forms of address at the beginning. A command in a quote or
// following a negation must never be treated as a direct instruction.
pub(super) fn command_body(lower: &str) -> &str {
    let mut rest = lower.trim();
    while let Some((word, tail)) = rest.split_once(|c: char| c.is_whitespace() || c == ',') {
        if !matches!(
            word,
            "ирис" | "iris" | "пожалуйста" | "можешь" | "можете" | "ты" | "please"
        ) {
            break;
        }
        rest = tail.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
    }
    rest.strip_prefix("can you ")
        .or_else(|| rest.strip_prefix("could you "))
        .unwrap_or(rest)
}

impl<'a> Skills<'a> {
    pub fn new(
        core: &'a Core,
        turn: &'a Turn,
        cancel: &'a CancellationToken,
        s: &Value,
        document: bool,
        program: bool,
    ) -> Self {
        let mut answer = None;
        let mut reminder = None;
        if program {
            answer = Some(LocalAnswer::new(
                "open_program",
                "requested",
                "Проверь выбор программы и подтверди запуск в окне Ирис.",
            ));
        } else if !document
            && let Some(request) = reminder_intent::parse(&turn.user.content, Local::now())
        {
            match request {
                _ if s["reminders_enabled"] != true => {
                    answer = Some(LocalAnswer::new(
                        "create_reminder",
                        "disabled",
                        "Напоминания выключены. Их можно включить в разделе «Навыки».",
                    ));
                }
                Request::Clarify => {
                    answer = Some(LocalAnswer::new(
                        "create_reminder",
                        "clarify",
                        "О чём и когда напомнить? Скажи, например, «напомни через пять минут проверить почту».",
                    ));
                }
                Request::Create(title, due) => reminder = Some((title, due)),
            }
        }
        let web = !document
            && answer.is_none()
            && reminder.is_none()
            && s["web_search_provider"] == "deepseek"
            && s["web_search_free_only"] == false
            && s["memory_incognito"] == false
            && matches!(
                crate::environment::Environment::intent(&turn.user.content, s),
                Some(crate::environment::Intent::Search { .. })
            );
        Self {
            core,
            turn,
            cancel,
            web,
            query: None,
            reminder,
            answer,
        }
    }

    pub fn local(&self) -> bool {
        self.answer.is_some() || self.reminder.is_some()
    }

    pub fn requires_call(&self) -> bool {
        self.reminder.is_some()
    }

    pub async fn resolve_local(&mut self) {
        if self.local() || self.cancel.is_cancelled() {
            return;
        }
        if let Some((status, text, id)) =
            crate::coding::chat_action(self.core, self.turn, self.cancel).await
        {
            let mut answer = LocalAnswer::new("coding-agent", status, text);
            if let Some(id) = id {
                answer.metadata["coding_task_id"] = json!(id);
            }
            self.web = false;
            self.answer = Some(answer);
        }
    }

    pub async fn resolve_search(
        &mut self,
        provider: &crate::provider::Provider,
        settings: &Value,
        messages: &[Value],
    ) {
        if self.local() || self.cancel.is_cancelled() {
            return;
        }
        if let Some(query) =
            search_plan::resolve(self, provider, settings, messages, self.web, self.cancel).await
        {
            self.web = true;
            self.query = Some(query);
        }
    }

    pub fn external_search(&mut self, data: &Value) -> Option<Value> {
        let results = data["results"].as_array()?;
        let provider = data["provider"].as_str()?;
        let sources = source_list(results.iter(), provider);
        let (status, error) = match data["status"].as_str() {
            Some("ok") if !sources.is_empty() => ("ok", None),
            Some("empty") => (
                "empty",
                Some("Поиск не нашёл источников. Уточни, что поискать."),
            ),
            Some("missing_key") => (
                "missing_key",
                Some(
                    "Для поиска через Tavily нужен ключ. Добавь его или выбери открытые источники в разделе «Навыки».",
                ),
            ),
            _ => (
                "error",
                Some("Не удалось получить результаты поиска. Попробуй ещё раз позже."),
            ),
        };
        if let Some(text) = error {
            self.answer = Some(LocalAnswer::new("web_search", status, text));
        }
        Some(
            json!({"provider":provider,"mode":"web","reason":"external","searched_at":crate::now(),
            "cached":false,"status":if status == "missing_key" {"error"} else {status},"sources":sources}),
        )
    }

    pub fn register(&self, body: &mut Value) {
        if self.web {
            let msgs = body["messages"].as_array_mut().unwrap();
            // Server-side search has a narrower scope than the chat provider.
            // Keep the system rules and explicit query, excluding history and private recall.
            if msgs.len() > 2 {
                msgs.drain(1..msgs.len() - 1);
            }
            while msgs.get(1).is_some_and(|v| v["role"] == "assistant") {
                msgs.remove(1);
            }
            if let Some(query) = &self.query {
                if let Some(last) = msgs.last_mut() {
                    last["content"] = json!(format!(
                        "Выполни веб-поиск и проверь по источникам: {query}"
                    ));
                }
            }
            msgs.insert(
                1,
                json!({"role":"system","content":concat!(include_str!("web.txt")," ")}),
            );
            msgs.push(json!({"role":"system","content":format!("Текущая дата UTC: {}",Utc::now().date_naive())}));
            body["tools"] = json!([{"type":"deepseek_web_search"},{"type":"deepseek_read_url"}]);
            body.as_object_mut().unwrap().remove("response_format");
        } else if let Some((title, due)) = &self.reminder {
            // Validate one complete tool call before streaming any visible text or audio.
            body["stream"] = json!(false);
            body.as_object_mut().unwrap().remove("stream_options");
            body["tools"] = json!([{"type":"function","function":{"name":"create_reminder","description":"Создай напоминание по явному запросу пользователя. Подтверди только после получения результата.","parameters":{"type":"object","properties":{"title":{"type":"string","enum":[title]},"due_at":{"type":"string","enum":[due.to_rfc3339()]}},"required":["title","due_at"],"additionalProperties":false}}}]);
            body["tool_choice"] = json!({"type":"function","function":{"name":"create_reminder"}});
            body.as_object_mut().unwrap().remove("response_format");
        }
    }
    pub async fn invoke(&self, call: &Value) -> Option<Value> {
        let (title, due) = self.reminder.clone()?;
        let args: Value = serde_json::from_str(call["function"]["arguments"].as_str()?).ok()?;
        if call["type"] != "function"
            || call["function"]["name"] != "create_reminder"
            || args.as_object()?.len() != 2
            || args["title"] != title
            || args["due_at"] != due.to_rfc3339()
            || self.cancel.is_cancelled()
        {
            return None;
        }
        let key = self.turn.user.id.clone();
        let cancel = self.cancel.clone();
        let local = due.with_timezone(&Local).to_rfc3339();
        let local_time = local.clone();
        let result = self
            .core
            .store
            .call(move |p| {
                if cancel.is_cancelled() || p.settings.public()["reminders_enabled"] != true {
                    return Ok(None);
                }
                Ok(reminders::create(&p.db, &title, &local_time, "", Some(&key)).ok())
            })
            .await
            .ok()
            .flatten();
        if let Some(item) = result {
            self.core.events.publish(
                "reminder.created",
                "info",
                "Напоминание сохранено",
                item.clone(),
            );
            self.core.reminder_wake.notify_one();
            Some(
                json!({"status":"scheduled","id":item["id"],"title":item["title"],"due_at":item["due_at"],"due_local":local,"timezone_label":item["timezone_label"]}),
            )
        } else {
            Some(json!({"status":"failed"}))
        }
    }
}

pub fn sources(message: &Value) -> Value {
    let citations = message["annotations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| a["type"] == "url_citation")
        .map(|a| &a["url_citation"]);
    let calls = message["server_tool_calls"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|step| step["calls"].as_array().into_iter().flatten());
    let completed = calls.clone().any(|call| call["status"] == "completed");
    let results = calls.flat_map(|call| {
        call["sources"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(call.get("page"))
    });
    let sources = source_list(citations.chain(results), "deepseek_native");
    json!({"provider":"deepseek_native","mode":"web","reason":"builtin","searched_at":crate::now(),"cached":false,"status":if !sources.is_empty(){"ok"}else if completed{"empty"}else{"error"},"sources":sources})
}

fn source_list<'a>(items: impl Iterator<Item = &'a Value>, provider: &str) -> Vec<Value> {
    let mut sources = Vec::new();
    for citation in items {
        if sources.len() == 16 {
            break;
        }
        let Some(url) = citation["url"]
            .as_str()
            .and_then(|s| reqwest::Url::parse(s).ok())
        else {
            continue;
        };
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.host().is_none()
            || sources.iter().any(|s: &Value| s["url"] == url.as_str())
        {
            continue;
        }
        let title = citation["title"]
            .as_str()
            .unwrap_or(url.as_str())
            .chars()
            .take(200)
            .collect::<String>();
        sources.push(json!({"id":format!("S{}",sources.len()+1),"url":url.as_str(),"title":title,"provider":provider,"page_status":"snippet","published_at":"","evidence":""}));
    }
    sources
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_results_keep_unique_safe_links() {
        let data = sources(&json!({
            "annotations":[{"type":"url_citation","url_citation":{"url":"https://example.org/a"}}],
            "server_tool_calls":[{"calls":[{"status":"completed","sources":[{"url":"https://example.org/a"},{"url":"file:///bad"}],"page":{"url":"https://example.org/b"}}]}]
        }));
        assert_eq!(data["sources"].as_array().unwrap().len(), 2);
        assert_eq!(data["sources"][1]["url"], "https://example.org/b");
        assert_eq!(sources(&json!({}))["status"], "error");
        assert_eq!(
            sources(&json!({"server_tool_calls":[{"calls":[{"status":"completed"}]}]}))["status"],
            "empty"
        );
    }
}
