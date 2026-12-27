pub mod audio;
pub mod audio_dsp;
pub mod avatar;
pub mod backup;
pub mod catalog;
pub mod character_state;
mod coding;
mod coding_history;
mod coding_sandbox;
pub mod config;
pub mod core;
pub mod dialogue;
mod dictionaries;
mod maintenance;
mod document_http;
mod documents;
mod editor;
mod environment;
mod event;
mod extraction;
mod files;
pub mod hardware;
pub mod http;
pub mod ipc;
mod jobs;
pub mod memes;
mod memory;
pub mod memory_policy;
pub mod models;
pub mod opinions;
pub mod pipe_ipc;
mod provider;
mod program_intent;
mod recall;
mod reminder_http;
mod reminders;
mod skills;
mod storage;
pub mod telemetry;
pub mod voice;

use chrono::{SecondsFormat, Utc};
use uuid::Uuid;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

fn id() -> String {
    Uuid::new_v4().simple().to_string()
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, false)
}
