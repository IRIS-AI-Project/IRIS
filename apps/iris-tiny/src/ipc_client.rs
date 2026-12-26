//! Non-blocking Named Pipe client connecting IrisTiny / Bloom to Iris Core.
//!
//! Guarantees:
//! - Never blocks the Win32 frame loop or busy-polls (uses backoff reconnect).
//! - Falls back gracefully to standalone mode when Core is absent.
//! - Strict idempotency: once Core returns `Ack { accepted: true }`, a mid-flight
//!   disconnect MUST NOT trigger duplicate standalone DeepSeek execution.

use iris_ipc::{IpcMessage, IpcRequest, IrisBloomState, PROTOCOL_VERSION, read_frame, write_frame};
use std::collections::HashMap;
use std::fs::File;
use std::os::windows::io::AsRawHandle;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use windows_sys::Win32::System::IO::CancelSynchronousIo;

#[derive(Debug, Clone)]
pub enum QuickOutcome {
    Result(Result<String, String>),
    DisconnectedAfterAccept,
    Unavailable,
}

enum Outbound {
    Shutdown,
    OpenMainUi,
    Control(IpcRequest),
    ReaderClosed,
    QuickAction {
        request_id: String,
        action: String,
        text: String,
        instruction: Option<String>,
        reply: Sender<QuickOutcome>,
    },
    QuickAsk {
        request_id: String,
        prompt: String,
        context: Option<String>,
        reply: Sender<QuickOutcome>,
    },
}

pub struct IpcClient {
    connected: Arc<AtomicBool>,
    latest_state: Arc<Mutex<Option<IrisBloomState>>>,
    outbound: Sender<Outbound>,
    stop: Arc<AtomicBool>,
    seq: AtomicU64,
}

impl Default for IpcClient {
    fn default() -> Self {
        Self::start()
    }
}

impl Drop for IpcClient {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // The worker retains a sender for reader notifications, so dropping
        // the client's sender alone cannot wake its blocking recv.
        let _ = self.outbound.send(Outbound::Shutdown);
    }
}

impl IpcClient {
    pub fn start() -> Self {
        let connected = Arc::new(AtomicBool::new(false));
        let latest_state = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();

        let conn_c = connected.clone();
        let state_c = latest_state.clone();
        let stop_c = stop.clone();
        let tx_c = tx.clone();
        let _ = thread::Builder::new()
            .name("iris-tiny-ipc".into())
            .spawn(move || run_loop(rx, tx_c, conn_c, state_c, stop_c));

        Self {
            connected,
            latest_state,
            outbound: tx,
            stop,
            seq: AtomicU64::new(1),
        }
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Acquire)
    }

    pub fn poll_state(&self) -> Option<IrisBloomState> {
        self.latest_state.lock().ok().and_then(|g| g.clone())
    }

    pub fn request_open_main_ui(&self) {
        let _ = self.outbound.send(Outbound::OpenMainUi);
    }

    pub fn control(&self, request: IpcRequest) -> bool {
        self.is_connected() && self.outbound.send(Outbound::Control(request)).is_ok()
    }

    pub fn next_request_id(&self) -> String {
        let n = self.seq.fetch_add(1, Ordering::Relaxed);
        format!("tiny-{}-{n}", std::process::id())
    }

    pub fn send_quick_action(
        &self,
        action: &str,
        text: &str,
        instruction: Option<String>,
    ) -> Option<Receiver<QuickOutcome>> {
        if !self.is_connected() {
            return None;
        }
        let (reply_tx, reply_rx) = mpsc::channel();
        let request_id = self.next_request_id();
        self.outbound
            .send(Outbound::QuickAction {
                request_id,
                action: action.to_owned(),
                text: text.to_owned(),
                instruction,
                reply: reply_tx,
            })
            .ok()?;
        Some(reply_rx)
    }

    pub fn send_quick_ask(
        &self,
        prompt: &str,
        context: Option<String>,
    ) -> Option<Receiver<QuickOutcome>> {
        if !self.is_connected() {
            return None;
        }
        let (reply_tx, reply_rx) = mpsc::channel();
        let request_id = self.next_request_id();
        self.outbound
            .send(Outbound::QuickAsk {
                request_id,
                prompt: prompt.to_owned(),
                context,
                reply: reply_tx,
            })
            .ok()?;
        Some(reply_rx)
    }
}

fn run_loop(
    rx: Receiver<Outbound>,
    tx_wake: Sender<Outbound>,
    connected: Arc<AtomicBool>,
    latest_state: Arc<Mutex<Option<IrisBloomState>>>,
    stop: Arc<AtomicBool>,
) {
    let pipe_name = iris_ipc::default_pipe_name();
    let mut backoff = Duration::from_millis(500);

    while !stop.load(Ordering::Acquire) {
        // Drain queued requests as Unavailable while offline.
        while let Ok(msg) = rx.try_recv() {
            match msg {
                Outbound::Shutdown => return,
                Outbound::QuickAction { reply, .. } | Outbound::QuickAsk { reply, .. } => {
                    let _ = reply.send(QuickOutcome::Unavailable);
                }
                Outbound::OpenMainUi | Outbound::Control(_) | Outbound::ReaderClosed => {}
            }
        }

        let mut pipe = match iris_ipc::pipe::connect_client(&pipe_name, 250) {
            Ok(p) => p,
            Err(_) => {
                thread::sleep(backoff);
                backoff = (backoff * 2).min(Duration::from_secs(3));
                continue;
            }
        };

        if write_frame(
            &mut pipe,
            &IpcRequest::Hello {
                protocol_version: PROTOCOL_VERSION,
                client: "iris-tiny".into(),
                pid: std::process::id(),
            },
        )
        .is_err()
        {
            thread::sleep(backoff);
            continue;
        }

        match read_frame::<_, IpcMessage>(&mut pipe) {
            Ok(IpcMessage::HelloAck {
                protocol_version, ..
            }) if protocol_version == PROTOCOL_VERSION => {}
            _ => {
                thread::sleep(backoff);
                continue;
            }
        }

        if write_frame(&mut pipe, &IpcRequest::SubscribeState).is_err() {
            continue;
        }

        let Ok(mut reader) = pipe.try_clone() else {
            continue;
        };
        connected.store(true, Ordering::Release);
        backoff = Duration::from_millis(500);

        let pending: Arc<Mutex<HashMap<String, (bool, Sender<QuickOutcome>)>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let reader_stop = Arc::new(AtomicBool::new(false));
        let r_stop = reader_stop.clone();
        let r_state = latest_state.clone();
        let r_pending = pending.clone();
        let r_wake = tx_wake.clone();
        let reader_thread = match thread::Builder::new()
            .name("iris-tiny-ipc-rx".into())
            .spawn(move || read_loop(&mut reader, r_state, r_pending, r_stop, r_wake))
        {
            Ok(thread) => thread,
            Err(_) => {
                connected.store(false, Ordering::Release);
                thread::sleep(backoff);
                continue;
            }
        };

        while !stop.load(Ordering::Acquire) && !reader_stop.load(Ordering::Acquire) {
            match rx.recv() {
                Ok(Outbound::ReaderClosed | Outbound::Shutdown) => break,
                Ok(Outbound::OpenMainUi) => {
                    if write_frame(&mut pipe, &IpcRequest::OpenMainUi).is_err() {
                        break;
                    }
                }
                Ok(Outbound::Control(request)) => {
                    if write_frame(&mut pipe, &request).is_err() {
                        break;
                    }
                }
                Ok(Outbound::QuickAction {
                    request_id,
                    action,
                    text,
                    instruction,
                    reply,
                }) => {
                    pending
                        .lock()
                        .unwrap()
                        // Delivery is uncertain until the server explicitly rejects it.
                        .insert(request_id.clone(), (true, reply));
                    if write_frame(
                        &mut pipe,
                        &IpcRequest::QuickAction {
                            request_id: request_id.clone(),
                            action,
                            text,
                            instruction,
                        },
                    )
                    .is_err()
                    {
                        break;
                    }
                }
                Ok(Outbound::QuickAsk {
                    request_id,
                    prompt,
                    context,
                    reply,
                }) => {
                    pending
                        .lock()
                        .unwrap()
                        .insert(request_id.clone(), (true, reply));
                    if write_frame(
                        &mut pipe,
                        &IpcRequest::QuickAsk {
                            request_id: request_id.clone(),
                            prompt,
                            context,
                        },
                    )
                    .is_err()
                    {
                        break;
                    }
                }
                Err(_) => break,
            }
        }

        reader_stop.store(true, Ordering::Release);
        connected.store(false, Ordering::Release);
        if let Ok(mut g) = latest_state.lock() {
            *g = None;
        }
        // Resolve any in-flight requests strictly without duplicating accepted ones.
        if let Ok(mut map) = pending.lock() {
            for (_, (accepted, reply)) in map.drain() {
                let _ = reply.send(if accepted {
                    QuickOutcome::DisconnectedAfterAccept
                } else {
                    QuickOutcome::Unavailable
                });
            }
        }
        drop(pipe);
        {
            let t = reader_thread;
            // Closing the writer does not interrupt a read on its duplicate.
            // Cancellation can race with the next ReadFile call.
            for _ in 0..100 {
                if t.is_finished() {
                    break;
                }
                unsafe {
                    CancelSynchronousIo(t.as_raw_handle() as _);
                }
                thread::sleep(Duration::from_millis(1));
            }
            if t.is_finished() {
                let _ = t.join();
            }
        }
    }
}

fn read_loop(
    reader: &mut File,
    latest_state: Arc<Mutex<Option<IrisBloomState>>>,
    pending: Arc<Mutex<HashMap<String, (bool, Sender<QuickOutcome>)>>>,
    stop: Arc<AtomicBool>,
    wake: Sender<Outbound>,
) {
    while !stop.load(Ordering::Acquire) {
        let msg: IpcMessage = match read_frame(reader) {
            Ok(m) => m,
            Err(_) => break,
        };
        if stop.load(Ordering::Acquire) {
            break;
        }
        match msg {
            IpcMessage::StateEvent {
                phase,
                iris_speaking,
                voice_active,
                native_voice_active,
                muted,
                sound_muted,
                speech_energy,
                user_speaking,
                emotion,
                generation,
                speech_text,
                speech_duration_ms,
                speech_segment_id,
            } => {
                if let Ok(mut g) = latest_state.lock() {
                    if !stop.load(Ordering::Acquire) {
                        *g = Some(IrisBloomState {
                            phase,
                            iris_speaking,
                            voice_active,
                            native_voice_active,
                            muted,
                            sound_muted,
                            speech_energy,
                            user_speaking,
                            emotion,
                            generation,
                            speech_text,
                            speech_duration_ms,
                            speech_segment_id,
                        });
                    }
                }
            }
            IpcMessage::Ack {
                request_id,
                accepted,
                ..
            } => {
                if let Ok(mut map) = pending.lock() {
                    if accepted {
                        if let Some(entry) = map.get_mut(&request_id) {
                            entry.0 = true;
                        }
                    } else if let Some((_, reply)) = map.remove(&request_id) {
                        let _ = reply.send(QuickOutcome::Unavailable);
                    }
                }
            }
            IpcMessage::Result {
                request_id,
                ok,
                text,
                error,
            } => {
                if let Ok(mut map) = pending.lock() {
                    if let Some((_, reply)) = map.remove(&request_id) {
                        let res = if ok {
                            Ok(text.unwrap_or_default())
                        } else {
                            Err(error.unwrap_or_else(|| "Action failed in Iris Core".into()))
                        };
                        let _ = reply.send(QuickOutcome::Result(res));
                    }
                }
            }
            _ => {}
        }
    }
    stop.store(true, Ordering::Release);
    let _ = wake.send(Outbound::ReaderClosed);
}
