//! External avatar protocol service for `/avatar/*` REST endpoints and `/ws/avatar` v1/v2.
//! Preserves protocol compatibility so future renderers can connect directly to Rust Core.

use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Mutex;
use tokio::sync::broadcast;

#[derive(Clone)]
pub struct AvatarClient {
    pub client_id: String,
    pub version: u16,
    pub connected_at: String,
    pub last_heartbeat_at: String,
    pub client_name: Option<String>,
    pub client_version: Option<String>,
    pub platform: Option<String>,
    pub renderer_ready: bool,
    pub state: String,
    pub last_emotion: String,
    pub last_gesture: Option<String>,
    pub current_utterance_id: Option<String>,
    pub current_motion_profile: Option<String>,
}

pub struct AvatarService {
    clients: Mutex<HashMap<String, AvatarClient>>,
    pub tx: broadcast::Sender<Value>,
    sleeping: Mutex<bool>,
    muted: Mutex<bool>,
    current_emotion: Mutex<String>,
    target_emotion: Mutex<String>,
    intensity: Mutex<f64>,
    gesture: Mutex<String>,
    generation: Mutex<u64>,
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
            current_emotion: Mutex::new("neutral".into()),
            target_emotion: Mutex::new("neutral".into()),
            intensity: Mutex::new(0.0),
            gesture: Mutex::new("none".into()),
            generation: Mutex::new(0),
        }
    }

    pub fn register(&self, client_id: String, version: u16) -> broadcast::Receiver<Value> {
        let stamp = crate::now();
        if let Ok(mut map) = self.clients.lock() {
            map.insert(
                client_id.clone(),
                AvatarClient {
                    client_id,
                    version,
                    connected_at: stamp.clone(),
                    last_heartbeat_at: stamp,
                    client_name: None,
                    client_version: None,
                    platform: None,
                    renderer_ready: false,
                    state: "connected".into(),
                    last_emotion: "neutral".into(),
                    last_gesture: None,
                    current_utterance_id: None,
                    current_motion_profile: None,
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
        let payload = if msg["payload"].is_object() { &msg["payload"] } else { msg };
        let stamp = crate::now();
        if let Ok(mut map) = self.clients.lock() {
            if let Some(c) = map.get_mut(client_id) {
                c.last_heartbeat_at = stamp;
                if matches!(kind, "ready" | "renderer_ready" | "avatar.ready")
                    || msg["renderer_ready"] == true
                    || payload["renderer_ready"] == true
                {
                    c.renderer_ready = true;
                    c.state = "ready".into();
                }
                if kind == "hello" {
                    c.client_name = payload["client_name"].as_str().map(str::to_owned);
                    c.client_version = payload["client_version"].as_str().map(str::to_owned);
                    c.platform = payload["platform"].as_str().map(str::to_owned);
                }
                if matches!(kind, "state" | "playback_state") {
                    if let Some(st) = payload["state"].as_str() {
                        c.state = st.to_owned();
                    }
                    if let Some(uid) = payload["utterance_id"].as_str() {
                        c.current_utterance_id = Some(uid.to_owned());
                    }
                    if let Some(mp) = payload["motion_profile"].as_str() {
                        c.current_motion_profile = Some(mp.to_owned());
                    }
                    if let Some(g) = payload["gesture"].as_str() {
                        c.last_gesture = Some(g.to_owned());
                    }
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
                    "connected_at": c.connected_at,
                    "last_heartbeat_at": c.last_heartbeat_at,
                    "client_name": c.client_name,
                    "client_version": c.client_version,
                    "platform": c.platform,
                    "renderer_ready": c.renderer_ready,
                    "state": c.state,
                    "emotion": c.last_emotion,
                    "current_utterance_id": c.current_utterance_id,
                    "current_motion_profile": c.current_motion_profile,
                    "current_gesture": c.last_gesture,
                })
            })
            .collect();
        let ready_count = map.values().filter(|c| c.renderer_ready).count();
        let sleeping = *self.sleeping.lock().unwrap();
        let muted = *self.muted.lock().unwrap();
        let cur_emo = self.current_emotion.lock().unwrap().clone();
        let tgt_emo = self.target_emotion.lock().unwrap().clone();
        let intensity = *self.intensity.lock().unwrap();
        let gesture = self.gesture.lock().unwrap().clone();
        let generation = *self.generation.lock().unwrap();
        json!({
            "enabled": true,
            "protocol_version": 2,
            "broadcast_policy": "all",
            "client_count": clients.len(),
            "ready_client_count": ready_count,
            "clients": clients,
            "emotion_engine": {
                "active": !sleeping,
                "sleeping": sleeping,
                "muted": muted,
                "mapping_valid": true,
                "current_emotion": cur_emo,
                "target_emotion": tgt_emo,
                "intensity": intensity,
                "gesture": gesture,
                "motion_profile": "idle",
                "attack_ms": 180,
                "minimum_hold_ms": 600,
                "release_ms": 400,
                "source_utterance_id": null,
                "generation": generation,
                "speaking": false,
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
        json!({"sent": sent, "skipped": false, "sleep": sleep})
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
        json!({"sent": sent, "skipped": false})
    }

    pub fn set_emotion(&self, session_id: Option<&str>, emotion: &str, intensity: f64) -> Value {
        *self.current_emotion.lock().unwrap() = emotion.to_owned();
        *self.target_emotion.lock().unwrap() = emotion.to_owned();
        *self.intensity.lock().unwrap() = intensity;
        *self.generation.lock().unwrap() += 1;
        if let Ok(mut map) = self.clients.lock() {
            for c in map.values_mut() {
                c.last_emotion = emotion.to_owned();
            }
        }
        let sent = self.broadcast(
            "emotion",
            json!({"session_id": session_id, "emotion": emotion, "intensity": intensity}),
        );
        json!({"sent": sent, "skipped": false})
    }

    pub fn gesture(
        &self,
        session_id: Option<&str>,
        gesture: &str,
        intensity: f64,
        interrupt: bool,
    ) -> Value {
        *self.gesture.lock().unwrap() = gesture.to_owned();
        *self.generation.lock().unwrap() += 1;
        let sent = self.broadcast(
            "gesture",
            json!({
                "session_id": session_id,
                "gesture": gesture,
                "intensity": intensity,
                "interrupt": interrupt,
            }),
        );
        json!({"gesture": gesture, "sent": sent, "skipped": false})
    }

    pub fn stop(&self, session_id: Option<&str>, utterance_id: Option<&str>) -> Value {
        let sent = self.broadcast(
            "stop",
            json!({"session_id": session_id, "utterance_id": utterance_id}),
        );
        json!({"sent": sent, "skipped": false})
    }
}
