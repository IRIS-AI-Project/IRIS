//! Local clients can depend on this contract without depending on HTTP or WebSockets.
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const VERSION: u32 = 1;

#[derive(Debug, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum Command {
    Snapshot,
    CancelText {
        session_id: String,
        utterance_id: Option<String>,
    },
}

#[derive(Debug, Serialize)]
pub struct Snapshot {
    pub protocol_version: u32,
    pub core_generation: String,
    pub text_ready: bool,
    pub active_turn: Option<Value>,
}
