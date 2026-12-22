//! Avatar compatibility service for `/avatar/*` REST endpoints and `/ws/avatar` v1/v2.
//! Allows both the 2D desktop host and the optional Unity 3D Player to connect directly
//! to Rust Core without Python.

use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Mutex;
use tokio::sync::broadcast;

#[derive(Clone)]
pub struct AvatarClient {
    pub client_id: String,
    pub version: u16,
    pub renderer_ready: bool,
    pub last_emotion: String,
}

pub struct AvatarService {
    clients: Mutex<HashMap<String, AvatarClient>>,
    pub tx: broadcast::Sender<Value>,
    sleeping: Mutex<bool>,
    muted: Mutex<bool>,
}

impl Default for AvatarService {
    fn default() -> Self {
        Self::new()
    }
}

impl AvatarService {
    pub fn new() -> Self {
        Self {
            clients: Mutex::new(HashMap::new()),
            tx: broadcast::channel(64).0,
            sleeping: Mutex::new(false),
            muted: Mutex::new(false),
        }
    }

    pub fn register(&self, client_id: String, version: u16) -> broadcast::Receiver<Value> {
        if let Ok(mut map) = self.clients.lock() {
            map.insert(
                client_id.clone(),
                AvatarClient {
                    client_id,
                    version,
                    renderer_ready: false,
                    last_emotion: "neutral".into(),
                },
            );
        }
        self.tx.subscribe()
    }

    pub fn unregister(&self, client_id: &str) {
        if let Ok(mut map) = self.clients.lock() {
            map.remove(client_id);
        }
    }

    pub fn handle_inbound(&self, client_id: &str, msg: &Value) {
        let kind = msg["type"].as_str().unwrap_or("");
        if matches!(kind, "ready" | "renderer_ready" | "avatar.ready")
            || msg["renderer_ready"] == true
            || msg["payload"]["renderer_ready"] == true
        {
            if let Ok(mut map) = self.clients.lock() {
                if let Some(c) = map.get_mut(client_id) {
                    c.renderer_ready = true;
                }
            }
        }
    }

    pub fn status(&self) -> Value {
        let map = self.clients.lock().unwrap();
        let clients: Vec<Value> = map
            .values()
            .map(|c| {
                json!({
                    "client_id": c.client_id,
                    "protocol_version": c.version,
                    "renderer_ready": c.renderer_ready,
                    "emotion": c.last_emotion,
                })
            })
            .collect();
        let ready_count = map.values().filter(|c| c.renderer_ready).count();
        json!({
            "enabled": true,
            "client_count": clients.len(),
            "ready_client_count": ready_count,
            "clients": clients,
            "emotion_engine": {
                "active": !*self.sleeping.lock().unwrap(),
                "sleeping": *self.sleeping.lock().unwrap(),
                "muted": *self.muted.lock().unwrap(),
            }
        })
    }

    pub fn broadcast(&self, kind: &str, payload: Value) -> usize {
        let msg = json!({
            "type": kind,
            "protocol_version": 2,
            "timestamp": crate::now(),
            "payload": payload,
        });
        let sent = self.clients.lock().map(|m| m.len()).unwrap_or(0);
        let _ = self.tx.send(msg);
        sent
    }

    pub fn set_sleep(&self, sleep: bool, session_id: Option<&str>) -> Value {
        if let Ok(mut s) = self.sleeping.lock() {
            *s = sleep;
        }
        let sent = self.broadcast("sleep", json!({"sleep": sleep, "session_id": session_id}));
        json!({"sent": sent, "skipped": 0, "sleep": sleep})
    }

    pub fn set_muted(&self, muted: bool) -> Value {
        if let Ok(mut m) = self.muted.lock() {
            *m = muted;
        }
        let sent = self.broadcast("audio.mute", json!({"muted": muted}));
        json!({"muted": muted, "sent": sent})
    }

    pub fn set_presentation(&self, mode: &str, revision: u64) -> Value {
        let sent = self.broadcast("presentation", json!({"mode": mode, "revision": revision}));
        json!({"sent": sent, "skipped": 0})
    }

    pub fn set_emotion(&self, session_id: Option<&str>, emotion: &str, intensity: f64) -> Value {
        if let Ok(mut map) = self.clients.lock() {
            for c in map.values_mut() {
                c.last_emotion = emotion.to_owned();
            }
        }
        let sent = self.broadcast(
            "emotion",
            json!({"session_id": session_id, "emotion": emotion, "intensity": intensity}),
        );
        json!({"sent": sent, "skipped": 0})
    }

    pub fn gesture(
        &self,
        session_id: Option<&str>,
        gesture: &str,
        intensity: f64,
        interrupt: bool,
    ) -> Value {
        let sent = self.broadcast(
            "gesture",
            json!({
                "session_id": session_id,
                "gesture": gesture,
                "intensity": intensity,
                "interrupt": interrupt,
            }),
        );
        json!({"gesture": gesture, "sent": sent, "skipped": 0})
    }

    pub fn stop(&self, session_id: Option<&str>, utterance_id: Option<&str>) -> Value {
        let sent = self.broadcast(
            "stop",
            json!({"session_id": session_id, "utterance_id": utterance_id}),
        );
        json!({"sent": sent, "skipped": 0})
    }
}
