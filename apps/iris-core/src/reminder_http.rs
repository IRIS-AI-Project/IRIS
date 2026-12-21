use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, patch, post},
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{core::Core, reminders};

#[derive(Deserialize, Default)]
struct ListQuery {
    #[serde(default)]
    due_only: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    title: String,
    due_at: String,
    #[serde(default)]
    timezone_label: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Patch {
    title: Option<String>,
    status: Option<String>,
    due_at: Option<String>,
    delivery_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ack {
    delivery_token: String,
}

type Reply = (StatusCode, Json<Value>);
fn response(status: StatusCode, value: Value) -> Reply {
    (status, Json(value))
}
fn error(status: StatusCode, detail: &str) -> Reply {
    response(status, json!({"detail": detail}))
}
fn storage_error() -> Reply {
    error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Не удалось выполнить операцию с напоминаниями.",
    )
}
fn operation_error(err: anyhow::Error) -> Reply {
    let detail = err.to_string();
    if detail == "Напоминание не найдено" {
        return error(StatusCode::NOT_FOUND, &detail);
    }
    if detail.starts_with("Укажите")
        || detail.starts_with("Выберите")
        || detail.starts_with("Неизвестн")
        || detail.starts_with("Срок или состояние")
        || detail.starts_with("Ожидается")
    {
        return error(StatusCode::UNPROCESSABLE_ENTITY, &detail);
    }
    storage_error()
}
fn inactive() -> Reply {
    error(StatusCode::CONFLICT, "Напоминания недоступны.")
}

pub fn routes() -> Router<Arc<Core>> {
    Router::new()
        .route("/reminders", get(list).post(create))
        .route("/reminders/{identifier}", patch(update))
        .route("/reminders/{identifier}/ack", post(acknowledge))
}

async fn list(State(core): State<Arc<Core>>, Query(query): Query<ListQuery>) -> Reply {
    let result = core
        .store
        .call(move |p| {
            if query.due_only && p.settings.public()["reminders_enabled"].as_bool() == Some(false) {
                return Ok(Ok(json!([])));
            }
            Ok(reminders::list(&p.db, query.due_only))
        })
        .await;
    match result {
        Ok(Ok(items)) => response(StatusCode::OK, json!({"items":items})),
        _ => storage_error(),
    }
}

async fn create(State(core): State<Arc<Core>>, Json(payload): Json<Create>) -> Reply {
    let result = core
        .store
        .call(move |p| {
            if p.settings.public()["reminders_enabled"].as_bool() == Some(false) {
                return Ok(None);
            }
            Ok(Some(reminders::create(
                &p.db,
                &payload.title,
                &payload.due_at,
                &payload.timezone_label,
                None,
            )))
        })
        .await;
    match result {
        Ok(Some(Ok(item))) => {
            core.events.publish(
                "reminder.created",
                "info",
                "Напоминание сохранено",
                item.clone(),
            );
            core.reminder_wake.notify_one();
            response(StatusCode::OK, item)
        }
        Ok(Some(Err(err))) => operation_error(err),
        Ok(None) => inactive(),
        Err(_) => storage_error(),
    }
}

async fn update(
    State(core): State<Arc<Core>>,
    Path(id): Path<String>,
    Json(payload): Json<Patch>,
) -> Reply {
    let patch = json!({"title":payload.title,"status":payload.status,"due_at":payload.due_at,"delivery_token":payload.delivery_token});
    let result = core
        .store
        .call(move |p| {
            if p.settings.public()["reminders_enabled"].as_bool() == Some(false) {
                return Ok(None);
            }
            Ok(Some(reminders::update(&p.db, &id, &patch)))
        })
        .await;
    match result {
        Ok(Some(Ok(item))) => {
            core.reminder_wake.notify_one();
            response(StatusCode::OK, item)
        }
        Ok(Some(Err(err))) => operation_error(err),
        Ok(None) => inactive(),
        Err(_) => storage_error(),
    }
}

async fn acknowledge(
    State(core): State<Arc<Core>>,
    Path(id): Path<String>,
    Json(payload): Json<Ack>,
) -> Reply {
    if payload.delivery_token.is_empty() || payload.delivery_token.chars().count() > 100 {
        return error(StatusCode::UNPROCESSABLE_ENTITY, "Укажите токен доставки.");
    }
    let result = core
        .store
        .call(move |p| {
            if p.settings.public()["reminders_enabled"].as_bool() == Some(false) {
                return Ok(None);
            }
            Ok(Some(reminders::acknowledge(
                &p.db,
                &id,
                &payload.delivery_token,
            )))
        })
        .await;
    match result {
        Ok(Some(Ok(acknowledged))) => {
            core.reminder_wake.notify_one();
            response(StatusCode::OK, json!({"acknowledged":acknowledged}))
        }
        Ok(Some(Err(err))) => operation_error(err),
        Ok(None) => inactive(),
        Err(_) => storage_error(),
    }
}
