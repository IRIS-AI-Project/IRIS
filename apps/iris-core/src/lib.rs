mod backup;
mod coding_history;
pub mod config;
pub mod core;
mod document_http;
mod documents;
mod editor;
mod event;
mod files;
pub mod http;
pub mod ipc;
mod jobs;
mod extraction;
mod memory;
mod provider;
mod recall;
mod reminder_http;
mod reminders;
mod skills;
mod storage;

use chrono::{SecondsFormat, Utc};
use uuid::Uuid;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

fn id() -> String {
    Uuid::new_v4().simple().to_string()
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, false)
}
