mod backup;
pub mod config;
pub mod core;
mod event;
pub mod http;
pub mod ipc;
mod provider;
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
