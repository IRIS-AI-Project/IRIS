mod backup;
pub mod config;
pub mod core;
mod document_http;
mod documents;
mod event;
pub mod http;
pub mod ipc;
mod jobs;
mod memory;
mod provider;
mod recall;
mod reminder_http;
mod reminders;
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
