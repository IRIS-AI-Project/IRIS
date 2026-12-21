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
struct RemoteLease {
    id: Option<String>,
    client: crate::files::DeepSeekFiles,
}
impl Drop for RemoteLease {
    fn drop(&mut self) {
        if let Some(id) = self.id.take() {
            let client = self.client.clone();
            tokio::spawn(async move {
                let _ = client.delete(&id).await;
            });
        }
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
    let mut processing: Option<String> = None;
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
            "processing" if processing.is_none() => {
                let mode = String::from_utf8(bytes)
                    .map_err(|_| invalid("Некорректный режим обработки."))?;
                if !matches!(mode.as_str(), "local" | "cloud") {
                    return Err(invalid("Некорректный режим обработки."));
                }
                processing = Some(mode);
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
    let purpose = crate::documents::remote_purpose(&filename)
        .ok_or_else(|| invalid("Неподдерживаемый формат документа."))?;
    if bytes.is_empty() {
        return Err(invalid("Выберите непустой документ."));
    }
    let extension = filename
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    // Text and PDF with a text layer stay local. Other formats require the explicit upload.
    let local = match processing.as_deref() {
        Some("local") => true,
        Some("cloud") => false,
        _ => matches!(extension.as_str(), "txt" | "md" | "pdf"),
    };
    let (name, units, mut remote) = if local {
        let token = cancelled.clone();
        let result = tokio::task::spawn_blocking(move || {
            extract_document(&filename, &bytes, || token.load(Ordering::Relaxed))
        })
        .await
        .map_err(|_| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Ошибка чтения документа.",
            )
        })?
        .map_err(invalid)?;
        (result.0, result.1, None)
    } else {
        let name = filename
            .split(['/', '\\'])
            .next_back()
            .unwrap_or("")
            .chars()
            .filter(|c| !c.is_control())
            .take(200)
            .collect::<String>();
        let client = core.files.clone();
        let upload_name = name.clone();
        // Keep the request alive until its ID is known, even if the HTTP caller disconnects.
        // The lease deletes a remote file when its receiver or session has disappeared.
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let result = client
                .upload(&upload_name, &bytes, purpose)
                .await
                .map(|id| RemoteLease {
                    id: Some(id),
                    client,
                });
            let _ = tx.send(result);
        });
        let lease = rx
            .await
            .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "Ошибка загрузки файла."))?
            .map_err(invalid)?;
        (name, Vec::new(), Some(lease))
    };
    if cancelled.load(Ordering::Relaxed) {
        return Err(error(StatusCode::CONFLICT, "Загрузка отменена."));
    }
    check(&core, &session).await?;
    let doc = core
        .documents
        .lock()
        .unwrap()
        .put(
            &session,
            &id,
            name,
            units,
            remote.as_ref().and_then(|r| r.id.clone()),
        )
        .map_err(invalid)?;
    if let Some(lease) = remote.as_mut() {
        lease.id.take();
    }
    core.flush_files().await;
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
    core.flush_files().await;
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
