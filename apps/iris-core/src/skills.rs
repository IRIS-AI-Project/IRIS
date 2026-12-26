use crate::{core::Core, reminders, storage::Turn};
use chrono::{DateTime, Duration, Utc};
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
    pub reminder: Option<(String, DateTime<Utc>)>,
}

// Resolve the deadline from the actual request. The model cannot select an
// arbitrary time, smuggle in another title, or issue a second action.
fn requested(text: &str) -> Option<(String, DateTime<Utc>)> {
    let lower = text.trim().to_lowercase();
    let tail = lower
        .strip_prefix("ирис, ")
        .or_else(|| lower.strip_prefix("iris, "))
        .unwrap_or(&lower);
    let prefix_tail = [
        "напомни мне ",
        "напомни ",
        "напомните мне ",
        "напомните ",
        "remind me ",
    ]
    .iter()
    .find_map(|prefix| tail.strip_prefix(prefix))?;

    let (due, title_raw) = if let Some(rest) = prefix_tail
        .strip_prefix("через полчаса ")
        .or_else(|| prefix_tail.strip_prefix("через пол часа "))
        .or_else(|| prefix_tail.strip_prefix("in half an hour "))
    {
        (Utc::now() + Duration::minutes(30), rest.to_owned())
    } else if let Some(rest) = prefix_tail
        .strip_prefix("через ")
        .or_else(|| prefix_tail.strip_prefix("in "))
    {
        let mut parts = rest.split_whitespace();
        let n = parts
            .next()?
            .parse::<i64>()
            .ok()
            .filter(|n| (1..=100000).contains(n))?;
        let duration = match parts.next()?.trim_end_matches(',') {
            "минуту" | "минуты" | "минут" | "мин" | "minutes" | "minute" => {
                Duration::minutes(n)
            }
            "час" | "часа" | "часов" | "hours" | "hour" => Duration::hours(n),
            "день" | "дня" | "дней" | "day" | "days" => Duration::days(n),
            _ => return None,
        };
        if duration > Duration::days(366 * 5) {
            return None;
        }
        (Utc::now() + duration, parts.collect::<Vec<_>>().join(" "))
    } else if let Some(rest) = prefix_tail.strip_prefix("завтра в ") {
        let mut parts = rest.split_whitespace();
        let time_token = parts.next()?.trim_end_matches(',');
        let (hh, mm) = parse_hh_mm(time_token)?;
        let now_local = chrono::Local::now();
        let tomorrow = (now_local + chrono::Duration::days(1)).date_naive();
        let naive = tomorrow.and_hms_opt(hh, mm, 0)?;
        let due_utc = chrono::TimeZone::from_local_datetime(&chrono::Local, &naive)
            .single()
            .map(|d| d.with_timezone(&Utc))
            .unwrap_or_else(|| Utc::now() + Duration::hours(24));
        (due_utc, parts.collect::<Vec<_>>().join(" "))
    } else if let Some(rest) = prefix_tail.strip_prefix("в ") {
        let mut parts = rest.split_whitespace();
        let time_token = parts.next()?.trim_end_matches(',');
        if !time_token.contains(':') {
            return None;
        }
        let (hh, mm) = parse_hh_mm(time_token)?;
        let now_local = chrono::Local::now();
        let mut naive = now_local.date_naive().and_hms_opt(hh, mm, 0)?;
        if naive <= now_local.naive_local() {
            naive += chrono::Duration::days(1);
        }
        let due_utc = chrono::TimeZone::from_local_datetime(&chrono::Local, &naive)
            .single()
            .map(|d| d.with_timezone(&Utc))
            .unwrap_or_else(|| Utc::now() + Duration::hours(1));
        (due_utc, parts.collect::<Vec<_>>().join(" "))
    } else {
        return None;
    };

    let title = title_raw.trim().to_owned();
    if title.is_empty()
        || title.chars().count() > 500
        || title.contains("не напоминай")
        || title.contains("отмена")
    {
        return None;
    }
    Some((title, due))
}

fn parse_hh_mm(token: &str) -> Option<(u32, u32)> {
    let mut it = token.split(':');
    let h = it.next()?.parse::<u32>().ok()?;
    let m = match it.next() {
        Some(ms) => ms.parse::<u32>().ok()?,
        None => 0,
    };
    if it.next().is_some() || h > 23 || m > 59 {
        return None;
    }
    Some((h, m))
}
impl<'a> Skills<'a> {
    pub fn new(
        core: &'a Core,
        turn: &'a Turn,
        cancel: &'a CancellationToken,
        s: &Value,
        document: bool,
    ) -> Self {
        let text = turn.user.content.to_lowercase();
        let reminder = if !document && s["reminders_enabled"] == true {
            requested(&text)
        } else {
            None
        };
        let web = !document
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
        }
    }
    pub async fn resolve_search(
        &mut self,
        provider: &crate::provider::Provider,
        settings: &Value,
        messages: &[Value],
    ) {
        if self.reminder.is_some() {
            return;
        }
        if let Some(query) =
            search_plan::resolve(self, provider, settings, messages, self.web, self.cancel).await
        {
            self.web = true;
            self.query = Some(query);
        }
    }

    pub fn register(&self, body: &mut Value, live: bool) {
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
        } else if !live && let Some((title, due)) = &self.reminder {
            body["tools"] = json!([{"type":"function","function":{"name":"create_reminder","description":"Создай напоминание по явному запросу пользователя. Подтверди только после получения результата.","parameters":{"type":"object","properties":{"title":{"type":"string","enum":[title]},"due_at":{"type":"string","enum":[due.to_rfc3339()]}},"required":["title","due_at"],"additionalProperties":false}}}]);
            body["tool_choice"] = json!({"type":"function","function":{"name":"create_reminder"}});
            body.as_object_mut().unwrap().remove("response_format");
        }
    }
    pub async fn invoke(&self, call: &Value) -> Option<Value> {
        let (title, due) = self.reminder.clone()?;
        let args: Value = serde_json::from_str(call["function"]["arguments"].as_str()?).ok()?;
        if call["function"]["name"] != "create_reminder"
            || args["title"] != title
            || args["due_at"] != due.to_rfc3339()
            || self.cancel.is_cancelled()
        {
            return None;
        }
        let key = self.turn.user.id.clone();
        let cancel = self.cancel.clone();
        let result = self
            .core
            .store
            .call(move |p| {
                if cancel.is_cancelled() || p.settings.public()["reminders_enabled"] != true {
                    return Ok(None);
                }
                Ok(reminders::create(&p.db, &title, &due.to_rfc3339(), "UTC", Some(&key)).ok())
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
                json!({"status":"scheduled","id":item["id"],"title":item["title"],"due_at":item["due_at"],"timezone_label":"UTC","relative":true}),
            )
        } else {
            Some(json!({"status":"failed"}))
        }
    }
}

pub fn sources(message: &Value) -> Value {
    let mut sources = Vec::new();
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
    for citation in citations.chain(results) {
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
        sources.push(json!({"id":format!("S{}",sources.len()+1),"url":url.as_str(),"title":title,"provider":"deepseek_native","page_status":"snippet","published_at":"","evidence":""}));
    }
    json!({"provider":"deepseek_native","mode":"web","reason":"builtin","searched_at":crate::now(),"cached":false,"status":if !sources.is_empty(){"ok"}else if completed{"empty"}else{"error"},"sources":sources})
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

    #[test]
    fn explicit_only() {
        assert!(requested("не напомни через 5 минут тест").is_none());
        assert!(requested("напомни через 5 минут").is_none());
        assert!(requested("«напомни через 5 минут тест»").is_none());
        assert_eq!(
            requested("Напомни мне через 5 минут полить цветы")
                .unwrap()
                .0,
            "полить цветы"
        );
    }
}
