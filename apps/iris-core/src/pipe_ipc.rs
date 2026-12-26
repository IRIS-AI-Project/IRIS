//! Async Windows Named Pipe IPC server connecting IrisTiny / Bloom to Iris Core.
//!
//! Security:
//! - Current-user SID DACL + `PIPE_REJECT_REMOTE_CLIENTS` via `iris_ipc::pipe`.
//! - Verifies client Windows session ID matches server session ID.
//! - Protocol version handshake (`Hello` -> `HelloAck`).
//! - Allowlisted commands only; bounded idempotency cache keyed by `request_id`.
//! - Asynchronous `tokio::select!` pushes `StateEvent` immediately with zero polling.

use crate::core::Core;
use iris_ipc::{
    IpcMessage, IpcRequest, MAX_FRAME_BYTES, PROTOCOL_VERSION, validate_action_name,
    validate_protocol_version, validate_request_id,
};
use serde_json::json;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
#[cfg(windows)]
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const MAX_CACHE: usize = 256;

#[derive(Default)]
struct IdempotencyCache {
    completed: HashMap<String, IpcMessage>,
    order: VecDeque<String>,
    pending: std::collections::HashSet<String>,
}

fn failed(id: &str, message: &str) -> IpcMessage {
    IpcMessage::Result {
        request_id: id.into(),
        ok: false,
        text: None,
        error: Some(message.into()),
    }
}

impl IdempotencyCache {
    // Lookup and reservation must share one lock across all pipe clients.
    // In-flight entries stay outside the eviction queue until completion.
    fn reserve(&mut self, id: &str) -> Option<IpcMessage> {
        if let Some(result) = self.completed.get(id) {
            return Some(result.clone());
        }
        if self.pending.contains(id) {
            return Some(failed(id, "Этот запрос уже выполняется."));
        }
        if self.pending.len() >= 4 {
            return Some(failed(
                id,
                "Уже выполняются четыре запроса. Повторите позже.",
            ));
        }
        self.pending.insert(id.into());
        None
    }

    fn finish(&mut self, id: String, result: IpcMessage) {
        self.pending.remove(&id);
        if self.completed.contains_key(&id) {
            return;
        }
        if self.order.len() >= MAX_CACHE
            && let Some(old) = self.order.pop_front()
        {
            self.completed.remove(&old);
        }
        self.order.push_back(id.clone());
        self.completed.insert(id, result);
    }
}

pub fn spawn(core: Arc<Core>) {
    #[cfg(windows)]
    {
        let pipe_name = iris_ipc::default_pipe_name();
        let cache = Arc::new(Mutex::new(IdempotencyCache::default()));
        tokio::spawn(run_server(core, pipe_name, cache));
    }
    #[cfg(not(windows))]
    {
        let _ = core;
    }
}

#[cfg(windows)]
async fn read_frame_async<R: AsyncRead + Unpin>(reader: &mut R) -> std::io::Result<IpcRequest> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf).await?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "IPC frame length out of bounds",
        ));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).await?;
    serde_json::from_slice(&buf)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

#[cfg(windows)]
async fn write_frame_async<W: AsyncWrite + Unpin>(
    writer: &mut W,
    msg: &IpcMessage,
) -> std::io::Result<()> {
    let frame = iris_ipc::encode_frame(msg)?;
    writer.write_all(&frame).await?;
    writer.flush().await
}

#[cfg(windows)]
async fn run_server(core: Arc<Core>, pipe_name: String, cache: Arc<Mutex<IdempotencyCache>>) {
    use std::os::windows::io::IntoRawHandle;
    let shutdown = core.shutdown_token();
    let mut first = true;
    while !shutdown.is_cancelled() {
        let server_raw =
            match iris_ipc::pipe::create_restricted_pipe_server_overlapped(&pipe_name, first) {
                Ok(s) => {
                    first = false;
                    s
                }
                Err(_) => {
                    tokio::select! {
                        _ = shutdown.cancelled() => break,
                        _ = tokio::time::sleep(std::time::Duration::from_millis(250)) => {}
                    }
                    first = false;
                    continue;
                }
            };
        let raw_handle = server_raw.into_file().into_raw_handle();
        let server = match unsafe {
            tokio::net::windows::named_pipe::NamedPipeServer::from_raw_handle(raw_handle)
        } {
            Ok(s) => s,
            Err(_) => {
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                continue;
            }
        };
        let connected = tokio::select! {
            _ = shutdown.cancelled() => break,
            r = server.connect() => r,
        };
        if connected.is_err() {
            continue;
        }
        let core_c = core.clone();
        let cache_c = cache.clone();
        tokio::spawn(handle_client(core_c, server, cache_c));
    }
}

#[cfg(windows)]
async fn handle_client(
    core: Arc<Core>,
    server: tokio::net::windows::named_pipe::NamedPipeServer,
    cache: Arc<Mutex<IdempotencyCache>>,
) {
    use std::os::windows::io::AsRawHandle;
    let client_ok = iris_ipc::pipe::verify_client_session(server.as_raw_handle()).is_ok();
    let (mut reader, mut writer) = tokio::io::split(server);
    if !client_ok {
        let _ = write_frame_async(
            &mut writer,
            &IpcMessage::Error {
                code: "session_denied".into(),
                message: "Client session does not match Iris Core".into(),
            },
        )
        .await;
        return;
    }

    let shutdown = core.shutdown_token();
    let hello = tokio::select! {
        _ = shutdown.cancelled() => return,
        _ = tokio::time::sleep(std::time::Duration::from_secs(5)) => return,
        r = read_frame_async(&mut reader) => match r {
            Ok(req) => req,
            Err(_) => return,
        }
    };
    match hello {
        IpcRequest::Hello {
            protocol_version, ..
        } => {
            if validate_protocol_version(protocol_version).is_err() {
                let _ = write_frame_async(
                    &mut writer,
                    &IpcMessage::Error {
                        code: "version_mismatch".into(),
                        message: format!("Expected protocol version {PROTOCOL_VERSION}"),
                    },
                )
                .await;
                return;
            }
            let snap = core.snapshot().await;
            if write_frame_async(
                &mut writer,
                &IpcMessage::HelloAck {
                    protocol_version: PROTOCOL_VERSION,
                    core_generation: snap.core_generation,
                },
            )
            .await
            .is_err()
            {
                return;
            }
        }
        _ => {
            let _ = write_frame_async(
                &mut writer,
                &IpcMessage::Error {
                    code: "hello_required".into(),
                    message: "First frame must be Hello".into(),
                },
            )
            .await;
            return;
        }
    }

    let mut subscribed = false;
    let mut phase_rx = core.voice.phase_rx.clone();
    let (results, mut replies) = tokio::sync::mpsc::channel(4);
    loop {
        let next_req = tokio::select! {
            _ = shutdown.cancelled() => return,
            req = next_request(&mut reader, &mut writer, subscribed, &mut phase_rx, &mut replies) => {
                match req { Ok(req) => req, Err(_) => return }
            }
        };
        match next_req {
            IpcRequest::Hello { .. } => {}
            IpcRequest::Snapshot => {
                let snap = core.snapshot().await;
                let bloom = core.voice.bloom_state();
                let msg = IpcMessage::Snapshot {
                    protocol_version: PROTOCOL_VERSION,
                    core_generation: snap.core_generation,
                    text_ready: snap.text_ready,
                    voice_active: bloom.voice_active,
                    muted: bloom.muted,
                    iris_state: bloom,
                    active_turn: snap.active_turn,
                };
                if write_frame_async(&mut writer, &msg).await.is_err() {
                    break;
                }
            }
            IpcRequest::SubscribeState => {
                subscribed = true;
                let cur = phase_rx.borrow_and_update().clone();
                if write_frame_async(&mut writer, &IpcMessage::from(&cur))
                    .await
                    .is_err()
                {
                    break;
                }
            }
            IpcRequest::OpenPrograms => {
                core.events.publish(
                    "ui.open_programs",
                    "info",
                    "Programs panel requested via IPC",
                    json!({"source": "iris_tiny"}),
                );
            }
            IpcRequest::OpenMainUi => {
                core.events.publish(
                    "ui.open_main",
                    "info",
                    "Open main window requested via IPC",
                    json!({"source": "iris_tiny"}),
                );
            }
            IpcRequest::ToggleVoice { active } => {
                let currently = core.voice.active.load(std::sync::atomic::Ordering::Acquire);
                let target = active.unwrap_or(!currently);
                if target && !currently {
                    let _ = core.start_native_voice(None).await;
                } else if !target && currently {
                    core.stop_native_voice();
                }
                let cur = core.voice.bloom_state();
                let _ = write_frame_async(&mut writer, &IpcMessage::from(&cur)).await;
            }
            IpcRequest::SetSoundMuted { muted } => {
                let volume = if muted { 0.0 } else { core.voice.shared.restored_volume() };
                if core.set_voice_volume(f64::from(volume)).await.is_err() {
                    core.events.publish("voice.state", "warning", "Could not persist sound setting", core.voice.state_json());
                }
                let cur = core.voice.bloom_state();
                let _ = write_frame_async(&mut writer, &IpcMessage::from(&cur)).await;
            }
            IpcRequest::ToggleMute { muted } => {
                let target = muted.unwrap_or(!core.voice.shared.is_muted());
                if core.set_voice_muted(target).await.is_err() {
                    core.events.publish(
                        "voice.state",
                        "warning",
                        "Could not persist microphone setting",
                        core.voice.state_json(),
                    );
                }
                let cur = core.voice.bloom_state();
                let _ = write_frame_async(&mut writer, &IpcMessage::from(&cur)).await;
            }
            IpcRequest::CancelAction { request_id } => {
                // A provider call already in flight cannot be recalled.
                let accepted = {
                    let mut cache = cache.lock().unwrap();
                    let can_cancel = validate_request_id(&request_id).is_ok()
                        && !cache.pending.contains(&request_id)
                        && !cache.completed.contains_key(&request_id);
                    if can_cancel {
                        cache.finish(request_id.clone(), failed(&request_id, "Запрос отменён."));
                    }
                    can_cancel
                };
                if write_frame_async(
                    &mut writer,
                    &IpcMessage::Ack {
                        request_id,
                        accepted,
                        deduplicated: false,
                    },
                )
                .await
                .is_err()
                {
                    break;
                }
            }
            req @ (IpcRequest::QuickAction { .. } | IpcRequest::QuickAsk { .. }) => {
                let (request_id, prompt, text, valid) = match req {
                    IpcRequest::QuickAction {
                        request_id,
                        action,
                        text,
                        instruction,
                    } => {
                        let valid = validate_action_name(&action).is_ok();
                        let prompt = instruction
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| action_prompt(&action));
                        (request_id, prompt, text, valid)
                    }
                    IpcRequest::QuickAsk {
                        request_id,
                        prompt,
                        context,
                    } => (request_id, prompt, context.unwrap_or_default(), true),
                    _ => unreachable!(),
                };
                if !valid
                    || validate_request_id(&request_id).is_err()
                    || prompt.trim().is_empty()
                    || prompt.len() > iris_ipc::MAX_TEXT_BYTES
                    || text.len() > iris_ipc::MAX_TEXT_BYTES
                {
                    if write_frame_async(
                        &mut writer,
                        &IpcMessage::Ack {
                            request_id,
                            accepted: false,
                            deduplicated: false,
                        },
                    )
                    .await
                    .is_err()
                    {
                        break;
                    }
                    continue;
                }
                let existing = cache.lock().unwrap().reserve(&request_id);
                if write_frame_async(
                    &mut writer,
                    &IpcMessage::Ack {
                        request_id: request_id.clone(),
                        accepted: true,
                        deduplicated: existing.is_some(),
                    },
                )
                .await
                .is_err()
                {
                    if existing.is_none() {
                        cache.lock().unwrap().pending.remove(&request_id);
                    }
                    break;
                }
                if let Some(existing) = existing {
                    if write_frame_async(&mut writer, &existing).await.is_err() {
                        break;
                    }
                    continue;
                }
                // Provider latency must not stall speech events or wheel controls.
                let core = core.clone();
                let cache = cache.clone();
                let tx = results.clone();
                let shutdown = shutdown.clone();
                tokio::spawn(async move {
                    let response = tokio::select! {
                        _ = shutdown.cancelled() => return,
                        response = core.quick_text_transform(&prompt, &text) => response,
                    };
                    let result = match response {
                        Ok(text) => IpcMessage::Result {
                            request_id: request_id.clone(),
                            ok: true,
                            text: Some(text),
                            error: None,
                        },
                        Err(error) => failed(&request_id, &error),
                    };
                    cache.lock().unwrap().finish(request_id, result.clone());
                    let _ = tx.send(result).await;
                });
            }
        }
    }
}

#[cfg(windows)]
async fn next_request<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    reader: &mut R,
    writer: &mut W,
    subscribed: bool,
    phase: &mut tokio::sync::watch::Receiver<iris_ipc::IrisBloomState>,
    replies: &mut tokio::sync::mpsc::Receiver<IpcMessage>,
) -> std::io::Result<IpcRequest> {
    // read_exact can have consumed a partial frame before another event wins.
    let frame = read_frame_async(reader);
    tokio::pin!(frame);
    loop {
        tokio::select! {
            req = &mut frame => return req,
            changed = phase.changed(), if subscribed => {
                changed.map_err(|_| std::io::ErrorKind::BrokenPipe)?;
                let message = IpcMessage::from(&*phase.borrow_and_update());
                write_frame_async(writer, &message).await?;
            }
            Some(result) = replies.recv() => write_frame_async(writer, &result).await?,
        }
    }
}

fn action_prompt(action: &str) -> String {
    match action {
        "fix" => "Исправь ошибки, опечатки и пунктуацию. Верни только готовый текст.".into(),
        "simplify" => "Упрости текст, сохранив смысл. Верни только готовый текст.".into(),
        "translate_ru" => "Переведи текст на русский. Верни только перевод.".into(),
        "translate" => {
            "Переведи текст на русский (или на английский, если текст уже русский). Верни только перевод.".into()
        }
        "translate_en" => "Translate the text into English. Return only the translation.".into(),
        "shorten" => "Сократи текст, сохранив главное. Верни только готовый текст.".into(),
        "formal" => "Перепиши текст в деловом стиле. Верни только готовый текст.".into(),
        "friendly" => "Перепиши текст дружелюбнее. Верни только готовый текст.".into(),
        "bullets" => "Оформи основные мысли маркированным списком.".into(),
        "summary" => "Кратко суммируй текст.".into(),
        "explain" => "Кратко и понятно объясни этот текст.".into(),
        "spelling" => "Исправь только орфографию. Верни только готовый текст.".into(),
        "grammar" => "Исправь только грамматику и пунктуацию. Верни только готовый текст.".into(),
        _ => format!("Выполни действие '{action}' над текстом и верни только результат."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_flight_reservations_survive_eviction_and_always_answer() {
        let mut cache = IdempotencyCache::default();
        assert!(cache.reserve("first").is_none());
        for i in 0..=MAX_CACHE {
            let id = i.to_string();
            cache.finish(id.clone(), failed(&id, "done"));
        }
        assert!(matches!(
            cache.reserve("first"),
            Some(IpcMessage::Result { ok: false, .. })
        ));
        assert_eq!(cache.completed.len(), MAX_CACHE);
        cache.finish("first".into(), failed("first", "answer"));
        assert!(
            matches!(cache.reserve("first"), Some(IpcMessage::Result { error: Some(e), .. }) if e == "answer")
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn speech_and_results_do_not_discard_a_partial_request() {
        use tokio::io::duplex;
        let (mut client, mut server) = duplex(2048);
        let (mut reader, mut writer) = tokio::io::split(&mut server);
        let (phase, mut state) = tokio::sync::watch::channel(iris_ipc::IrisBloomState::default());
        let (results, mut replies) = tokio::sync::mpsc::channel(1);
        let bytes = iris_ipc::encode_frame(&IpcRequest::OpenPrograms).unwrap();
        client.write_all(&bytes[..2]).await.unwrap();
        let request = next_request(&mut reader, &mut writer, true, &mut state, &mut replies);
        tokio::pin!(request);
        tokio::select! {
            biased;
            _ = &mut request => panic!("read completed without a full frame"),
            _ = std::future::ready(()) => {}
        }
        let peer = async {
            phase.send_modify(|s| s.muted = true);
            results.send(failed("earlier", "test")).await.unwrap();
            for _ in 0..2 {
                let len = client.read_u32_le().await.unwrap() as usize;
                client.read_exact(&mut vec![0; len]).await.unwrap();
            }
            client.write_all(&bytes[2..]).await.unwrap();
        };
        let (read, _) = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            tokio::join!(request, peer)
        })
        .await
        .unwrap();
        assert!(matches!(read.unwrap(), IpcRequest::OpenPrograms));
    }
}
