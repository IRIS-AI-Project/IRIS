use std::{collections::VecDeque, sync::Mutex};

use serde_json::{Value, json};
use tokio::sync::broadcast;

pub struct Events {
    history: Mutex<VecDeque<Value>>,
    tx: broadcast::Sender<Value>,
    prefix: String,
}

impl Events {
    pub fn new() -> Self {
        Self {
            history: Mutex::new(VecDeque::new()),
            tx: broadcast::channel(128).0,
            prefix: crate::id()[..8].to_owned(),
        }
    }

    pub fn publish(&self, kind: &str, level: &str, message: &str, metadata: Value) {
        let mut history = self.history.lock().unwrap();
        if history.len() == 300 {
            history.pop_front();
        }
        let event = json!({
            "id": format!("{}-{}", self.prefix, crate::id()),
            "type": kind, "level": level, "message": message,
            "created_at": crate::now(), "metadata": metadata
        });
        history.push_back(event.clone());
        let _ = self.tx.send(event);
    }

    pub fn recent(&self, limit: usize) -> Vec<Value> {
        let history = self.history.lock().unwrap();
        history
            .iter()
            .skip(history.len().saturating_sub(limit))
            .cloned()
            .collect()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.tx.subscribe()
    }
}
