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
    MAX_FRAME_BYTES, IpcMessage, IpcRequest, PROTOCOL_VERSION, validate_action_name,
    validate_protocol_version, validate_request_id,
};
use serde_json::json;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
#[cfg(windows)]
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const MAX_CACHE: usize = 256;

#[derive(Clone)]
enum CachedAction {
    InFlight,
    Completed {
        ok: bool,
        text: Option<String>,
        error: Option<String>,
    },
    Cancelled,
}

#[derive(Default)]
struct IdempotencyCache {
    entries: HashMap<String, CachedAction>,
    order: VecDeque<String>,
}

impl IdempotencyCache {
    fn get(&self, id: &str) -> Option<CachedAction> {
        self.entries.get(id).cloned()
    }

    fn insert(&mut self, id: String, state: CachedAction) {
        if !self.entries.contains_key(&id) {
            if self.order.len() >= MAX_CACHE {
                if let Some(old) = self.order.pop_front() {
                    self.entries.remove(&old);
                }
            }
            self.order.push_back(id.clone());
        }
        self.entries.insert(id, state);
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
        let server_raw = match iris_ipc::pipe::create_restricted_pipe_server_overlapped(&pipe_name, first) {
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
    loop {
        let next_req = tokio::select! {
            _ = shutdown.cancelled() => break,
            changed = phase_rx.changed(), if subscribed => {
                if changed.is_err() {
                    break;
                }
                let state = phase_rx.borrow_and_update().clone();
                if write_frame_async(&mut writer, &IpcMessage::from(&state)).await.is_err() {
                    break;
                }
                continue;
            }
            r = read_frame_async(&mut reader) => match r {
                Ok(req) => req,
                Err(_) => break,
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
            IpcRequest::OpenMainUi => {
                core.events.publish(
                    "ui.open_main",
                    "info",
                    "Open main window requested via IPC",
                    json!({"source": "iris_tiny"}),
                );
            }
            IpcRequest::ToggleVoice { active } => {
                let currently = core
                    .voice
                    .active
                    .load(std::sync::atomic::Ordering::Acquire);
                let target = active.unwrap_or(!currently);
                if target && !currently {
                    let _ = core.start_native_voice(None).await;
                } else if !target && currently {
                    core.stop_native_voice();
                }
                let cur = core.voice.bloom_state();
                let _ = write_frame_async(&mut writer, &IpcMessage::from(&cur)).await;
            }
            IpcRequest::ToggleMute { muted } => {
                let target = muted.unwrap_or(!core.voice.shared.is_muted());
                core.voice.shared.set_muted(target);
                let cur = core.voice.bloom_state();
                core.events.publish(
                    "voice.state",
                    "info",
                    "Microphone mute toggled via IPC",
                    core.voice.state_json(),
                );
                let _ = write_frame_async(&mut writer, &IpcMessage::from(&cur)).await;
            }
            IpcRequest::CancelAction { request_id } => {
                if validate_request_id(&request_id).is_ok() {
                    cache
                        .lock()
                        .unwrap()
                        .insert(request_id.clone(), CachedAction::Cancelled);
                    let _ = write_frame_async(
                        &mut writer,
                        &IpcMessage::Ack {
                            request_id,
                            accepted: true,
                            deduplicated: false,
                        },
                    )
                    .await;
                }
            }
            IpcRequest::QuickAction {
                request_id,
                action,
                text,
                instruction,
            } => {
                if validate_request_id(&request_id).is_err()
                    || validate_action_name(&action).is_err()
                    || text.len() > iris_ipc::MAX_TEXT_BYTES
                {
                    let _ = write_frame_async(
                        &mut writer,
                        &IpcMessage::Ack {
                            request_id,
                            accepted: false,
                            deduplicated: false,
                        },
                    )
                    .await;
                    continue;
                }
                let existing = cache.lock().unwrap().get(&request_id);
                if let Some(existing) = existing {
                    let _ = write_frame_async(
                        &mut writer,
                        &IpcMessage::Ack {
                            request_id: request_id.clone(),
                            accepted: true,
                            deduplicated: true,
                        },
                    )
                    .await;
                    if let CachedAction::Completed { ok, text, error } = existing {
                        let _ = write_frame_async(
                            &mut writer,
                            &IpcMessage::Result {
                                request_id,
                                ok,
                                text,
                                error,
                            },
                        )
                        .await;
                    }
                    continue;
                }
                cache
                    .lock()
                    .unwrap()
                    .insert(request_id.clone(), CachedAction::InFlight);
                if write_frame_async(
                    &mut writer,
                    &IpcMessage::Ack {
                        request_id: request_id.clone(),
                        accepted: true,
                        deduplicated: false,
                    },
                )
                .await
                .is_err()
                {
                    break;
                }
                let prompt = instruction
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.to_owned())
                    .unwrap_or_else(|| action_prompt(&action));
                let result = core.quick_text_transform(&prompt, &text).await;
                let (ok, out_text, out_err) = match result {
                    Ok(t) => (true, Some(t), None),
                    Err(e) => (false, None, Some(e)),
                };
                cache.lock().unwrap().insert(
                    request_id.clone(),
                    CachedAction::Completed {
                        ok,
                        text: out_text.clone(),
                        error: out_err.clone(),
                    },
                );
                if write_frame_async(
                    &mut writer,
                    &IpcMessage::Result {
                        request_id,
                        ok,
                        text: out_text,
                        error: out_err,
                    },
                )
                .await
                .is_err()
                {
                    break;
                }
            }
            IpcRequest::QuickAsk {
                request_id,
                prompt,
                context,
            } => {
                if validate_request_id(&request_id).is_err()
                    || prompt.len() > iris_ipc::MAX_TEXT_BYTES
                {
                    let _ = write_frame_async(
                        &mut writer,
                        &IpcMessage::Ack {
                            request_id,
                            accepted: false,
                            deduplicated: false,
                        },
                    )
                    .await;
                    continue;
                }
                let existing = cache.lock().unwrap().get(&request_id);
                if let Some(existing) = existing {
                    let _ = write_frame_async(
                        &mut writer,
                        &IpcMessage::Ack {
                            request_id: request_id.clone(),
                            accepted: true,
                            deduplicated: true,
                        },
                    )
                    .await;
                    if let CachedAction::Completed { ok, text, error } = existing {
                        let _ = write_frame_async(
                            &mut writer,
                            &IpcMessage::Result {
                                request_id,
                                ok,
                                text,
                                error,
                            },
                        )
                        .await;
                    }
                    continue;
                }
                cache
                    .lock()
                    .unwrap()
                    .insert(request_id.clone(), CachedAction::InFlight);
                if write_frame_async(
                    &mut writer,
                    &IpcMessage::Ack {
                        request_id: request_id.clone(),
                        accepted: true,
                        deduplicated: false,
                    },
                )
                .await
                .is_err()
                {
                    break;
                }
                let result = core
                    .quick_text_transform(&prompt, context.as_deref().unwrap_or(""))
                    .await;
                let (ok, out_text, out_err) = match result {
                    Ok(t) => (true, Some(t), None),
                    Err(e) => (false, None, Some(e)),
                };
                cache.lock().unwrap().insert(
                    request_id.clone(),
                    CachedAction::Completed {
                        ok,
                        text: out_text.clone(),
                        error: out_err.clone(),
                    },
                );
                if write_frame_async(
                    &mut writer,
                    &IpcMessage::Result {
                        request_id,
                        ok,
                        text: out_text,
                        error: out_err,
                    },
                )
                .await
                .is_err()
                {
                    break;
                }
            }
        }
    }
}

fn action_prompt(action: &str) -> String {
    match action {
        "fix" => "Исправь ошибки, опечатки и пунктуацию. Верни только готовый текст.".into(),
        "simplify" => "Упрости текст, сохранив смысл. Верни только готовый текст.".into(),
        "translate" | "translate_ru" => {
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
