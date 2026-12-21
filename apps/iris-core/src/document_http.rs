use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Multipart, Path, Query, State},
    http::StatusCode,
    routing::{delete, get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    core::Core,
    documents::{MAX_BYTES, extract_document},
};

type Reply = Result<Json<Value>, (StatusCode, Json<Value>)>;
type Uploads = Mutex<HashMap<(String, String), Arc<AtomicBool>>>;
static UPLOADS: OnceLock<Uploads> = OnceLock::new();

fn uploads() -> &'static Uploads {
    UPLOADS.get_or_init(Mutex::default)
}
struct UploadGuard {
    key: (String, String),
    cancelled: Arc<AtomicBool>,
}
impl Drop for UploadGuard {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        uploads().lock().unwrap().remove(&self.key);
    }
}
fn error(status: StatusCode, detail: impl ToString) -> (StatusCode, Json<Value>) {
    (status, Json(json!({"detail": detail.to_string()})))
}
fn invalid(detail: impl ToString) -> (StatusCode, Json<Value>) {
    error(StatusCode::UNPROCESSABLE_ENTITY, detail)
}
async fn check(core: &Core, session: &str) -> Result<(), (StatusCode, Json<Value>)> {
    if session.is_empty() || session.chars().count() > 128 {
        return Err(invalid("Некорректный сеанс."));
    }
    core.check_session(session)
        .await
        .map_err(|e| error(StatusCode::CONFLICT, e.detail))
}

pub fn routes() -> Router<Arc<Core>> {
    Router::new()
        .route(
            "/documents",
            post(upload).layer(DefaultBodyLimit::max(MAX_BYTES + 64 * 1024)),
        )
        .route("/documents/current", get(current))
        .route("/documents/{identifier}", delete(remove))
        .route("/documents/{identifier}/sources/{source_id}", get(source))
}

#[derive(Deserialize)]
struct SessionQuery {
    session_id: String,
}

async fn upload(State(core): State<Arc<Core>>, mut form: Multipart) -> Reply {
    let mut session = None;
    let mut id = None;
    let mut file = None;
    while let Some(mut field) = form
        .next_field()
        .await
        .map_err(|_| invalid("Некорректная загрузка."))?
    {
        let key = field.name().unwrap_or("").to_owned();
        let filename = field.file_name().unwrap_or("").to_owned();
        let mut bytes = Vec::new();
        let max = if key == "file" { MAX_BYTES } else { 1024 };
        while let Some(chunk) = field
            .chunk()
            .await
            .map_err(|_| invalid("Некорректная загрузка."))?
        {
            if bytes.len() + chunk.len() > max {
                return Err(invalid("Выберите файл размером до 10 МБ."));
            }
            bytes.extend_from_slice(&chunk);
        }
        match key.as_str() {
            "session_id" if session.is_none() => {
                session =
                    Some(String::from_utf8(bytes).map_err(|_| invalid("Некорректный сеанс."))?)
            }
            "upload_id" if id.is_none() => {
                id = Some(
                    String::from_utf8(bytes)
                        .map_err(|_| invalid("Некорректный идентификатор загрузки."))?,
                )
            }
            "file" if file.is_none() => file = Some((filename, bytes)),
            _ => return Err(invalid("Некорректные поля загрузки.")),
        }
    }
    let session = session.ok_or_else(|| invalid("Не указан сеанс."))?;
    let id = id.ok_or_else(|| invalid("Не указан идентификатор загрузки."))?;
    let (filename, bytes) = file.ok_or_else(|| invalid("Не указан файл."))?;
    if !(16..=64).contains(&id.len()) || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
    {
        return Err(invalid("Некорректный идентификатор загрузки."));
    }
    check(&core, &session).await?;
    let key = (session.clone(), id.clone());
    let cancelled = Arc::new(AtomicBool::new(false));
    {
        let mut pending = uploads().lock().unwrap();
        if pending.len() >= 16 {
            return Err(error(
                StatusCode::TOO_MANY_REQUESTS,
                "Слишком много загрузок.",
            ));
        }
        if pending.contains_key(&key) {
            return Err(error(StatusCode::CONFLICT, "Загрузка уже выполняется."));
        }
        pending.insert(key.clone(), cancelled.clone());
    }
    let _guard = UploadGuard {
        key,
        cancelled: cancelled.clone(),
    };
    let token = cancelled.clone();
    let result = tokio::task::spawn_blocking(move || {
        extract_document(&filename, &bytes, || token.load(Ordering::Relaxed))
    })
    .await;
    if cancelled.load(Ordering::Relaxed) {
        return Err(error(StatusCode::CONFLICT, "Загрузка отменена."));
    }
    let (name, units) = result
        .map_err(|_| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Ошибка чтения документа.",
            )
        })?
        .map_err(invalid)?;
    check(&core, &session).await?;
    let doc = core
        .documents
        .lock()
        .unwrap()
        .put(&session, &id, name, units, None)
        .map_err(invalid)?;
    Ok(Json(doc.metadata()))
}

async fn current(State(core): State<Arc<Core>>, Query(query): Query<SessionQuery>) -> Reply {
    check(&core, &query.session_id).await?;
    let doc = core.documents.lock().unwrap().current(&query.session_id);
    Ok(Json(json!({"document":doc})))
}

async fn remove(
    State(core): State<Arc<Core>>,
    Path(id): Path<String>,
    Query(query): Query<SessionQuery>,
) -> Reply {
    check(&core, &query.session_id).await?;
    if let Some(token) = uploads()
        .lock()
        .unwrap()
        .get(&(query.session_id.clone(), id.clone()))
    {
        token.store(true, Ordering::Relaxed);
    }
    core.documents
        .lock()
        .unwrap()
        .cancel(&query.session_id, &id);
    Ok(Json(json!({"removed":true})))
}

async fn source(
    State(core): State<Arc<Core>>,
    Path((id, source_id)): Path<(String, String)>,
    Query(query): Query<SessionQuery>,
) -> Reply {
    check(&core, &query.session_id).await?;
    let doc = core
        .documents
        .lock()
        .unwrap()
        .get(&query.session_id, &id)
        .map_err(|e| error(StatusCode::NOT_FOUND, e))?;
    let unit = doc
        .units
        .iter()
        .find(|u| u.id == source_id)
        .ok_or_else(|| error(StatusCode::NOT_FOUND, "Фрагмент не найден"))?;
    Ok(Json(json!(unit)))
}
