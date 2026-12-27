use anyhow::{Context, Result, bail};
use futures_util::StreamExt;
use reqwest::{Client, Url, redirect::Policy};
use serde_json::{Value, json};
use std::{fmt, time::Duration};

use crate::{config::ProviderLimits, core::ErrorKind};

const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MAX_EVENT_BYTES: usize = 256 * 1024;
const MAX_REPLY_BYTES: usize = 64 * 1024;
const WEB_SEARCH_FAILURE_REPLY: &str =
    "Поиск не удалось подтвердить, поэтому я не буду угадывать. Попробуй попросить ещё раз.";

// Exact snapshots of character_json_prompt and character_live_prompt. Checked against Python.
const LIVE_PROTOCOL: &str = include_str!("live.txt");
const JSON_PROTOCOL: &str = include_str!("json.txt");
const MEMORY_PROTOCOL: &str = include_str!("memory.txt");

#[derive(Clone)]
pub struct Provider {
    client: Client,
    endpoint: Url,
    pub model: String,
    key: Option<String>,
    local: bool,
    limits: ProviderLimits,
}

pub struct Reply {
    pub text: String,
    pub candidates: Value,
    pub companion: Value,
    pub opinion: Option<Value>,
    pub continuity: Option<Value>,
    pub dialogue_style: Option<String>,
    pub usage: Option<Value>,
}

#[derive(Debug, Clone, Copy)]
pub struct ProviderError {
    pub kind: ErrorKind,
    pub message: &'static str,
}

impl fmt::Display for ProviderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.message)
    }
}

impl std::error::Error for ProviderError {}

fn invalid_response() -> ProviderError {
    ProviderError {
        kind: ErrorKind::Provider,
        message: "Некорректный ответ модели",
    }
}

fn append_stream_metadata(message: &mut Value, delta: &Value) {
    for field in ["annotations", "server_tool_calls"] {
        if let Some(items) = delta[field].as_array() {
            if message[field].is_null() {
                message[field] = json!([]);
            }
            if let Some(target) = message[field].as_array_mut() {
                target.extend(items.iter().cloned());
            }
        }
    }
}

fn verified_web_reply(generated: &str, search: &Value) -> String {
    if matches!(search["status"].as_str(), Some("ok" | "empty")) && !generated.trim().is_empty() {
        generated.trim().to_owned()
    } else {
        WEB_SEARCH_FAILURE_REPLY.to_owned()
    }
}

fn transport_error() -> ProviderError {
    ProviderError {
        kind: ErrorKind::Provider,
        message: "Не удалось связаться с моделью",
    }
}

impl Provider {
    pub fn new(
        base_url: &str,
        model: String,
        key: Option<String>,
        limits: ProviderLimits,
    ) -> Result<Self> {
        let mut endpoint = Url::parse(base_url).context("Invalid model endpoint")?;
        let local = matches!(
            endpoint.host_str(),
            Some("localhost" | "127.0.0.1" | "[::1]")
        );
        if (endpoint.scheme() != "https" && !(endpoint.scheme() == "http" && local))
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
        {
            bail!(
                "Model endpoint must be HTTPS or a local HTTP endpoint without credentials or query"
            );
        }
        let path = format!("{}/chat/completions", endpoint.path().trim_end_matches('/'));
        endpoint.set_path(&path);
        let mut client = Client::builder()
            .redirect(Policy::none())
            .timeout(Duration::from_secs(limits.timeout_seconds))
            .connect_timeout(Duration::from_secs(15));
        if local {
            client = client.no_proxy();
        }
        let client = client
            .build()
            .context("Could not initialize model client")?;
        Ok(Self {
            client,
            endpoint,
            model,
            key,
            local,
            limits,
        })
    }

    pub fn is_local(&self) -> bool {
        self.local
    }

    pub async fn structured(
        &self,
        messages: Vec<Value>,
        max_tokens: u32,
    ) -> std::result::Result<Value, ProviderError> {
        let (val, _, _) = self.structured_raw(messages, max_tokens).await?;
        Ok(val)
    }

    pub async fn structured_raw(
        &self,
        messages: Vec<Value>,
        max_tokens: u32,
    ) -> std::result::Result<(Value, Option<Value>, String), ProviderError> {
        let mut request=self.client.post(self.endpoint.clone()).json(&json!({"model":self.model,"messages":messages,"max_tokens":max_tokens.min(16384),"stream":false,"thinking":{"type":"disabled"},"response_format":{"type":"json_object"}}));
        if let Some(key) = self.key.as_deref().filter(|s| !s.trim().is_empty()) {
            request = request.bearer_auth(key)
        } else if !self.local {
            return Err(transport_error());
        }
        let mut response = request
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|_| transport_error())?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| transport_error())? {
            if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
                return Err(invalid_response());
            }
            bytes.extend_from_slice(&chunk);
        }
        let v: Value = serde_json::from_slice(&bytes).map_err(|_| invalid_response())?;
        let choice = &v["choices"][0];
        if choice["finish_reason"] != "stop" {
            return Err(invalid_response());
        }
        let content = choice["message"]["content"]
            .as_str()
            .ok_or_else(invalid_response)?;
        let parsed = extract_json(content).ok_or_else(invalid_response)?;
        let usage = v.get("usage").filter(|u| !u.is_null()).cloned();
        Ok((parsed, usage, content.to_owned()))
    }

    pub async fn structured_text(
        &self,
        messages: Vec<Value>,
        max_tokens: u32,
    ) -> std::result::Result<(String, Option<Value>), ProviderError> {
        let mut request=self.client.post(self.endpoint.clone()).json(&json!({"model":self.model,"messages":messages,"max_tokens":max_tokens.min(16384),"stream":false,"thinking":{"type":"disabled"},"response_format":{"type":"json_object"}}));
        if let Some(key) = self.key.as_deref().filter(|s| !s.trim().is_empty()) {
            request = request.bearer_auth(key)
        } else if !self.local {
            return Err(transport_error());
        }
        let mut response = request
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|_| transport_error())?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| transport_error())? {
            if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
                return Err(invalid_response());
            }
            bytes.extend_from_slice(&chunk);
        }
        let v: Value = serde_json::from_slice(&bytes).map_err(|_| invalid_response())?;
        let choice = &v["choices"][0];
        if choice["finish_reason"] != "stop" {
            return Err(invalid_response());
        }
        let content = choice["message"]["content"]
            .as_str()
            .ok_or_else(invalid_response)?
            .to_owned();
        let usage = v.get("usage").filter(|u| !u.is_null()).cloned();
        Ok((content, usage))
    }
    pub async fn generate<F>(
        &self,
        messages: Vec<Value>,
        live: bool,
        memory: bool,
        skills: &crate::skills::Skills<'_>,
        mut on_delta: F,
    ) -> std::result::Result<Reply, ProviderError>
    where
        F: FnMut(&str, &Value) + Send,
    {
        if let Some(answer) = &skills.answer {
            return Ok(local_reply(
                answer.text.clone(),
                answer.metadata.clone(),
                &mut on_delta,
            ));
        }
        let mut receipt = None;
        let mut started = false;
        let result = self
            .generate_response(
                messages,
                live,
                memory,
                skills,
                &mut receipt,
                |text, meta| {
                    started |= !text.is_empty();
                    on_delta(text, meta);
                },
            )
            .await;
        // Never repeat a side effect to recover a missing final answer.
        if skills.requires_call() && result.is_err() && !started && !skills.cancel.is_cancelled() {
            let text = if receipt.is_some() {
                "Напоминание сохранено."
            } else {
                "Не удалось сохранить напоминание. Проверь подключение и настройки напоминаний."
            };
            let meta =
                receipt.unwrap_or_else(|| json!({"name":"create_reminder","status":"failed"}));
            return Ok(local_reply(text.into(), meta, &mut on_delta));
        }
        result
    }

    async fn generate_response<F>(
        &self,
        mut messages: Vec<Value>,
        live: bool,
        memory: bool,
        skills: &crate::skills::Skills<'_>,
        receipt: &mut Option<Value>,
        mut on_delta: F,
    ) -> std::result::Result<Reply, ProviderError>
    where
        F: FnMut(&str, &Value) + Send,
    {
        if !self.local && self.key.as_deref().unwrap_or_default().trim().is_empty() {
            return Err(ProviderError {
                kind: ErrorKind::Provider,
                message: "API-ключ модели не настроен",
            });
        }
        let protocol = if live {
            LIVE_PROTOCOL
        } else if memory {
            MEMORY_PROTOCOL
        } else {
            JSON_PROTOCOL
        };
        messages.insert(0, json!({"role": "system", "content": protocol}));
        let has_file = messages.last().is_some_and(|v| v["content"].is_array());
        let mut body = json!({
            "model": if has_file||skills.web{"deepseek-flash"}else{self.model.as_str()},
            "messages": messages,
            "temperature": 0.7,
            "max_tokens": if live { self.limits.stream_tokens } else { self.limits.batch_tokens },
            "thinking": {"type": "disabled"},
            "stream": live,
        });
        if live {
            body["stream_options"] = json!({"include_usage": true});
        } else {
            body["response_format"] = json!({"type": "json_object"});
        }
        skills.register(&mut body);
        loop {
            let mut request = self.client.post(self.endpoint.clone()).json(&body);
            if let Some(key) = self.key.as_deref().filter(|key| !key.trim().is_empty()) {
                request = request.bearer_auth(key);
            }
            let response = request.send().await.map_err(|_| transport_error())?;
            let status = response.status();
            if !status.is_success() {
                return Err(ProviderError {
                    kind: ErrorKind::Provider,
                    message: "Модель отклонила запрос",
                });
            }
            let mut stream = response.bytes_stream();
            if body["stream"] == true {
                let mut parser = SseParser::default();
                let mut directives = DirectiveFilter::default();
                let mut text = String::new();
                let mut pending_web_text = String::new();
                let mut streamed_message = json!({});
                let mut usage = None;
                let mut finished = false;
                let mut total_bytes = 0;
                while let Some(chunk) = stream.next().await {
                    let chunk = chunk.map_err(|_| transport_error())?;
                    total_bytes += chunk.len();
                    if total_bytes > MAX_RESPONSE_BYTES {
                        return Err(invalid_response());
                    }
                    for event in parser.feed(&chunk)? {
                        if event == "[DONE]" {
                            if !finished {
                                return Err(invalid_response());
                            }
                            let tail = directives.finish();
                            if skills.web {
                                if pending_web_text.len() + tail.len() > MAX_REPLY_BYTES {
                                    return Err(invalid_response());
                                }
                                pending_web_text.push_str(&tail);
                            } else {
                                append_visible(
                                    &mut text,
                                    &tail,
                                    &directives.companion(),
                                    &mut on_delta,
                                )?;
                            }
                            let mut companion = directives.companion();
                            if let Some(meta) = receipt.as_ref() {
                                companion["skill"] = meta.clone();
                            }
                            if skills.web {
                                let search = crate::skills::sources(&streamed_message);
                                text = verified_web_reply(&pending_web_text, &search);
                                companion["web_search"] = search;
                                append_visible(
                                    &mut String::new(),
                                    &text,
                                    &companion,
                                    &mut on_delta,
                                )?;
                            }
                            if text.trim().is_empty() {
                                return Err(invalid_response());
                            }
                            return Ok(Reply {
                                text,
                                candidates: Value::Null,
                                companion,
                                opinion: directives.opinion.take(),
                                continuity: None,
                                dialogue_style: None,
                                usage,
                            });
                        }
                        let value: Value =
                            serde_json::from_str(&event).map_err(|_| invalid_response())?;
                        if value.get("error").is_some() {
                            return Err(invalid_response());
                        }
                        if let Some(value) = value.get("usage").filter(|value| !value.is_null()) {
                            usage = Some(value.clone());
                        }
                        if let Some(choice) =
                            value["choices"].as_array().and_then(|items| items.first())
                        {
                            if skills.web {
                                append_stream_metadata(&mut streamed_message, &choice["delta"]);
                            }
                            if choice["delta"].get("tool_calls").is_some_and(|v| {
                                !v.is_null() && !v.as_array().is_some_and(Vec::is_empty)
                            }) {
                                // No client function is registered for the final stream.
                                return Err(invalid_response());
                            }
                            if let Some(content) = choice["delta"]["content"].as_str() {
                                let visible = directives.feed(content);
                                if skills.web {
                                    if pending_web_text.len() + visible.len() > MAX_REPLY_BYTES {
                                        return Err(invalid_response());
                                    }
                                    pending_web_text.push_str(&visible);
                                } else {
                                    append_visible(
                                        &mut text,
                                        &visible,
                                        &directives.companion(),
                                        &mut on_delta,
                                    )?;
                                }
                            }
                            if let Some(reason) = choice["finish_reason"].as_str() {
                                if reason != "stop" {
                                    return Err(invalid_response());
                                }
                                finished = true;
                            }
                        }
                    }
                }
                return Err(invalid_response());
            } else {
                let mut bytes = Vec::new();
                while let Some(chunk) = stream.next().await {
                    let chunk = chunk.map_err(|_| transport_error())?;
                    if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
                        return Err(invalid_response());
                    }
                    bytes.extend_from_slice(&chunk);
                }
                let value: Value =
                    serde_json::from_slice(&bytes).map_err(|_| invalid_response())?;
                let choice = value["choices"]
                    .as_array()
                    .and_then(|items| items.first())
                    .ok_or_else(invalid_response)?;
                if let Some(calls) = choice["message"]["tool_calls"]
                    .as_array()
                    .filter(|v| !v.is_empty())
                {
                    if !skills.requires_call()
                        || receipt.is_some()
                        || calls.len() != 1
                        || choice["finish_reason"] != "tool_calls"
                    {
                        return Err(invalid_response());
                    }
                    let call = &calls[0];
                    let call_id = call["id"]
                        .as_str()
                        .filter(|s| !s.is_empty() && s.len() <= 128)
                        .ok_or_else(invalid_response)?;
                    let result = skills.invoke(call).await.ok_or_else(invalid_response)?;
                    if result["status"] != "scheduled" {
                        return Err(invalid_response());
                    }
                    *receipt = Some(
                        json!({"name":"create_reminder", "status":"scheduled", "id":result["id"]}),
                    );
                    let history = body["messages"].as_array_mut().unwrap();
                    history.push(choice["message"].clone());
                    history.push(
                        json!({"role":"tool","tool_call_id":call_id,"content":result.to_string()}),
                    );
                    let map = body.as_object_mut().unwrap();
                    map.remove("tool_choice");
                    map.remove("tools");
                    if live {
                        body["stream"] = json!(true);
                        body["stream_options"] = json!({"include_usage":true});
                    } else {
                        body["response_format"] = json!({"type":"json_object"});
                    }
                    continue;
                }
                if skills.requires_call() && receipt.is_none() {
                    // Ignore a promise that was not backed by a successful tool call.
                    return Err(invalid_response());
                }
                if choice["finish_reason"]
                    .as_str()
                    .is_some_and(|reason| reason != "stop")
                {
                    return Err(invalid_response());
                }
                let content = choice["message"]["content"]
                    .as_str()
                    .ok_or_else(invalid_response)?;
                let turn: Value = match extract_json(content) {
                    Some(v) => v,
                    None if skills.web => {
                        let mut filter = DirectiveFilter::default();
                        let text = filter.feed(content) + &filter.finish();
                        let mut v = filter.companion();
                        v["reply"] = json!(text);
                        v
                    }
                    None => return Err(invalid_response()),
                };
                let generated_reply = turn["reply"].as_str().unwrap_or_default();
                if !skills.web && generated_reply.trim().is_empty() {
                    return Err(invalid_response());
                }
                let web_search = skills
                    .web
                    .then(|| crate::skills::sources(&choice["message"]));
                let reply = if let Some(search) = web_search.as_ref() {
                    verified_web_reply(generated_reply, search)
                } else {
                    generated_reply.trim().to_owned()
                };
                if reply.len() > MAX_REPLY_BYTES {
                    return Err(invalid_response());
                }
                let mut companion = json!({
                    "emotion": turn["affect"]["emotion"].as_str().or_else(|| turn["emotion"].as_str()).unwrap_or("neutral"),
                    "intent": turn["intent"].as_str().unwrap_or("unknown"),
                    "gesture": turn["gesture"]["name"].as_str().or_else(|| turn["gesture"].as_str()).unwrap_or("auto"),
                    "intensity": turn["affect"]["intensity"].as_f64().unwrap_or(1.0),
                    "valence": turn["affect"]["valence"].as_f64().unwrap_or(0.0),
                    "arousal": turn["affect"]["arousal"].as_f64().unwrap_or(0.0),
                });
                if turn["cognitive_appraisal"].is_object() {
                    companion["cognitive_appraisal"] = turn["cognitive_appraisal"].clone();
                }
                if turn["diary_note"].is_object() {
                    companion["diary_note"] = turn["diary_note"].clone();
                }
                if let Some(search) = web_search {
                    companion["web_search"] = search;
                }
                if let Some(meta) = receipt.as_ref() {
                    companion["skill"] = meta.clone();
                }
                let opinion = turn.get("opinion").filter(|v| v.is_object()).cloned();
                let continuity = turn.get("continuity").filter(|v| v.is_object()).cloned();
                let dialogue_style = turn["dialogue_style"]["mode"]
                    .as_str()
                    .filter(|m| crate::dialogue::valid_style(m))
                    .map(str::to_owned);
                return Ok(Reply {
                    candidates: if memory && receipt.is_none() && !skills.web {
                        turn["memory_candidates"].clone()
                    } else {
                        Value::Null
                    },
                    text: reply,
                    companion,
                    opinion,
                    continuity,
                    dialogue_style,
                    usage: value.get("usage").filter(|value| !value.is_null()).cloned(),
                });
            }
        }
    }
}

fn local_reply(text: String, meta: Value, on_delta: &mut impl FnMut(&str, &Value)) -> Reply {
    let companion = json!({"intent":meta["name"],"skill":meta,"emotion":"neutral","gesture":"auto","intensity":1.0});
    on_delta(&text, &companion);
    Reply {
        text,
        companion,
        candidates: Value::Null,
        opinion: None,
        continuity: None,
        dialogue_style: None,
        usage: None,
    }
}

fn append_visible(
    text: &mut String,
    addition: &str,
    metadata: &Value,
    on_delta: &mut impl FnMut(&str, &Value),
) -> std::result::Result<(), ProviderError> {
    if text.len() + addition.len() > MAX_REPLY_BYTES {
        return Err(invalid_response());
    }
    if !addition.is_empty() {
        text.push_str(addition);
        on_delta(addition, metadata);
    }
    Ok(())
}

#[derive(Default)]
struct SseParser {
    buffer: Vec<u8>,
    data: String,
}

impl SseParser {
    fn feed(&mut self, bytes: &[u8]) -> std::result::Result<Vec<String>, ProviderError> {
        self.buffer.extend_from_slice(bytes);
        let mut events = Vec::new();
        while let Some(end) = self.buffer.iter().position(|byte| *byte == b'\n') {
            if end > MAX_EVENT_BYTES {
                return Err(invalid_response());
            }
            let line: Vec<u8> = self.buffer.drain(..=end).collect();
            let line = std::str::from_utf8(&line)
                .map_err(|_| invalid_response())?
                .trim_end_matches(['\r', '\n']);
            if line.is_empty() {
                if !self.data.is_empty() {
                    events.push(std::mem::take(&mut self.data));
                }
            } else if let Some(data) = line.strip_prefix("data:") {
                if !self.data.is_empty() {
                    self.data.push('\n');
                }
                self.data.push_str(data.strip_prefix(' ').unwrap_or(data));
                if self.data.len() > MAX_EVENT_BYTES {
                    return Err(invalid_response());
                }
            }
        }
        if self.buffer.len() > MAX_EVENT_BYTES {
            return Err(invalid_response());
        }
        Ok(events)
    }
}

pub fn extract_json(content: &str) -> Option<Value> {
    let trimmed = content.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        if v.is_object() {
            return Some(v);
        }
    }
    if let Some(start) = trimmed.find('{') {
        if let Some(end) = trimmed.rfind('}') {
            if end > start {
                if let Ok(v) = serde_json::from_str::<Value>(&trimmed[start..=end]) {
                    if v.is_object() {
                        return Some(v);
                    }
                }
            }
        }
    }
    None
}

struct DirectiveFilter {
    pending: String,
    emotion: String,
    gesture: String,
    intensity: f64,
    opinion: Option<Value>,
}

impl Default for DirectiveFilter {
    fn default() -> Self {
        Self {
            pending: String::new(),
            emotion: "neutral".into(),
            gesture: "auto".into(),
            intensity: 1.0,
            opinion: None,
        }
    }
}

impl DirectiveFilter {
    fn feed(&mut self, content: &str) -> String {
        self.pending.push_str(content);
        let mut visible = String::new();
        loop {
            let Some(start) = self.pending.find("[[") else {
                let keep = usize::from(self.pending.ends_with('['));
                let end = self.pending.len() - keep;
                visible.push_str(&self.pending[..end]);
                self.pending.drain(..end);
                break;
            };
            visible.push_str(&self.pending[..start]);
            self.pending.drain(..start);
            if let Some(end) = self.pending.find("]]") {
                let tag = self.pending[2..end].to_owned();
                let low = tag.to_ascii_lowercase();
                if low.starts_with("avatar ")
                    || low.starts_with("voice ")
                    || low.starts_with("opinion:")
                    || low.starts_with("opinion ")
                    || low.starts_with("coding_delegate ")
                {
                    if low.starts_with("avatar ") {
                        self.apply_avatar(&tag);
                    } else if low.starts_with("opinion:") || low.starts_with("opinion ") {
                        if let Some((_, payload)) = tag.split_once(':') {
                            if let Some(v) = extract_json(payload) {
                                if self.opinion.is_none() {
                                    self.opinion = Some(v);
                                }
                            }
                        }
                    }
                    self.pending.drain(..end + 2);
                } else {
                    visible.push_str("[[");
                    self.pending.drain(..2);
                }
            } else if self.pending.len() > 2048 {
                visible.push_str("[[");
                self.pending.drain(..2);
            } else {
                break;
            }
        }
        visible
    }

    fn apply_avatar(&mut self, tag: &str) {
        for attribute in tag.split_whitespace().skip(1) {
            let Some((name, value)) = attribute.split_once('=') else {
                continue;
            };
            let value = value.trim_matches(['\'', '"']);
            if name == "intensity" {
                if let Ok(intensity) = value.parse::<f64>()
                    && intensity.is_finite()
                {
                    self.intensity = intensity.clamp(0.0, 1.0);
                }
                continue;
            }
            if value.len() > 64 || !value.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                continue;
            }
            match name {
                "emotion" => self.emotion = value.to_owned(),
                "gesture" => self.gesture = value.to_owned(),
                _ => {}
            }
        }
    }

    fn finish(&mut self) -> String {
        let pending = std::mem::take(&mut self.pending);
        if pending.starts_with("[[avatar ")
            || pending.starts_with("[[voice ")
            || pending.starts_with("[[coding_delegate")
        {
            String::new()
        } else {
            pending
        }
    }

    fn companion(&self) -> Value {
        json!({"emotion": self.emotion, "gesture": self.gesture, "intensity": self.intensity, "intent": "casual_chat"})
    }
}

#[cfg(test)]
mod tests {
    use super::{DirectiveFilter, SseParser, append_stream_metadata};
    use serde_json::json;

    #[test]
    fn parses_split_sse_lines_and_utf8() {
        let wire =
            "data: {\"choices\":[{\"delta\":{\"content\":\"Привет\"}}]}\r\n\r\ndata: [DONE]\n\n";
        let mut parser = SseParser::default();
        let mut events = Vec::new();
        for byte in wire.as_bytes() {
            events.extend(parser.feed(&[*byte]).unwrap());
        }
        assert_eq!(events.len(), 2);
        assert!(events[0].contains("Привет"));
        assert_eq!(events[1], "[DONE]");
    }

    #[test]
    fn hides_directives_across_delta_boundaries() {
        let mut filter = DirectiveFilter::default();
        let mut text = String::new();
        for part in [
            "[[ava",
            "tar emotion=happy gesture=nod intensity=0.7]]При",
            "вет [[voice pace=slow]]!",
        ] {
            text.push_str(&filter.feed(part));
        }
        text.push_str(&filter.finish());
        assert_eq!(text, "Привет !");
        assert_eq!(filter.companion()["emotion"], "happy");
        assert_eq!(filter.companion()["gesture"], "nod");
        assert_eq!(filter.companion()["intensity"], 0.7);
    }

    #[test]
    fn accumulates_live_search_metadata_across_deltas() {
        let mut message = json!({});
        append_stream_metadata(
            &mut message,
            &json!({
                "annotations": [{"type": "url_citation", "url_citation": {"url": "https://example.com/a"}}],
                "server_tool_calls": [{"index": 0, "id": "call_1"}]
            }),
        );
        append_stream_metadata(
            &mut message,
            &json!({"server_tool_calls": [{"index": 0, "web_search": {"query": "example"}}]}),
        );

        append_stream_metadata(
            &mut message,
            &json!({"annotations": [{"type": "url_citation", "url_citation": {"url": "https://example.com/b"}}]}),
        );

        assert_eq!(
            crate::skills::sources(&message)["sources"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(message["server_tool_calls"].as_array().unwrap().len(), 2);
        assert_eq!(
            message["server_tool_calls"][1]["web_search"]["query"],
            "example"
        );
    }

    #[test]
    fn web_reply_is_held_until_search_metadata_confirms_completion() {
        let failed = crate::skills::sources(&json!({}));
        let empty = crate::skills::sources(&json!({
            "server_tool_calls": [{"calls": [{"status": "completed"}]}]
        }));
        let ok = crate::skills::sources(&json!({
            "annotations": [{"type": "url_citation", "url_citation": {"url": "https://example.com"}}]
        }));

        assert_eq!(
            super::verified_web_reply("Нашла!", &failed),
            super::WEB_SEARCH_FAILURE_REPLY
        );
        assert_eq!(super::verified_web_reply("Пусто.", &empty), "Пусто.");
        assert_eq!(super::verified_web_reply(" Нашла! ", &ok), "Нашла!");
        assert_eq!(
            super::verified_web_reply("", &ok),
            super::WEB_SEARCH_FAILURE_REPLY
        );
    }

    #[test]
    fn provider_reports_local_loopback_endpoint() {
        let limits = crate::config::ProviderLimits {
            batch_tokens: 1024,
            stream_tokens: 1024,
            timeout_seconds: 30,
        };
        let local = super::Provider::new(
            "http://127.0.0.1:18080/v1",
            "deepseek-chat".into(),
            None,
            limits,
        )
        .unwrap();
        assert!(local.is_local());

        let remote = super::Provider::new(
            "https://api.deepseek.com/v1",
            "deepseek-chat".into(),
            None,
            limits,
        )
        .unwrap();
        assert!(!remote.is_local());
    }
}
