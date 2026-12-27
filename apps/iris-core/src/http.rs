use std::{sync::Arc, time::Duration};

use axum::{
    Json, Router,
    extract::{
        DefaultBodyLimit, Path, Query, Request, State,
        rejection::JsonRejection,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, patch, post},
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::sync::broadcast;
use tower_http::cors::{AllowOrigin, CorsLayer};

use crate::core::{Chat, Core, Error, ErrorKind};

type Result<T> = std::result::Result<T, HttpError>;
type HttpResult = Result<Json<Value>>;

struct HttpError {
    status: StatusCode,
    detail: std::borrow::Cow<'static, str>,
}

impl HttpError {
    fn new(status: StatusCode, detail: impl Into<std::borrow::Cow<'static, str>>) -> Self {
        Self {
            status,
            detail: detail.into(),
        }
    }

    fn invalid(detail: impl Into<std::borrow::Cow<'static, str>>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, detail)
    }

    fn unavailable(detail: impl Into<std::borrow::Cow<'static, str>>) -> Self {
        Self::new(StatusCode::SERVICE_UNAVAILABLE, detail)
    }
}

impl From<Error> for HttpError {
    fn from(error: Error) -> Self {
        let status = match error.kind {
            ErrorKind::Invalid => StatusCode::UNPROCESSABLE_ENTITY,
            ErrorKind::UnsupportedValue => StatusCode::BAD_REQUEST,
            ErrorKind::Conflict => StatusCode::CONFLICT,
            ErrorKind::Busy => StatusCode::TOO_MANY_REQUESTS,
            ErrorKind::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
            ErrorKind::Internal => StatusCode::INTERNAL_SERVER_ERROR,
            ErrorKind::Provider => StatusCode::BAD_GATEWAY,
            ErrorKind::UnsupportedFeature => StatusCode::NOT_IMPLEMENTED,
        };
        Self::new(status, error.detail)
    }
}

impl IntoResponse for HttpError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({"detail":self.detail}))).into_response()
    }
}

pub fn router(core: Arc<Core>) -> Router {
    let rest = Router::new()
        .route("/health", get(|| async { Json(json!({"status":"ok"})) }))
        .merge(crate::document_http::routes())
        .merge(crate::editor::routes())
        .merge(crate::reminder_http::routes())
        .route("/status", get(status))
        .route("/readiness", get(readiness))
        .route("/settings/public", get(settings))
        .route("/settings/voice-style", patch(patch_settings))
        .route("/settings/voice-expression", patch(patch_settings))
        .route("/settings/pronunciations", get(read_dictionary).put(write_dictionary))
        .route("/settings/stt-terms", get(read_dictionary).put(write_dictionary))
        .route("/backups/{name}", axum::routing::delete(delete_backup))
        .route("/timeline/history", axum::routing::delete(clear_history))
        .route("/memory/reset-all", post(reset_all))
        .route("/memory/clear", post(clear_memory))
        .route("/settings/runtime", patch(patch_settings))
        .route("/conversation/session", post(open_session))
        .route("/conversation/session/reset", post(reset_session))
        .route("/conversation/usage", get(conversation_usage))
        .route("/conversation/state", get(conversation_state))
        .route("/conversation/state/events", get(conversation_state_events))
        .route("/conversation/state/debug", get(conversation_state_debug))
        .route("/conversation/state/reset", post(conversation_state_reset))
        .route("/conversation/state/mood/reset", post(conversation_mood_reset))
        .route("/conversation/state/relationship/reset", post(conversation_rel_reset))
        .route("/conversation/state/reflections", get(conversation_reflections))
        .route("/conversation/state/reflections/{id}", axum::routing::delete(delete_reflection))
        .route("/conversation/state/reflections/settings", get(get_reflection_settings).patch(patch_reflection_settings))
        .route("/conversation/debug/{session_id}", get(conversation_debug))
        .route("/debug/llm/usage", get(llm_usage))
        .route("/debug/llm/stats", get(llm_stats))
        .route("/debug/llm/total-tokens", get(llm_total_tokens))
        .route("/debug/llm/records", get(llm_records))
        .route("/debug/llm/reset", post(llm_reset))
        .route("/meme-library", get(list_memes).post(add_meme))
        .route("/meme-library/{id}", patch(edit_meme).delete(delete_meme))
        .route("/opinions", get(list_opinions).post(save_opinion))
        .route("/opinions/{id}", patch(toggle_opinion))
        .route("/opinions/{id}/history", get(opinion_history))
        .route("/maintenance/preview", get(maintenance_preview))
        .route("/memory-context/{message_id}", get(memory_context_get))
        .route("/memory-context/exclude-next", post(memory_context_exclude))
        .route("/timeline/range", axum::routing::delete(delete_timeline_range))
        .route("/timeline/messages/{id}/context", get(message_context))
        .route("/episodes", get(list_episodes))
        .route("/episodes/{id}", get(get_episode).delete(delete_episode))
        .route("/episodes/current/close", post(close_current_episode))
        .merge(crate::coding::routes())
        .route("/coding/tasks", get(coding_list))
        .route("/coding/tasks/{key}", get(coding_detail))
        .route("/coding/tasks/{key}/cancel", post(coding_cancel))
        .route("/timeline", get(timeline))
        .route("/timeline/journal", get(journal))
        .route("/timeline/journal/overview", get(overview))
        .route("/memory", get(memories).post(autonomous_only))
        .route("/memory/retrieval/explain", get(explain))
        .route("/memory/reindex", post(reindex))
        .route("/memory/index/status", get(index_status))
        .route("/memory/diagnostics", get(memory_diagnostics))
        .route("/memory/{key}", patch(edit_memory).delete(delete_memory))
        .route("/memory/{key}/restore", post(restore_memory))
        .route("/memory/{key}/purge", axum::routing::delete(purge_memory))
        .route("/memory/{key}/confirm", post(autonomous_only))
        .route("/memory/{key}/reject", post(autonomous_only))
        .route("/memory/merge", post(autonomous_only))
        .route("/memory/topics", get(topics).post(autonomous_only))
        .route("/memory/topics/{id}", patch(patch_topic))
        .route("/memory/topics/{id}/merge/{merged_id}", post(autonomous_only))
        .route("/memory/conflicts", get(conflicts))
        .route("/memory/commitments/{key}/close", post(close_commitment))
        .route("/memory/commitments/{key}", patch(patch_commitment))
        .route("/memory/commitments", get(commitments).post(autonomous_only))
        .route("/memory/profile", get(memory_profile))
        .route("/memory/{key}/audit", get(audit_memory))
        .route("/timeline/messages", get(messages))
        .route("/timeline/search", get(search))
        .route("/chat", post(chat))
        .route("/chat/live", post(live_chat))
        .route("/voice/interrupt", post(cancel))
        .route("/voice/devices", get(voice_devices))
        .route("/voice/state", get(voice_state))
        .route("/voice/start", post(voice_start))
        .route("/voice/stop", post(voice_stop))
        .route("/voice/mute", post(voice_mute))
        .route("/voice/volume", axum::routing::put(voice_volume))
        .route("/voice/preview", post(voice_preview))
        .route("/debug/voice/latency", get(voice_latency))
        .route("/debug/voice/diagnostics", get(voice_diagnostics))
        .route("/ui/state", get(get_ui_state).put(put_ui_state))
        .route("/avatar/status", get(avatar_status))
        .route("/avatar/overlay", get(avatar_overlay_get).put(avatar_overlay_put))
        .route("/avatar/sleep", post(avatar_sleep))
        .route("/avatar/audio/mute", post(avatar_audio_mute))
        .route("/avatar/presentation", post(avatar_presentation))
        .route("/avatar/stop", post(avatar_stop))
        .route("/avatar/test/emotion", post(avatar_test_emotion))
        .route("/avatar/test/gesture", post(avatar_test_gesture))
        .route("/avatar/test/speak", post(avatar_test_speak))
        .route("/events", get(events))
        .route("/backups", get(list_backups).post(create_backup))
        .route("/models", get(models))
        .route("/models/{id}", axum::routing::delete(delete_model))
        .route("/models/{id}/install", post(install_model))
        .route("/models/{id}/cancel", post(cancel_model))
        .route("/voice/unload", post(unload_voice))
        .route("/voice/preparation/{action}", post(prepare_voice))
        .route("/internal/game-mode", axum::routing::put(game_mode))
        .route("/internal/shutdown", post(shutdown))
        .fallback(unsupported)
        .layer(middleware::from_fn_with_state(core.clone(), rest_auth));
    rest.route("/ws/events", get(events_socket))
        .route("/ws/voice/{session_id}", get(voice_socket))
        .route("/ws/voice-input/{session_id}", get(voice_input_socket))
        .route("/ws/avatar", get(avatar_socket))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(
            CorsLayer::new()
                .allow_origin(AllowOrigin::predicate(|origin, _| allowed_origin(origin)))
                .allow_methods([
                    Method::GET,
                    Method::POST,
                    Method::PATCH,
                    Method::DELETE,
                    Method::PUT,
                    Method::OPTIONS,
                ])
                .allow_headers([
                    axum::http::header::CONTENT_TYPE,
                    axum::http::HeaderName::from_static("x-neuroasist-token"),
                ]),
        )
        .with_state(core)
}

fn allowed_origin(origin: &HeaderValue) -> bool {
    let Ok(value) = origin.to_str() else {
        return false;
    };
    if matches!(
        value,
        "tauri://localhost" | "http://tauri.localhost" | "https://tauri.localhost"
    ) {
        return true;
    }
    reqwest::Url::parse(value).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none()
    })
}

async fn rest_auth(State(core): State<Arc<Core>>, request: Request, next: Next) -> Response {
    let token = request
        .headers()
        .get("x-neuroasist-token")
        .and_then(|value| value.to_str().ok());
    if !core.config.authorized(token) {
        return HttpError::new(
            StatusCode::UNAUTHORIZED,
            "Desktop core authentication required",
        )
        .into_response();
    }
    if core.shutdown_token().is_cancelled() {
        return HttpError::unavailable("Core is stopping").into_response();
    }
    next.run(request).await
}

async fn unsupported() -> HttpError {
    HttpError::new(StatusCode::NOT_FOUND, "Route unavailable in Rust text mode")
}

async fn status(State(core): State<Arc<Core>>) -> Json<Value> {
    Json(core.status().await)
}

#[derive(Deserialize)]
struct Readiness {
    include_models: Option<bool>,
}

async fn readiness(State(core): State<Arc<Core>>, Query(query): Query<Readiness>) -> HttpResult {
    Ok(Json(
        core.readiness(query.include_models.unwrap_or(true)).await?,
    ))
}

async fn delete_model(State(core): State<Arc<Core>>, Path(id): Path<String>) -> HttpResult {
    crate::catalog::remove(&core.models.root, &id).map_err(|_| HttpError::new(StatusCode::NOT_FOUND, "Unknown model"))?;
    Ok(Json(core.models.catalog.run(&core.models.root, &id, "list").map_err(|_| HttpError::new(StatusCode::NOT_FOUND, "Unknown model"))?))
}

async fn install_model(State(core): State<Arc<Core>>, Path(id): Path<String>) -> HttpResult {
    core.models.catalog.run(&core.models.root, &id, "install").map(Json).map_err(|_| HttpError::new(StatusCode::NOT_FOUND, "Unknown model"))
}

async fn cancel_model(State(core): State<Arc<Core>>, Path(id): Path<String>) -> HttpResult {
    core.models.catalog.run(&core.models.root, &id, "cancel").map(Json).map_err(|_| HttpError::new(StatusCode::NOT_FOUND, "Unknown model"))
}

async fn models(State(core): State<Arc<Core>>) -> Json<Value> {
    Json(json!({"models":core.models.catalog.list(&core.models.root),"directory":core.models.root}))
}

async fn unload_voice(State(core): State<Arc<Core>>) -> HttpResult {
    let settings = core.settings().await?;
    // Dropping an HTTP request must not leave the preparation in "unloading"
    // with only a subset of workers stopped.
    let task = tokio::spawn(async move {
        if core.voice.active.load(std::sync::atomic::Ordering::Acquire) {
            core.stop_native_voice();
        }
        let snapshot = core.models.unload_voice(&settings).await;
        core.events.publish("voice.preparation_changed", "info", "Voice models unloaded", snapshot.clone());
        snapshot
    });
    task.await.map(Json).map_err(|_| HttpError::unavailable("Could not unload voice models"))
}

async fn game_mode(State(core): State<Arc<Core>>, Json(body): Json<Value>) -> HttpResult {
    let profile = match body.get("profile") {
        Some(Value::Null) => None,
        Some(Value::String(s)) if matches!(s.as_str(), "voice" | "all" | "tts") => Some(s.clone()),
        _ => return Err(HttpError::invalid("Invalid profile")),
    };
    let settings = core.settings().await?;
    // Finish the serialized transition even if the shell disconnects or
    // retries while an inference process is still shutting down.
    tokio::spawn(async move {
        if matches!(profile.as_deref(), Some("voice" | "all"))
            && core.voice.active.load(std::sync::atomic::Ordering::Acquire)
        {
            core.stop_native_voice();
        }
        core.models.game(profile.as_deref(), &settings).await;
        core.events.publish("game_mode.changed", "info", "Applied model profile", body);
    }).await.map_err(|_| HttpError::unavailable("Could not apply game profile"))?;
    Ok(Json(json!({"settled":true,"error":null})))
}
async fn prepare_voice(State(core): State<Arc<Core>>, Path(action): Path<String>) -> HttpResult {
    let settings = core.settings().await?;
    let snapshot = core
        .models
        .prepare_action(&action, &settings)
        .map_err(|_| HttpError::invalid("Unknown voice action"))?;
    core.events.publish("voice.preparation_changed", "info", "Voice preparation updated", snapshot.clone());
    Ok(Json(snapshot))
}
async fn settings(State(core): State<Arc<Core>>) -> HttpResult {
    Ok(Json(core.settings().await?))
}

async fn patch_settings(
    State(core): State<Arc<Core>>,
    body: std::result::Result<Json<Map<String, Value>>, JsonRejection>,
) -> HttpResult {
    Ok(Json(core.patch_settings(read_json(body)?).await?))
}

async fn open_session(State(core): State<Arc<Core>>) -> HttpResult {
    Ok(Json(core.session(None).await?))
}

#[derive(Deserialize)]
struct SessionReset {
    boundary_reason: Option<String>,
}

async fn reset_session(
    State(core): State<Arc<Core>>,
    payload: std::result::Result<Option<Json<SessionReset>>, JsonRejection>,
) -> HttpResult {
    let reason = payload
        .map_err(json_error)?
        .and_then(|v| v.0.boundary_reason)
        .unwrap_or_else(|| "new_dialog".to_owned());
    if !matches!(reason.as_str(), "new_dialog" | "manual_reset") {
        return Err(HttpError::invalid("Invalid boundary reason"));
    }
    Ok(Json(core.session(Some(reason)).await?))
}

async fn timeline(State(core): State<Arc<Core>>) -> HttpResult {
    Ok(Json(core.timeline().await?))
}

#[derive(Deserialize)]
struct History {
    limit: Option<u32>,
    offset: Option<u64>,
    session_id: Option<String>,
    episode_id: Option<String>,
}

async fn messages(State(core): State<Arc<Core>>, Query(query): Query<History>) -> HttpResult {
    let limit = checked_limit(query.limit, 50, 200)?;
    let offset = query.offset.unwrap_or_default();
    if offset > i64::MAX as u64
        || [&query.session_id, &query.episode_id]
            .into_iter()
            .flatten()
            .any(|key| key.is_empty() || key.chars().count() > 128)
    {
        return Err(HttpError::invalid("Invalid history filter"));
    }
    Ok(Json(
        core.messages(limit, offset, query.session_id, query.episode_id)
            .await?,
    ))
}

#[derive(Deserialize)]
struct Search {
    q: String,
    limit: Option<u32>,
}

async fn search(State(core): State<Arc<Core>>, Query(query): Query<Search>) -> HttpResult {
    let limit = checked_limit(query.limit, 20, 100)?;
    if query.q.is_empty() || query.q.chars().count() > 200 {
        return Err(HttpError::invalid("Invalid search query"));
    }
    Ok(Json(core.search(query.q, limit).await?))
}

async fn chat(
    State(core): State<Arc<Core>>,
    body: std::result::Result<Json<Chat>, JsonRejection>,
) -> HttpResult {
    Ok(Json(core.chat(read_json(body)?, false).await?))
}

async fn live_chat(
    State(core): State<Arc<Core>>,
    body: std::result::Result<Json<Chat>, JsonRejection>,
) -> HttpResult {
    Ok(Json(core.chat(read_json(body)?, true).await?))
}

#[derive(Deserialize)]
struct Cancel {
    session_id: Option<String>,
    utterance_id: Option<String>,
}

async fn cancel(
    State(core): State<Arc<Core>>,
    body: std::result::Result<Json<Cancel>, JsonRejection>,
) -> HttpResult {
    let cancel = read_json(body)?;
    let session = cancel.session_id.as_deref().unwrap_or("default");
    let utterance = cancel.utterance_id.as_deref();
    if session.is_empty()
        || session.chars().count() > 200
        || utterance.is_some_and(|id| id.chars().count() > 200)
    {
        return Err(HttpError::invalid("Invalid interruption target"));
    }
    let cancelled = core.cancel(session, utterance).await?;
    Ok(Json(
        json!({"status":"cancelled", "session_id":session, "cancelled":{"batch": if cancelled { 1 } else { 0 }, "live": 0}}),
    ))
}

async fn voice_devices() -> Json<Value> {
    let catalog = crate::audio::enumerate_devices();
    Json(serde_json::to_value(catalog).unwrap_or_else(|_| json!({"inputs":[],"outputs":[],"native":false})))
}

async fn voice_state(State(core): State<Arc<Core>>) -> Json<Value> {
    let mut state = core.voice.state_json();
    state["hardware"] = core.hardware_info().to_json();
    state["models_runtime"] = core.models.list();
    Json(state)
}

async fn voice_start(
    State(core): State<Arc<Core>>,
    body: Option<Json<Value>>,
) -> HttpResult {
    let session = body
        .and_then(|Json(v)| v["session_id"].as_str().map(str::to_owned));
    let state = core
        .start_native_voice(session)
        .await
        .map_err(|err| HttpError::unavailable(err.to_string()))?;
    Ok(Json(state))
}

async fn voice_stop(State(core): State<Arc<Core>>) -> Json<Value> {
    Json(core.stop_native_voice())
}

async fn voice_mute(State(core): State<Arc<Core>>, Json(body): Json<Value>) -> HttpResult {
    let muted = body["muted"]
        .as_bool()
        .ok_or_else(|| HttpError::invalid("muted boolean required"))?;
    Ok(Json(core.set_voice_muted(muted).await?))
}

async fn voice_volume(State(core): State<Arc<Core>>, Json(body): Json<Value>) -> HttpResult {
    let vol = body["volume"]
        .as_f64()
        .ok_or_else(|| HttpError::invalid("volume number required"))?;
    Ok(Json(core.set_voice_volume(vol).await?))
}

async fn voice_latency(State(core): State<Arc<Core>>, Query(q): Query<EventQuery>) -> Json<Value> {
    Json(core.voice.latency_snapshot(q.limit.unwrap_or(30) as usize))
}

async fn voice_diagnostics(State(core): State<Arc<Core>>) -> HttpResult {
    let mut diag = core.voice.diagnostics_json();
    diag["models_runtime"] = core.models.list();
    if let Ok(rd) = core.readiness(false).await {
        diag["readiness"] = json!({
            "phase": rd["phase"],
            "stt": rd["stt"],
            "vad": rd["vad"],
            "turn": rd["turn"],
            "tts": rd["tts"],
            "live_ready": rd["live_ready"],
            "voice_preparation": rd["voice_preparation"],
        });
    }
    Ok(Json(diag))
}

async fn voice_preview(State(core): State<Arc<Core>>) -> std::result::Result<Response, HttpError> {
    let settings = core.settings().await?;
    let epoch = core
        .models
        .epoch(crate::models::Kind::Tts)
        .map_err(|_| HttpError::unavailable("Voice synthesis model unavailable"))?;
    let lexicon = core.load_pronunciation_lexicon().await;
    let phrase = "Привет! Это проверка голоса Ирис. Если ты меня слышишь, звук настроен.";
    let (m, _) = core
        .models
        .request(
            crate::models::Kind::Accent,
            json!({"text": phrase, "pronunciations": lexicon}),
            &[],
        )
        .await
        .map_err(|_| HttpError::unavailable("Accent model unavailable"))?;
    let (_, pcm) = core
        .models
        .request(
            crate::models::Kind::Tts,
            json!({
                "delivery": true,
                "model_text": m["model_text"],
                "voice": settings["voice_tts_voice"],
                "style": settings["voice_tts_style"],
                "expression": settings["voice_tts_expression_level"],
                "tempo": settings["voice_playback_rate"],
            }),
            &[],
        )
        .await
        .map_err(|_| HttpError::unavailable("TTS synthesis failed"))?;
    if epoch.is_cancelled() {
        return Err(HttpError::unavailable("Voice model unloaded"));
    }
    let wav = pcm16_to_wav(&pcm, 44_100);
    Ok((
        StatusCode::OK,
        [(axum::http::header::CONTENT_TYPE, "audio/wav")],
        wav,
    )
        .into_response())
}

pub(crate) fn pcm16_to_wav(pcm: &[u8], sample_rate: u32) -> Vec<u8> {
    let byte_len = pcm.len() as u32;
    let mut out = Vec::with_capacity(44 + pcm.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + byte_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&byte_len.to_le_bytes());
    out.extend_from_slice(pcm);
    out
}

async fn get_ui_state(State(core): State<Arc<Core>>) -> Json<Value> {
    let val = core.ui_state.lock().map(|g| g.clone()).unwrap_or_else(|_| json!({}));
    Json(val)
}

async fn put_ui_state(State(core): State<Arc<Core>>, Json(body): Json<Value>) -> Json<Value> {
    if let Ok(mut g) = core.ui_state.lock() {
        *g = body.clone();
    }
    Json(body)
}

async fn avatar_status(State(core): State<Arc<Core>>) -> Json<Value> {
    Json(core.avatar.status())
}

async fn avatar_overlay_get(State(core): State<Arc<Core>>) -> HttpResult {
    let s = core.settings().await?;
    Ok(Json(json!({
        "visible": s["avatar_overlay_visible"].as_bool().unwrap_or(true),
        "always_on_top": s["avatar_overlay_always_on_top"].as_bool().unwrap_or(true),
        "locked": s["avatar_overlay_locked"].as_bool().unwrap_or(false),
        "desktop_mode": s["avatar_overlay_desktop_mode"].as_str().unwrap_or("full_body"),
        "layouts": s["avatar_overlay_layouts"],
        "subtitles_enabled": s["avatar_overlay_subtitles_enabled"].as_bool().unwrap_or(true),
        "subtitle_position": s["avatar_overlay_subtitle_position"].as_str().unwrap_or("below"),
        "scale": s["avatar_overlay_scale"].as_f64().unwrap_or(1.0),
        "monitor": s["avatar_overlay_monitor"].as_str().unwrap_or("primary"),
        "x": s["avatar_overlay_x"].as_f64().unwrap_or(80.0),
        "y": s["avatar_overlay_y"].as_f64().unwrap_or(80.0),
        "width": s["avatar_overlay_width"].as_f64().unwrap_or(320.0),
        "height": s["avatar_overlay_height"].as_f64().unwrap_or(480.0),
    })))
}

async fn avatar_overlay_put(State(core): State<Arc<Core>>, Json(body): Json<Value>) -> HttpResult {
    let mut patch = Map::new();
    if let Some(obj) = body.as_object() {
        for (k, v) in obj {
            if k == "layouts" && v.is_object() {
                let current = core.settings().await?;
                let mut merged = current["avatar_overlay_layouts"].as_object().cloned().unwrap_or_default();
                for (mk, mv) in v.as_object().unwrap() {
                    merged.insert(mk.clone(), mv.clone());
                }
                patch.insert("avatar_overlay_layouts".into(), Value::Object(merged));
            } else {
                patch.insert(format!("avatar_overlay_{k}"), v.clone());
            }
        }
    }
    core.patch_settings(patch).await?;
    let overlay = avatar_overlay_get(State(core.clone())).await?;
    core.avatar.broadcast("overlay.updated", overlay.0.clone());
    core.events.publish("avatar.overlay_updated", "info", "Avatar overlay updated", overlay.0.clone());
    Ok(overlay)
}

async fn avatar_sleep(State(core): State<Arc<Core>>, Json(body): Json<Value>) -> Json<Value> {
    let sleep = body["sleep"].as_bool().unwrap_or(false);
    if sleep {
        core.voice.set_phase(iris_ipc::IrisBloomPhase::Sleeping, false);
    } else {
        core.voice.set_phase(iris_ipc::IrisBloomPhase::Idle, false);
    }
    Json(core.avatar.set_sleep(sleep, body["session_id"].as_str()))
}

async fn avatar_audio_mute(State(core): State<Arc<Core>>, Json(body): Json<Value>) -> Json<Value> {
    let muted = body["muted"].as_bool().unwrap_or(false);
    Json(core.avatar.set_muted(muted))
}

async fn avatar_presentation(State(core): State<Arc<Core>>, Json(body): Json<Value>) -> Json<Value> {
    Json(core.avatar.set_presentation(
        body["mode"].as_str().unwrap_or("desktop_overlay"),
        body["revision"].as_u64().unwrap_or(0),
    ))
}

async fn avatar_stop(State(core): State<Arc<Core>>, Json(body): Json<Value>) -> Json<Value> {
    Json(core.avatar.stop(body["session_id"].as_str(), body["utterance_id"].as_str()))
}

async fn avatar_test_emotion(State(core): State<Arc<Core>>, Json(body): Json<Value>) -> Json<Value> {
    Json(core.set_avatar_emotion(
        body["session_id"].as_str(),
        body["emotion"].as_str().unwrap_or("neutral"),
        body["intensity"].as_f64().unwrap_or(0.8),
    ))
}

async fn avatar_test_gesture(State(core): State<Arc<Core>>, Json(body): Json<Value>) -> Json<Value> {
    Json(core.avatar.gesture(
        body["session_id"].as_str(),
        body["gesture"].as_str().unwrap_or("greeting"),
        body["intensity"].as_f64().unwrap_or(0.8),
        body["interrupt"].as_bool().unwrap_or(false),
    ))
}

async fn avatar_test_speak(State(core): State<Arc<Core>>, Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
    let text = body["text"].as_str().unwrap_or("Проверка аватара.").to_owned();
    let req_id = crate::id();
    let sent = core.avatar.broadcast("speak", json!({"voice_request_id": req_id, "text": text}));
    (StatusCode::ACCEPTED, Json(json!({"voice_request_id": req_id, "status": "queued", "sent": sent})))
}

async fn avatar_socket(
    State(core): State<Arc<Core>>,
    Query(options): Query<SocketOptions>,
    socket: WebSocketUpgrade,
) -> Result<Response> {
    authenticate_socket(&core, &options)?;
    let version = options.version.unwrap_or(1);
    if !matches!(version, 1 | 2) {
        return Err(HttpError::new(
            StatusCode::FORBIDDEN,
            "Unsupported avatar WebSocket version",
        ));
    }
    let client_id = crate::id();
    let mut rx = core.avatar.register(client_id.clone(), version);
    core.events.publish("avatar.connected", "info", "Avatar client connected", json!({"client_id": client_id}));
    Ok(socket.max_message_size(64 * 1024).on_upgrade(move |mut socket| async move {
        let shutdown = core.shutdown_token();
        loop {
            tokio::select! {
                _ = shutdown.cancelled() => break,
                input = socket.recv() => match input {
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(v) = serde_json::from_str::<Value>(&text) {
                            core.avatar.handle_inbound(&client_id, &v);
                        }
                    }
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    _ => {}
                },
                msg = rx.recv() => match msg {
                    Ok(payload) => if !send(&mut socket, payload).await { break; },
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
        core.avatar.unregister(&client_id);
        core.events.publish("avatar.disconnected", "info", "Avatar client disconnected", json!({"client_id": client_id}));
    }))
}

struct WsInputGuard(Arc<crate::voice::VoiceRuntime>, Arc<crate::models::Models>);
impl Drop for WsInputGuard {
    fn drop(&mut self) {
        self.0
            .ws_input_sessions
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        self.1.voice_session_ended();
        if !self.0.is_any_voice_active() && !self.0.is_browser_speaking() {
            self.0.set_phase(iris_ipc::IrisBloomPhase::Idle, false);
        }
    }
}

fn pcm16_rms(bytes: &[u8]) -> f32 {
    let n = bytes.len() / 2;
    if n == 0 {
        return 0.0;
    }
    let mut sum = 0.0f64;
    for pair in bytes.chunks_exact(2) {
        let s = i16::from_le_bytes([pair[0], pair[1]]) as f64 / 32768.0;
        sum += s * s;
    }
    (sum / n as f64).sqrt() as f32
}

async fn dispatch_feed_events(
    socket: &mut WebSocket,
    core: &Arc<Core>,
    session: &str,
    generation: u64,
    events: Vec<crate::voice::FeedEvent>,
) -> bool {
    use crate::voice::FeedEvent;
    for ev in events {
        match ev {
            FeedEvent::SpeechStarted => {
                core.voice.update_diagnostics(|d| {
                    d.speech_starts += 1;
                    d.last_stage = Some("speech_started".into());
                });
                core.voice.user_speech_started();
                if !send(
                    socket,
                    json!({"type": "voice.input.speech_started", "generation": generation}),
                )
                .await
                {
                    return false;
                }
            }
            FeedEvent::VadFallback { reason } => {
                core.voice.update_diagnostics(|d| {
                    d.vad_provider = Some("energy".into());
                    d.vad_fallback_reason = Some(reason.clone());
                    d.last_stage = Some("vad_fallback".into());
                });
                core.events.publish(
                    "voice.vad_fallback",
                    "warning",
                    "Silero VAD unavailable; energy fallback active",
                    json!({"session_id": session, "active_provider": "energy", "reason": reason}),
                );
                if !send(
                    socket,
                    json!({
                        "type": "voice.input.vad_changed",
                        "reason": reason,
                        "vad": {
                            "configured_provider": "silero",
                            "active_provider": "energy",
                            "ready": false,
                            "fallback": true,
                            "error": reason,
                        }
                    }),
                )
                .await
                {
                    return false;
                }
            }
            FeedEvent::TurnCandidate => {
                core.voice.update_diagnostics(|d| {
                    d.turn_candidates += 1;
                    d.last_stage = Some("turn_candidate".into());
                });
                if !send(
                    socket,
                    json!({"type": "conversation.turn_candidate", "generation": generation}),
                )
                .await
                {
                    return false;
                }
            }
            FeedEvent::TurnPending => {
                core.voice.update_diagnostics(|d| {
                    d.last_stage = Some("endpoint_pending".into());
                });
                if !send(
                    socket,
                    json!({"type": "conversation.phase", "phase": "endpoint_pending", "generation": generation}),
                )
                .await
                {
                    return false;
                }
            }
            FeedEvent::TurnCompleted { forced, provider } => {
                core.voice.update_diagnostics(|d| {
                    d.turn_completions += 1;
                    d.last_stage = Some("turn_completed".into());
                });
                if !send(
                    socket,
                    json!({
                        "type": "conversation.turn_completed",
                        "generation": generation,
                        "complete": true,
                        "provider": provider,
                        "fallback": forced,
                        "phase": "transcribing",
                    }),
                )
                .await
                {
                    return false;
                }
            }
            FeedEvent::Finalizing => {
                core.voice.update_diagnostics(|d| {
                    d.last_stage = Some("finalizing".into());
                });
                if !send(
                    socket,
                    json!({"type": "voice.input.finalizing", "generation": generation}),
                )
                .await
                {
                    return false;
                }
            }
            FeedEvent::EmptyTranscript => {
                if !send(
                    socket,
                    json!({"type":"conversation.phase", "phase":"listening", "generation":generation}),
                ).await {
                    return false;
                }
            }
            FeedEvent::Transcript {
                raw,
                stt_ms,
                audio_ms,
            } => {
                let terms = crate::dictionaries::for_voice(&core.config.profile, true);
                let text = crate::dictionaries::correct_stt(&raw, &terms);
                if text.trim().is_empty() {
                    continue;
                }
                core.voice.update_diagnostics(|d| {
                    d.transcripts += 1;
                    d.last_stt_ms = Some(stt_ms);
                    d.last_stage = Some("transcript".into());
                });
                core.voice
                    .set_phase(iris_ipc::IrisBloomPhase::Processing, false);
                core.events.publish(
                    "voice.transcript.final",
                    "info",
                    "Voice transcript finalized",
                    json!({"session_id": session, "text": text, "stt_ms": stt_ms, "audio_ms": audio_ms}),
                );
                if !send(
                    socket,
                    json!({
                        "type": "voice.input.transcript",
                        "transcript": text,
                        "raw_transcript": raw,
                        "generation": generation,
                        "stt_ms": stt_ms,
                    }),
                )
                .await
                {
                    return false;
                }
                match core
                    .chat(
                        Chat {
                            session_id: session.to_owned(),
                            message: text,
                            client_message_id: None,
                        },
                        true,
                    )
                    .await
                {
                    Ok(resp) => {
                        if resp["editor_intent"].is_object()
                            && resp["editor_revision"].is_number()
                            && !send(
                                socket,
                                json!({
                                    "type": "text_editor.intent",
                                    "editor_intent": resp["editor_intent"],
                                    "editor_revision": resp["editor_revision"],
                                }),
                            )
                            .await
                        {
                            return false;
                        }
                    }
                    Err(err) => {
                        core.voice.update_diagnostics(|d| {
                            d.errors += 1;
                            d.last_stage = Some("chat_error".into());
                            d.last_error = Some(err.detail.to_owned());
                        });
                        if !send(
                            socket,
                            json!({"type": "voice.input.error", "message": err.detail}),
                        )
                        .await
                        {
                            return false;
                        }
                    }
                }
            }
        }
    }
    true
}

async fn voice_input_socket(
    State(core): State<Arc<Core>>,
    Path(session): Path<String>,
    Query(options): Query<SocketOptions>,
    socket: WebSocketUpgrade,
) -> Result<Response> {
    authenticate_socket(&core, &options)?;
    if options.version.unwrap_or(3) != 3 || session.is_empty() || session.chars().count() > 128 {
        return Err(HttpError::new(
            StatusCode::FORBIDDEN,
            "Unsupported voice input WebSocket version or session",
        ));
    }
    core.check_session(&session)
        .await
        .map_err(|_| HttpError::new(StatusCode::FORBIDDEN, "Session is no longer active"))?;
    if core.voice.active.load(std::sync::atomic::Ordering::Acquire) {
        core.stop_native_voice();
    }
    let mut input = core
        .models
        .input_replaceable()
        .await
        .map_err(|_| HttpError::unavailable("Voice input unavailable or already active"))?;
    core.voice
        .ws_input_sessions
        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    let _ws_guard = WsInputGuard(core.voice.clone(), core.models.clone());
    Ok(socket
        .max_message_size(256 * 1024)
        .on_upgrade(move |mut socket| async move {
            let _guard = _ws_guard;
            let shutdown = core.shutdown_token();
            let mut started = false;
            let mut normalizer: Option<crate::audio::StreamingPcm16Normalizer> = None;
            let mut generation = 1u64;
            core.voice
                .set_phase(iris_ipc::IrisBloomPhase::Listening, false);
            loop {
                tokio::select! {
                    _ = shutdown.cancelled() => break,
                    frame = socket.recv() => match frame {
                        Some(Ok(Message::Binary(bytes))) if started => {
                            if core.voice.shared.is_muted() {
                                continue;
                            }
                            if bytes.len() % 2 != 0 {
                                core.voice.update_diagnostics(|d| {
                                    d.errors += 1;
                                    d.last_error = Some("PCM16 frame has an odd byte length".into());
                                });
                                if !send(&mut socket, json!({
                                    "type": "voice.input.error",
                                    "message": "PCM16 frame has an odd byte length",
                                })).await {
                                    break;
                                }
                                continue;
                            }
                            let canonical = match normalizer.as_mut() {
                                Some(norm) => match norm.feed(&bytes) {
                                    Ok(data) => data,
                                    Err(err) => {
                                        let msg = err.to_string();
                                        core.voice.update_diagnostics(|d| {
                                            d.errors += 1;
                                            d.last_error = Some(msg.clone());
                                        });
                                        if !send(&mut socket, json!({
                                            "type": "voice.input.error",
                                            "message": msg,
                                        })).await {
                                            break;
                                        }
                                        continue;
                                    }
                                },
                                None => {
                                    if !send(&mut socket, json!({
                                        "type": "voice.input.error",
                                        "message": "PCM input session has not started",
                                    })).await {
                                        break;
                                    }
                                    continue;
                                }
                            };
                            if canonical.is_empty() {
                                continue;
                            }
                            let rms = pcm16_rms(&canonical);
                            core.voice.update_diagnostics(|d| {
                                d.input_frames += 1;
                                d.input_bytes += bytes.len() as u64;
                                d.canonical_samples += (canonical.len() / 2) as u64;
                                d.last_rms = rms;
                                if rms > 0.005 {
                                    d.non_silent_frames += 1;
                                }
                            });
                            let was_speaking = input.speaking();
                            match input.feed_detailed(&canonical).await {
                                Ok(events) => {
                                    let ended = !input.speaking() && (was_speaking || !events.is_empty());
                                    if !events.is_empty() {
                                        generation += 1;
                                        if !dispatch_feed_events(&mut socket, &core, &session, generation, events).await {
                                            break;
                                        }
                                    }
                                    if ended {
                                        core.voice.user_speech_ended();
                                    }
                                }
                                Err(err) => {
                                    core.voice.user_speech_ended();
                                    let msg = err.to_string();
                                    core.voice.update_diagnostics(|d| {
                                        d.errors += 1;
                                        d.last_stage = Some("feed_error".into());
                                        d.last_error = Some(msg.clone());
                                    });
                                    let _ = send(&mut socket, json!({
                                        "type": "voice.input.error",
                                        "message": msg,
                                    })).await;
                                    if msg.contains("expired") || msg.contains("suspended") {
                                        break;
                                    }
                                }
                            }
                        }
                        Some(Ok(Message::Text(text))) => {
                            if let Ok(v) = serde_json::from_str::<Value>(&text) {
                                if v["type"] == "voice.input.start" {
                                    let sample_rate = v["sample_rate"].as_u64().unwrap_or(16_000) as u32;
                                    let channels = v["channels"].as_u64().unwrap_or(1) as u16;
                                    let format = v["format"].as_str().unwrap_or("pcm_s16le");
                                    let capture_profile = v["capture_profile"].as_str().unwrap_or("live");
                                    if format != "pcm_s16le" {
                                        let msg = format!("Unsupported PCM format: {format}");
                                        core.voice.update_diagnostics(|d| {
                                            d.errors += 1;
                                            d.last_error = Some(msg.clone());
                                        });
                                        let _ = send(&mut socket, json!({"type": "voice.input.error", "message": msg})).await;
                                        continue;
                                    }
                                    match crate::audio::StreamingPcm16Normalizer::new(sample_rate, channels) {
                                        Ok(norm) => {
                                            let resampled = norm.resampled();
                                            normalizer = Some(norm);
                                            if let Ok(settings) = core.settings().await {
                                                let tol = settings["live_conversation_pause_tolerance"]
                                                    .as_str()
                                                    .unwrap_or("natural");
                                                input.feed_with_pause_tolerance(tol);
                                            }
                                            let vad_provider = input.active_vad_provider();
                                            let turn_ready = core.models.status(crate::models::Kind::Turn)["status"] == "ready";
                                            core.voice.update_diagnostics(|d| {
                                                d.mode = Some("websocket".into());
                                                d.source_sample_rate = sample_rate;
                                                d.canonical_sample_rate = 16_000;
                                                d.channels = channels;
                                                d.resampled = resampled;
                                                d.vad_provider = Some(vad_provider.into());
                                                d.last_stage = Some("ready".into());
                                            });
                                            started = true;
                                            if !send(&mut socket, json!({
                                                "type": "voice.input.ready",
                                                "protocol_version": 3,
                                                "source_sample_rate": sample_rate,
                                                "canonical_sample_rate": 16_000,
                                                "sample_rate": 16_000,
                                                "channels": 1,
                                                "format": "pcm_s16le",
                                                "resampled": resampled,
                                                "capture_profile": capture_profile,
                                                "vad": {
                                                    "configured_provider": "silero",
                                                    "active_provider": vad_provider,
                                                    "provider": vad_provider,
                                                    "ready": vad_provider == "silero",
                                                    "fallback": vad_provider != "silero",
                                                },
                                                "turn_detector": {
                                                    "provider": "smart-turn",
                                                    "ready": turn_ready,
                                                    "fallback": !turn_ready,
                                                },
                                            })).await {
                                                break;
                                            }
                                        }
                                        Err(err) => {
                                            let msg = err.to_string();
                                            core.voice.update_diagnostics(|d| {
                                                d.errors += 1;
                                                d.last_error = Some(msg.clone());
                                            });
                                            let _ = send(&mut socket, json!({"type": "voice.input.error", "message": msg})).await;
                                        }
                                    }
                                } else if v["type"] == "voice.input.stop" {
                                    if started {
                                        if let Ok(events) = input.flush().await {
                                            if !events.is_empty() {
                                                generation += 1;
                                                let _ = dispatch_feed_events(&mut socket, &core, &session, generation, events).await;
                                            }
                                        }
                                    }
                                    break;
                                }
                            }
                        }
                        Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                        _ => {}
                    }
                }
            }
        }))
}

#[derive(Deserialize)]
struct EventQuery {
    limit: Option<u32>,
}

async fn events(State(core): State<Arc<Core>>, Query(query): Query<EventQuery>) -> HttpResult {
    Ok(Json(core.recent_events(
        checked_limit(query.limit, 100, 500)? as usize,
    )))
}

async fn memory_diagnostics(State(core): State<Arc<Core>>) -> HttpResult {
    Ok(Json(core.store.call(|p| {
        let mut queue = Map::new();
        let mut counts = p.db.prepare("SELECT status,count(*) FROM background_jobs GROUP BY status")?;
        let mut rows = counts.query([])?;
        while let Some(row) = rows.next()? {
            queue.insert(row.get(0)?, json!(row.get::<_, i64>(1)?));
        }
        let mut query = p.db.prepare(
            "SELECT id,type,status,attempts,created_at,updated_at,completed_at,result_json,diagnostics_json
             FROM background_jobs WHERE type='memory_consolidation' ORDER BY updated_at DESC LIMIT 50"
        )?;
        let runs = query.query_map([], |row| {
            let raw = row.get::<_, Option<String>>(7)?.unwrap_or_default();
            let result: Value = serde_json::from_str(&raw).unwrap_or_else(|_| json!({}));
            let d_raw = row.get::<_, Option<String>>(8)?.unwrap_or_default();
            let diag: Value = serde_json::from_str(&d_raw).unwrap_or_else(|_| json!({}));
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "type": row.get::<_, String>(1)?,
                "status": row.get::<_, String>(2)?,
                "attempts": row.get::<_, i64>(3)?,
                "created_at": row.get::<_, String>(4)?,
                "updated_at": row.get::<_, String>(5)?,
                "completed_at": row.get::<_, Option<String>>(6)?,
                "result": result,
                "diagnostics": diag,
            }))
        })?.collect::<rusqlite::Result<Vec<_>>>()?;
        let active_facts: i64 = p.db.query_row("SELECT count(*) FROM memory_items WHERE relationship_id='primary' AND status='active'", [], |r| r.get(0))?;
        let active_topics: i64 = p.db.query_row("SELECT count(*) FROM memory_topics WHERE relationship_id='primary' AND status='active'", [], |r| r.get(0))?;
        let active_commitments: i64 = p.db.query_row("SELECT count(*) FROM memory_commitments WHERE relationship_id='primary' AND status='open'", [], |r| r.get(0))?;
        let open_conflicts: i64 = p.db.query_row("SELECT count(*) FROM memory_conflicts WHERE relationship_id='primary' AND status='open'", [], |r| r.get(0))?;
        let open_clarifications: i64 = p.db.query_row("SELECT count(*) FROM memory_clarifications WHERE relationship_id='primary' AND status IN ('pending','asked')", [], |r| r.get(0))?;
        let semantic = p.enabled() && p.settings.semantic();
        let provider = crate::recall::provider(&p.e5).model().to_owned();
        Ok(json!({
            "queue": queue,
            "runs": runs,
            "capabilities": {
                "writer": "rust_core",
                "retrieval": if semantic { "hybrid" } else { "fts_only" },
                "semantic_requested": p.settings.semantic(),
                "semantic_enabled": semantic,
                "backend": "sqlite",
                "embedding_provider": provider,
                "slot_registry_version": 22,
            },
            "active_by_namespace": {
                "memory": active_facts,
                "topic_memory": active_topics,
                "commitment_memory": active_commitments,
            },
            "integrity": {
                "state": if open_conflicts == 0 { "healthy" } else { "degraded" },
                "active_conflicts": open_conflicts,
                "noncanonical_active": 0,
                "provenance_missing": 0,
                "source_count_mismatches": 0,
                "guards_installed": true,
            },
            "autonomy": {
                "candidate_count": 0,
                "open_clarifications": open_clarifications,
                "clarifications": {},
                "decisions": {},
            },
            "index_health": {
                "state": "healthy",
                "semantic_enabled": semantic,
                "missing_ids": [],
                "stale_ids": [],
                "namespaces": {},
            }
        }))
    }).await?))
}

async fn read_dictionary(State(c): State<Arc<Core>>, uri: axum::http::Uri) -> HttpResult {
    let stt = uri.path().ends_with("/stt-terms");
    Ok(Json(c.store.call(move |p| crate::dictionaries::read(&p.root, stt)
        .map_err(|_| Error::unavailable("Cannot read dictionary"))).await?))
}
async fn write_dictionary(State(c): State<Arc<Core>>, uri: axum::http::Uri, Json(body): Json<Value>) -> HttpResult {
    let stt = uri.path().ends_with("/stt-terms");
    Ok(Json(c.store.call(move |p| crate::dictionaries::write(&p.root, stt, body)
        .map_err(|_| Error::invalid("Cannot save dictionary"))).await?))
}
async fn delete_backup(State(c): State<Arc<Core>>, Path(name): Path<String>) -> HttpResult {
    Ok(Json(c.store.call(move |p| crate::backup::delete(&p.root, &name)).await?))
}
async fn delete_episode(State(c): State<Arc<Core>>, Path(id): Path<String>) -> HttpResult {
    Ok(Json(c.maintain(crate::maintenance::Action::Episode(id)).await?))
}
async fn clear_history(State(c): State<Arc<Core>>) -> HttpResult {
    Ok(Json(c.maintain(crate::maintenance::Action::History).await?))
}
async fn reset_all(State(c): State<Arc<Core>>) -> HttpResult {
    Ok(Json(c.maintain(crate::maintenance::Action::Reset).await?))
}
async fn clear_memory(State(c): State<Arc<Core>>, _body: Option<Json<Value>>) -> HttpResult {
    Ok(Json(c.maintain(crate::maintenance::Action::Memory).await?))
}

async fn list_backups(State(core): State<Arc<Core>>) -> HttpResult {
    Ok(Json(core.list_backups().await?))
}

async fn create_backup(State(core): State<Arc<Core>>) -> Result<(StatusCode, Json<Value>)> {
    Ok((StatusCode::CREATED, Json(core.create_backup().await?)))
}

async fn shutdown(State(core): State<Arc<Core>>) -> Json<Value> {
    core.shutdown_token().cancel();
    Json(json!({"status":"stopping"}))
}

fn checked_limit(input: Option<u32>, default: u32, max: u32) -> Result<u32> {
    let limit = input.unwrap_or(default);
    (1..=max)
        .contains(&limit)
        .then_some(limit)
        .ok_or_else(|| HttpError::invalid("Invalid limit"))
}

fn read_json<T>(body: std::result::Result<Json<T>, JsonRejection>) -> Result<T> {
    body.map(|json| json.0).map_err(json_error)
}

fn json_error(rejection: JsonRejection) -> HttpError {
    if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE {
        HttpError::new(StatusCode::PAYLOAD_TOO_LARGE, "Request body is too large")
    } else {
        HttpError::invalid("Invalid JSON request")
    }
}

#[derive(Deserialize)]
struct SocketOptions {
    token: Option<String>,
    version: Option<u16>,
}

async fn events_socket(
    State(core): State<Arc<Core>>,
    Query(options): Query<SocketOptions>,
    socket: WebSocketUpgrade,
) -> Result<Response> {
    authenticate_socket(&core, &options)?;
    Ok(socket.max_message_size(4096).on_upgrade(move |mut socket| async move {
        let mut messages = core.subscribe_events();
        let shutdown = core.shutdown_token();
        loop {
            tokio::select! {
                _ = shutdown.cancelled() => break,
                input = socket.recv() => {
                    if !matches!(input, Some(Ok(frame)) if !matches!(frame, Message::Close(_))) {
                        break;
                    }
                }
                event = messages.recv() => match event {
                    Ok(message) => if !send(&mut socket, message).await { break; },
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }))
}

async fn voice_socket(
    State(core): State<Arc<Core>>,
    Path(session): Path<String>,
    Query(options): Query<SocketOptions>,
    socket: WebSocketUpgrade,
) -> Result<Response> {
    authenticate_socket(&core, &options)?;
    if options.version.unwrap_or(1) != 1 || session.is_empty() || session.chars().count() > 128 {
        return Err(HttpError::new(
            StatusCode::FORBIDDEN,
            "Unsupported WebSocket version or session",
        ));
    }
    core.check_session(&session)
        .await
        .map_err(|_| HttpError::new(StatusCode::FORBIDDEN, "Session is no longer active"))?;
    let mut subscription = core.subscribe_live(session.clone())?;
    Ok(socket.max_message_size(16 * 1024).on_upgrade(move |mut socket| async move {
        let shutdown = core.shutdown_token();
        loop {
            tokio::select! {
                _ = shutdown.cancelled() => break,
                frame = socket.recv() => match frame {
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(value) = serde_json::from_str::<Value>(&text) {
                            match value["type"].as_str() {
                                Some("voice.cancel")
                                    if value["utterance_id"].is_null() || value["utterance_id"].is_string() =>
                                {
                                    core.voice.update_diagnostics(|d| {
                                        d.cancels += 1;
                                        d.last_stage = Some("voice_cancel".into());
                                    });
                                    let _ = core.cancel(&session, value["utterance_id"].as_str()).await;
                                }
                                Some("playback.started") => {
                                    core.voice.set_browser_speaking(true);
                                    core.voice.set_phase(iris_ipc::IrisBloomPhase::Speaking, true);
                                    core.voice.update_diagnostics(|d| {
                                        d.playback_started += 1;
                                        d.last_stage = Some("playback_started".into());
                                    });
                                    core.events.publish(
                                        "voice.playback_started",
                                        "info",
                                        "Live playback started",
                                        json!({"session_id": session, "utterance_id": value["utterance_id"]}),
                                    );
                                }
                                Some("playback.finished") => {
                                    core.voice.set_browser_speaking(false);
                                    core.voice.finish_playback(false);
                                    core.voice.update_diagnostics(|d| {
                                        d.playback_finished += 1;
                                        d.last_stage = Some("playback_finished".into());
                                    });
                                    core.events.publish(
                                        "voice.playback_finished",
                                        "info",
                                        "Live playback finished",
                                        json!({"session_id": session, "utterance_id": value["utterance_id"]}),
                                    );
                                }
                                Some("playback.underrun") => {
                                    core.voice.update_diagnostics(|d| {
                                        d.playback_underruns += 1;
                                    });
                                    core.events.publish(
                                        "voice.playback_underrun",
                                        "warning",
                                        "Live playback underrun",
                                        json!({
                                            "session_id": session,
                                            "utterance_id": value["utterance_id"],
                                            "underrun_ms": value["underrun_ms"],
                                        }),
                                    );
                                }
                                Some("playback.segment.started") => {
                                    if let Some(text) = value["text"].as_str() {
                                        let trimmed = text.trim();
                                        if !trimmed.is_empty() {
                                            let dur = value["duration_seconds"].as_f64().unwrap_or(0.0);
                                            core.voice.set_speech_segment(trimmed.to_owned(), dur);
                                        }
                                    }
                                }
                                Some("playback.owner" | "playback.timing" | "playback.segment.finished" | "playback.segment.decoded") => {}
                                _ => {}
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    _ => {}
                },
                event = subscription.rx.recv() => match event {
                    Ok(crate::core::LiveFrame::Json(message)) if message["session_id"] == session => {
                        if !send(&mut socket, message).await { break; }
                    }
                    Ok(crate::core::LiveFrame::AudioSegment {
                        session_id,
                        utterance_id,
                        generation,
                        segment_id,
                        text,
                        wav,
                        duration_seconds,
                        sample_rate,
                    }) if session_id == session => {
                        let started = json!({
                            "version": 1,
                            "type": "tts.segment.started",
                            "session_id": session_id,
                            "utterance_id": utterance_id,
                            "generation": generation,
                            "segment_id": segment_id,
                            "format": "wav",
                            "sample_rate": sample_rate,
                            "channels": 1,
                            "text": text,
                            "text_length": text.chars().count(),
                            "provider": "teratts",
                        });
                        if !send(&mut socket, started).await { break; }
                        let wav_len = wav.len();
                        if !send_binary(&mut socket, wav.to_vec()).await { break; }
                        let finished = json!({
                            "version": 1,
                            "type": "tts.segment.finished",
                            "session_id": session_id,
                            "utterance_id": utterance_id,
                            "generation": generation,
                            "segment_id": segment_id,
                            "format": "wav",
                            "sample_rate": sample_rate,
                            "audio_bytes": wav_len,
                            "duration_seconds": duration_seconds,
                        });
                        if !send(&mut socket, finished).await { break; }
                        core.voice.update_diagnostics(|d| {
                            d.tts_segments_sent += 1;
                            d.last_stage = Some("tts_segment_sent".into());
                        });
                    }
                    Ok(_) => {}
                    // The client must reload the canonical timeline after losing stream data.
                    Err(_) => break,
                }
            }
        }
        if core.voice.is_browser_speaking() {
            core.voice.set_browser_speaking(false);
            if !core.voice.shared.is_speaking() {
                core.voice.finish_playback(true);
            }
        }
        drop(subscription);
        core.live_disconnected(&session).await;
    }))
}

fn authenticate_socket(core: &Core, options: &SocketOptions) -> Result<()> {
    if !core.config.authorized(options.token.as_deref()) {
        return Err(HttpError::new(
            StatusCode::FORBIDDEN,
            "Desktop core authentication required",
        ));
    }
    if core.shutdown_token().is_cancelled() {
        return Err(HttpError::unavailable("Core is stopping"));
    }
    Ok(())
}

async fn send(socket: &mut WebSocket, message: Value) -> bool {
    matches!(
        tokio::time::timeout(
            Duration::from_secs(2),
            socket.send(Message::Text(message.to_string().into()))
        )
        .await,
        Ok(Ok(()))
    )
}

async fn send_binary(socket: &mut WebSocket, data: Vec<u8>) -> bool {
    matches!(
        tokio::time::timeout(
            Duration::from_secs(5),
            socket.send(Message::Binary(data.into()))
        )
        .await,
        Ok(Ok(()))
    )
}
async fn journal(State(c): State<Arc<Core>>) -> HttpResult {
    Ok(Json(
        c.store
            .call(|p| crate::memory::journal(&p.db, false))
            .await?,
    ))
}
async fn overview(State(c): State<Arc<Core>>) -> HttpResult {
    Ok(Json(
        c.store
            .call(|p| crate::memory::journal(&p.db, true))
            .await?,
    ))
}
#[derive(Deserialize)]
struct MemoryQuery {
    q: Option<String>,
    status: Option<String>,
    limit: Option<u32>,
    offset: Option<u32>,
}
async fn memories(State(c): State<Arc<Core>>, Query(q): Query<MemoryQuery>) -> HttpResult {
    let limit = q.limit.unwrap_or(100);
    let query = q.q.unwrap_or_default();
    if !(1..=500).contains(&limit) || query.chars().count() > 200 {
        return Err(HttpError::invalid("Invalid memory filter"));
    }
    Ok(Json(
        c.store
            .call(move |p| {
                crate::memory::list(&p.db, q.status, query, limit, q.offset.unwrap_or_default())
            })
            .await?,
    ))
}
async fn reindex(State(c): State<Arc<Core>>) -> HttpResult {
    Ok(Json(
        c.store
            .call(|p| {
                crate::recall::rebuild(
                    &mut p.db,
                    if p.settings.semantic() {
                        crate::recall::provider(&p.e5)
                    } else {
                        &crate::recall::Hash
                    },
                )
            })
            .await?,
    ))
}
async fn explain(State(c): State<Arc<Core>>, Query(q): Query<MemoryQuery>) -> HttpResult {
    let query = q.q.unwrap_or_default();
    let limit = q.limit.unwrap_or(8);
    if !(1..=50).contains(&limit) || !(1..=200).contains(&query.chars().count()) {
        return Err(HttpError::invalid("Invalid retrieval query"));
    }
    let start = std::time::Instant::now();
    Ok(Json(c.store.call(move|p|{
 let (mut items,provider,degraded)=p.recall_details(&query,&Default::default())?;
 items.truncate(limit as usize);
 let ids:Vec<_>=items.iter().map(|v|&v["id"]).collect();
 let semantic=p.enabled()&&p.settings.semantic();
 Ok(json!({"items":items,"query":query,"considered_ids":ids,"latency_ms":start.elapsed().as_secs_f64()*1000.,"backend":"sqlite","semantic_enabled":semantic,"provider":provider,"semantic_degraded_reason":degraded,"fallback_state":if semantic{"hybrid"}else{"fts_only"}}))
 }).await?))
}
async fn edit_memory(
    State(c): State<Arc<Core>>,
    Path(key): Path<String>,
    Json(data): Json<Value>,
) -> HttpResult {
    if data["user_locked"].as_bool().is_none() && data.get("value_text").is_none() {
        return Err(HttpError::invalid("No memory changes"));
    }
    modify(c, key, "edited", data).await
}
async fn delete_memory(State(c): State<Arc<Core>>, Path(key): Path<String>) -> HttpResult {
    modify(c, key, "deleted", Value::Null).await
}
async fn restore_memory(State(c): State<Arc<Core>>, Path(key): Path<String>) -> HttpResult {
    modify(c, key, "restored", Value::Null).await
}
async fn modify(c: Arc<Core>, key: String, action: &'static str, data: Value) -> HttpResult {
    let result=c.store.call(move|p|{
 if !p.db.query_row("SELECT EXISTS(SELECT 1 FROM memory_items WHERE id=? AND relationship_id='primary')",[&key],|r|r.get::<_,bool>(0))?{return Ok(None)}
 crate::memory::change(&mut p.db,&key,action,data).map(Some)
 }).await?;
    result
        .map(Json)
        .ok_or_else(|| HttpError::new(StatusCode::NOT_FOUND, "Memory not found"))
}
async fn audit_memory(State(c): State<Arc<Core>>, Path(key): Path<String>) -> HttpResult {
    let result = c
        .store
        .call(move |p| {
            let exists: bool = p.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM memory_items WHERE id=?1 AND relationship_id='primary')",
                [&key],
                |r| r.get(0),
            )?;
            if !exists {
                return Ok(None);
            }
            let mut st = p.db.prepare(
                "SELECT * FROM memory_audit WHERE memory_id=? ORDER BY created_at,id",
            )?;
            let items = st
                .query_map([key], |r| {
                    let mut v = crate::memory::object(r)?;
                    for name in ["before_json", "after_json", "source_message_ids_json"] {
                        v[name] = json!(r.get::<_, Option<String>>(name)?);
                    }
                    Ok(v)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(Some(json!({"items":items})))
        })
        .await?;
    result
        .map(Json)
        .ok_or_else(|| HttpError::new(StatusCode::NOT_FOUND, "Memory not found"))
}

async fn coding(c: Arc<Core>, key: Option<String>, limit: u32, cancel: bool) -> HttpResult {
    c.store
        .call(move |p| crate::coding_history::tasks(p, key, limit, cancel))
        .await?
        .map(Json)
        .ok_or_else(|| HttpError::new(StatusCode::NOT_FOUND, "Coding task not found"))
}
async fn coding_list(State(c): State<Arc<Core>>, Query(q): Query<MemoryQuery>) -> HttpResult {
    coding(c, None, q.limit.unwrap_or(100), false).await
}
async fn coding_detail(State(c): State<Arc<Core>>, Path(key): Path<String>) -> HttpResult {
    coding(c, Some(key), 1, false).await
}
async fn coding_cancel(State(c): State<Arc<Core>>, Path(key): Path<String>) -> HttpResult {
    let response = coding(c.clone(), Some(key.clone()), 1, true).await;
    c.coding.cancel(&key);
    response
}

async fn autonomous_only() -> impl IntoResponse {
    (
        StatusCode::GONE,
        Json(
            json!({"detail":{"code":"memory_autonomous","message":"Memory is managed by Iris through conversation"}}),
        ),
    )
}
async fn purge_memory(State(c): State<Arc<Core>>, Path(key): Path<String>) -> HttpResult {
    modify(c, key, "purged", Value::Null).await
}
async fn topics(State(c): State<Arc<Core>>, Query(q): Query<MemoryQuery>) -> HttpResult {
    related(c, q, true).await
}
async fn commitments(State(c): State<Arc<Core>>, Query(q): Query<MemoryQuery>) -> HttpResult {
    related(c, q, false).await
}
async fn related(c: Arc<Core>, q: MemoryQuery, topic: bool) -> HttpResult {
    let query = q.q.unwrap_or_default();
    if query.chars().count() > 200 {
        return Err(HttpError::invalid("Invalid query"));
    }
    Ok(Json(c.store.call(move|p|Ok(json!({"items":crate::memory::related(&p.db,topic,q.status.as_deref(),&query,100)?}))).await?))
}
async fn memory_profile(State(c): State<Arc<Core>>) -> HttpResult {
    Ok(Json(c.store.call(|p|{
 let mut st=p.db.prepare("SELECT * FROM (SELECT * FROM memory_items WHERE relationship_id='primary' AND status='active' ORDER BY importance DESC, updated_at DESC,id DESC LIMIT 250) WHERE kind IN ('identity','goal','relationship','shared_milestone','decision','preference') ORDER BY importance DESC,confidence DESC,updated_at LIMIT 20")?;
 let facts=st.query_map([],crate::memory::object)?.collect::<rusqlite::Result<Vec<_>>>()?;
 Ok(json!({"facts":facts,"topics":crate::memory::related(&p.db,true,Some("active"),"",8)?,"commitments":crate::memory::related(&p.db,false,Some("open"),"",10)?}))
 }).await?))
}

async fn conflicts(State(c): State<Arc<Core>>, Query(q): Query<MemoryQuery>) -> HttpResult {
    Ok(Json(c.store.call(move|p|{
 let mut st=p.db.prepare("SELECT * FROM memory_conflicts WHERE relationship_id='primary' AND (?1 IS NULL OR status=?1) ORDER BY created_at DESC")?;
 let items=st.query_map([q.status],crate::memory::object)?.collect::<rusqlite::Result<Vec<_>>>()?;
 Ok(json!({"items":items}))
 }).await?))
}
async fn close_commitment(State(c): State<Arc<Core>>, Path(key): Path<String>) -> HttpResult {
    let result=c.store.call(move|p|{
 let tx=p.db.transaction()?;
 if tx.execute("UPDATE memory_commitments SET status='completed',completed_at=?1,updated_at=?1,user_locked=1 WHERE id=?2 AND relationship_id='primary' AND status='open'",rusqlite::params![crate::now(),key])?>0{
 tx.execute("UPDATE scheduled_reminders SET revision=? WHERE commitment_id=?",rusqlite::params![crate::id(),key])?;
 }
 use rusqlite::OptionalExtension;
 let item=tx.query_row("SELECT * FROM memory_commitments WHERE id=? AND relationship_id='primary'",[key],crate::memory::object).optional()?;
 tx.commit()?;Ok(item)
 }).await?;
    c.reminder_wake.notify_one();
    result
        .map(|item| Json(json!({"commitment":item})))
        .ok_or_else(|| HttpError::new(StatusCode::NOT_FOUND, "Memory commitment not found"))
}

// --- Conversation state, reflections, usage, debug ---

async fn require_dev_mode(core: &Core) -> Result<()> {
    let s = core.settings().await?;
    if s["developer_mode_enabled"] != true {
        return Err(HttpError::new(
            StatusCode::FORBIDDEN,
            "Developer mode required",
        ));
    }
    Ok(())
}

async fn conversation_usage(State(c): State<Arc<Core>>) -> Json<Value> {
    let snap = c.usage.lock().map(|mut u| u.snapshot()).unwrap_or_else(|_| json!({"active_seconds": 0, "tracking_started_at": crate::now()}));
    Json(snap)
}

async fn conversation_state(State(c): State<Arc<Core>>) -> HttpResult {
    let settings = c.settings().await?;
    Ok(Json(c.store.call(move |p| crate::character_state::public_state(&p.db, &settings)).await?))
}

#[derive(Deserialize)]
struct StateEventsQuery {
    limit: Option<u32>,
    cursor: Option<String>,
}

async fn conversation_state_events(
    State(c): State<Arc<Core>>,
    Query(q): Query<StateEventsQuery>,
) -> HttpResult {
    let limit = checked_limit(q.limit, 50, 200)?;
    Ok(Json(
        c.store
            .call(move |p| crate::character_state::list_events(&p.db, limit, q.cursor.as_deref()))
            .await?,
    ))
}

async fn conversation_state_debug(State(c): State<Arc<Core>>) -> HttpResult {
    require_dev_mode(&c).await?;
    let settings = c.settings().await?;
    Ok(Json(c.store.call(move |p| crate::character_state::debug_state(&p.db, &settings)).await?))
}

async fn do_state_reset(c: Arc<Core>, scope: &'static str) -> HttpResult {
    let settings = c.settings().await?;
    let state = c
        .store
        .call(move |p| crate::character_state::reset_state(&p.db, &settings, scope))
        .await?;
    let pub_settings = c.settings().await?;
    let public = c
        .store
        .call(move |p| crate::character_state::public_state(&p.db, &pub_settings))
        .await?;
    c.events.publish("character.state_updated", "info", "Character state reset", public);
    Ok(Json(state))
}

async fn conversation_state_reset(
    State(c): State<Arc<Core>>,
    body: Option<Json<Value>>,
) -> HttpResult {
    let scope = body
        .as_ref()
        .and_then(|Json(v)| v["scope"].as_str())
        .unwrap_or("mood");
    match scope {
        "mood" => do_state_reset(c, "mood").await,
        "relationship" => do_state_reset(c, "relationship").await,
        _ => Err(HttpError::invalid("Invalid reset scope")),
    }
}

async fn conversation_mood_reset(State(c): State<Arc<Core>>) -> HttpResult {
    do_state_reset(c, "mood").await
}

async fn conversation_rel_reset(State(c): State<Arc<Core>>) -> HttpResult {
    do_state_reset(c, "relationship").await
}

async fn conversation_reflections(State(c): State<Arc<Core>>) -> HttpResult {
    Ok(Json(c.store.call(|p| crate::character_state::list_reflections(&p.db)).await?))
}

async fn delete_reflection(State(c): State<Arc<Core>>, Path(id): Path<String>) -> HttpResult {
    let deleted = c
        .store
        .call(move |p| crate::character_state::delete_reflection(&p.db, &id))
        .await?;
    if !deleted {
        return Err(HttpError::new(StatusCode::NOT_FOUND, "Reflection not found"));
    }
    Ok(Json(json!({"deleted": true})))
}

async fn get_reflection_settings(State(c): State<Arc<Core>>) -> HttpResult {
    let s = c.settings().await?;
    Ok(Json(reflection_settings_response(&s)))
}

async fn patch_reflection_settings(
    State(c): State<Arc<Core>>,
    Json(body): Json<Map<String, Value>>,
) -> HttpResult {
    let allowed = reflection_settings_patch(&body);
    if allowed.is_empty() {
        return Err(HttpError::invalid("No reflection settings supplied"));
    }
    let s = c.patch_settings(allowed).await?;
    Ok(Json(reflection_settings_response(&s)))
}

fn reflection_settings_response(settings: &Value) -> Value {
    json!({
        "enabled": settings["reflections_enabled"].as_bool().unwrap_or(true),
        "min_significance": settings["reflection_min_significance"].as_f64().unwrap_or(0.55),
    })
}

fn reflection_settings_patch(body: &Map<String, Value>) -> Map<String, Value> {
    let mut patch = Map::new();
    for (wire_key, setting_key) in [
        ("enabled", "reflections_enabled"),
        ("min_significance", "reflection_min_significance"),
        // Keep accepting the internal names for clients that used the early Rust endpoint.
        ("reflections_enabled", "reflections_enabled"),
        ("reflection_min_significance", "reflection_min_significance"),
    ] {
        if let Some(value) = body.get(wire_key) {
            patch.insert(setting_key.to_owned(), value.clone());
        }
    }
    patch
}

#[cfg(test)]
mod reflection_settings_http_tests {
    use super::{reflection_settings_patch, reflection_settings_response};
    use serde_json::{Map, Value, json};

    #[test]
    fn reflection_settings_use_the_web_api_contract() {
        let body: Map<String, Value> = json!({"enabled": false, "min_significance": 0.7})
            .as_object()
            .unwrap()
            .clone();

        assert_eq!(
            reflection_settings_patch(&body),
            json!({"reflections_enabled": false, "reflection_min_significance": 0.7})
                .as_object()
                .unwrap()
                .clone()
        );
        assert_eq!(
            reflection_settings_response(&json!({
                "reflections_enabled": false,
                "reflection_min_significance": 0.7
            })),
            json!({"enabled": false, "min_significance": 0.7})
        );
    }
}

async fn conversation_debug(
    State(c): State<Arc<Core>>,
    Path(session_id): Path<String>,
) -> HttpResult {
    require_dev_mode(&c).await?;
    let settings = c.settings().await?;
    let data = c
        .store
        .call(move |p| {
            let state = crate::character_state::debug_state(&p.db, &settings)?;
            let mut stmt = p.db.prepare(
                "SELECT id,role,content,status,input_mode,created_at,episode_id,sequence_no
                 FROM conversation_messages WHERE timeline_id='primary-timeline' AND session_id=?1
                 ORDER BY sequence_no DESC LIMIT 40",
            )?;
            let messages = stmt
                .query_map([&session_id], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "role": r.get::<_, String>(1)?,
                        "content": r.get::<_, String>(2)?,
                        "status": r.get::<_, String>(3)?,
                        "input_mode": r.get::<_, String>(4)?,
                        "created_at": r.get::<_, String>(5)?,
                        "episode_id": r.get::<_, String>(6)?,
                        "sequence_no": r.get::<_, i64>(7)?,
                    }))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(json!({
                "session_id": session_id,
                "state": state,
                "recent_messages": messages,
            }))
        })
        .await?;
    Ok(Json(data))
}

// --- LLM telemetry ---

async fn llm_usage(State(c): State<Arc<Core>>) -> Json<Value> {
    Json(c.telemetry.usage_windows())
}

#[derive(Deserialize)]
struct StatsQuery {
    timeframe: Option<String>,
}

async fn llm_stats(State(c): State<Arc<Core>>, Query(q): Query<StatsQuery>) -> Json<Value> {
    let tf = q.timeframe.as_deref().unwrap_or("24h");
    Json(c.telemetry.stats(tf))
}

async fn llm_total_tokens(State(c): State<Arc<Core>>) -> Json<Value> {
    Json(json!({"total_tokens": c.telemetry.total_tokens()}))
}

#[derive(Deserialize)]
struct RecordsQuery {
    limit: Option<u32>,
    offset: Option<u32>,
    purpose: Option<String>,
}

async fn llm_records(State(c): State<Arc<Core>>, Query(q): Query<RecordsQuery>) -> HttpResult {
    let limit = checked_limit(q.limit, 50, 500)? as usize;
    let offset = q.offset.unwrap_or(0) as usize;
    Ok(Json(c.telemetry.records_page(limit, offset, q.purpose.as_deref())))
}

async fn llm_reset(State(c): State<Arc<Core>>) -> Json<Value> {
    let cleared = c.telemetry.reset();
    Json(json!({"cleared": cleared, "total_tokens": 0}))
}

// --- Meme library ---

async fn list_memes(State(c): State<Arc<Core>>) -> HttpResult {
    require_dev_mode(&c).await?;
    Ok(Json(c.memes.list()))
}

async fn add_meme(State(c): State<Arc<Core>>, Json(body): Json<Value>) -> Result<(StatusCode, Json<Value>)> {
    require_dev_mode(&c).await?;
    let name = body["name"].as_str().unwrap_or("");
    let summary = body["summary"].as_str().unwrap_or("");
    let tags = body["tags"].as_str().unwrap_or("");
    let source = body["source"].as_str().unwrap_or("");
    let item = c.memes.add(name, summary, tags, source)?;
    Ok((StatusCode::CREATED, Json(item)))
}

async fn edit_meme(
    State(c): State<Arc<Core>>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> HttpResult {
    require_dev_mode(&c).await?;
    match c.memes.edit(&id, &body) {
        Ok(v) => Ok(Json(v)),
        Err(e) if matches!(e.kind, ErrorKind::UnsupportedValue) => {
            Err(HttpError::new(StatusCode::NOT_FOUND, e.detail))
        }
        Err(e) => Err(e.into()),
    }
}

async fn delete_meme(State(c): State<Arc<Core>>, Path(id): Path<String>) -> HttpResult {
    require_dev_mode(&c).await?;
    if !c.memes.delete(&id)? {
        return Err(HttpError::new(StatusCode::NOT_FOUND, "Meme card not found"));
    }
    Ok(Json(json!({"deleted": true})))
}

// --- Opinions ---

async fn list_opinions(State(c): State<Arc<Core>>) -> HttpResult {
    require_dev_mode(&c).await?;
    Ok(Json(c.opinions.list()?))
}

async fn save_opinion(State(c): State<Arc<Core>>, Json(body): Json<Value>) -> HttpResult {
    require_dev_mode(&c).await?;
    let proposal: crate::opinions::OpinionProposal =
        serde_json::from_value(body).map_err(|_| HttpError::invalid("Invalid opinion payload"))?;
    let res = c.opinions.apply(&proposal, None, "developer")?;
    Ok(Json(res))
}

async fn toggle_opinion(
    State(c): State<Arc<Core>>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> HttpResult {
    require_dev_mode(&c).await?;
    let enabled = body["enabled"]
        .as_bool()
        .ok_or_else(|| HttpError::invalid("enabled boolean required"))?;
    let revision = body["revision"]
        .as_i64()
        .ok_or_else(|| HttpError::invalid("revision integer required"))?;
    if !c.opinions.set_enabled(&id, enabled, revision)? {
        return Err(HttpError::new(StatusCode::NOT_FOUND, "Opinion not found"));
    }
    Ok(Json(json!({"id": id, "enabled": enabled, "revision": revision})))
}

async fn opinion_history(State(c): State<Arc<Core>>, Path(id): Path<String>) -> HttpResult {
    require_dev_mode(&c).await?;
    c.opinions
        .history(&id)?
        .map(Json)
        .ok_or_else(|| HttpError::new(StatusCode::NOT_FOUND, "Opinion not found"))
}

// --- Maintenance preview & timeline range / message context ---

async fn maintenance_preview(State(c): State<Arc<Core>>) -> HttpResult {
    Ok(Json(c.store.call(|p| crate::maintenance::preview(&p.db)).await?))
}

#[derive(Deserialize)]
struct RangeQuery {
    before: Option<String>,
    after: Option<String>,
}

async fn delete_timeline_range(
    State(c): State<Arc<Core>>,
    Query(q): Query<RangeQuery>,
) -> HttpResult {
    Ok(Json(
        c.maintain(crate::maintenance::Action::Range {
            before: q.before,
            after: q.after,
        })
        .await?,
    ))
}

async fn message_context(State(c): State<Arc<Core>>, Path(id): Path<String>) -> HttpResult {
    let result = c
        .store
        .call(move |p| {
            use rusqlite::OptionalExtension;
            let row: Option<(String, String, i64)> = p
                .db
                .query_row(
                    "SELECT id,episode_id,sequence_no FROM conversation_messages WHERE id=?1 AND timeline_id='primary-timeline'",
                    [&id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((_, episode_id, seq)) = row else {
                return Ok(None);
            };
            let mut stmt = p.db.prepare(
                "SELECT id,role,content,status,created_at,episode_id,sequence_no
                 FROM conversation_messages WHERE timeline_id='primary-timeline' AND sequence_no BETWEEN ?1 AND ?2
                 ORDER BY sequence_no ASC",
            )?;
            let items = stmt
                .query_map(rusqlite::params![(seq - 5).max(0), seq + 5], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "role": r.get::<_, String>(1)?,
                        "content": r.get::<_, String>(2)?,
                        "status": r.get::<_, String>(3)?,
                        "created_at": r.get::<_, String>(4)?,
                        "episode_id": r.get::<_, String>(5)?,
                        "sequence_no": r.get::<_, i64>(6)?,
                    }))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(Some(json!({
                "message_id": id,
                "episode_id": episode_id,
                "items": items,
            })))
        })
        .await?;
    result
        .map(Json)
        .ok_or_else(|| HttpError::new(StatusCode::NOT_FOUND, "Message not found"))
}

// --- Memory context inspection & exclusion ---

async fn memory_context_get(
    State(c): State<Arc<Core>>,
    Path(message_id): Path<String>,
) -> HttpResult {
    require_dev_mode(&c).await?;
    let result = c
        .store
        .call(move |p| {
            use rusqlite::OptionalExtension;
            let raw: Option<String> = p
                .db
                .query_row(
                    "SELECT metadata_json FROM conversation_messages WHERE id=?1 AND timeline_id='primary-timeline'",
                    [&message_id],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(meta_raw) = raw else {
                return Ok(None);
            };
            let meta: Value = serde_json::from_str(&meta_raw).unwrap_or_default();
            let items = meta
                .get("context_memories")
                .cloned()
                .unwrap_or_else(|| json!([]));
            Ok(Some(json!({"message_id": message_id, "items": items})))
        })
        .await?;
    result
        .map(Json)
        .ok_or_else(|| HttpError::new(StatusCode::NOT_FOUND, "Message not found"))
}

async fn memory_context_exclude(
    State(c): State<Arc<Core>>,
    Json(body): Json<Value>,
) -> HttpResult {
    require_dev_mode(&c).await?;
    let memory_id = body["memory_id"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .ok_or_else(|| HttpError::invalid("memory_id required"))?;
    let session_id = body["session_id"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .unwrap_or("default");
    if let Ok(mut map) = c.excluded_memories.lock() {
        map.entry(session_id.to_owned())
            .or_default()
            .insert(memory_id.to_owned());
    }
    Ok(Json(json!({"excluded": memory_id, "session_id": session_id})))
}

// --- Episodes ---

async fn list_episodes(State(c): State<Arc<Core>>, Query(q): Query<EventQuery>) -> HttpResult {
    let limit = checked_limit(q.limit, 50, 200)?;
    Ok(Json(
        c.store
            .call(move |p| {
                let mut stmt = p.db.prepare(
                    "SELECT id,status,title,started_at,last_activity_at,ended_at,message_count
                     FROM conversation_episodes WHERE timeline_id='primary-timeline'
                     ORDER BY last_activity_at DESC LIMIT ?1",
                )?;
                let items = stmt
                    .query_map([limit], |r| {
                        let ended: Option<String> = r.get(5)?;
                        Ok(json!({
                            "id": r.get::<_, String>(0)?,
                            "status": r.get::<_, String>(1)?,
                            "title": r.get::<_, Option<String>>(2)?,
                            "started_at": r.get::<_, String>(3)?,
                            "last_activity_at": r.get::<_, String>(4)?,
                            "ended_at": ended,
                            "closed_at": ended,
                            "message_count": r.get::<_, i64>(6)?,
                        }))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(json!({"items": items}))
            })
            .await?,
    ))
}

async fn get_episode(State(c): State<Arc<Core>>, Path(id): Path<String>) -> HttpResult {
    let result = c
        .store
        .call(move |p| {
            use rusqlite::OptionalExtension;
            let ep: Option<Value> = p
                .db
                .query_row(
                    "SELECT id,status,title,started_at,last_activity_at,ended_at,message_count,metadata_json
                     FROM conversation_episodes WHERE id=?1 AND timeline_id='primary-timeline'",
                    [&id],
                    |r| {
                        let ended: Option<String> = r.get(5)?;
                        let meta_raw: Option<String> = r.get(7)?;
                        let meta: Value = meta_raw
                            .as_deref()
                            .and_then(|s| serde_json::from_str(s).ok())
                            .unwrap_or_else(|| json!({}));
                        Ok(json!({
                            "id": r.get::<_, String>(0)?,
                            "status": r.get::<_, String>(1)?,
                            "title": r.get::<_, Option<String>>(2)?,
                            "started_at": r.get::<_, String>(3)?,
                            "last_activity_at": r.get::<_, String>(4)?,
                            "ended_at": ended,
                            "closed_at": ended,
                            "message_count": r.get::<_, i64>(6)?,
                            "metadata": meta,
                        }))
                    },
                )
                .optional()?;
            let Some(mut ep) = ep else {
                return Ok(None);
            };
            let summary: Option<String> = p
                .db
                .query_row(
                    "SELECT summary_text FROM episode_summaries WHERE episode_id=?1 ORDER BY created_at DESC LIMIT 1",
                    [&id],
                    |r| r.get(0),
                )
                .optional()?;
            ep["summary"] = json!(summary);
            Ok(Some(ep))
        })
        .await?;
    result
        .map(Json)
        .ok_or_else(|| HttpError::new(StatusCode::NOT_FOUND, "Episode not found"))
}

async fn close_current_episode(State(c): State<Arc<Core>>) -> HttpResult {
    let closed = c
        .store
        .call(|p| {
            use rusqlite::OptionalExtension;
            let cur: Option<String> = p
                .db
                .query_row(
                    "SELECT current_episode_id FROM conversation_timelines WHERE id='primary-timeline'",
                    [],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
            let Some(ep_id) = cur else {
                return Ok(None);
            };
            let stamp = crate::now();
            p.db.execute(
                "UPDATE conversation_episodes SET status='closed',ended_at=?1 WHERE id=?2",
                rusqlite::params![stamp, ep_id],
            )?;
            p.db.execute(
                "UPDATE conversation_timelines SET current_episode_id=NULL,updated_at=?1 WHERE id='primary-timeline'",
                [&stamp],
            )?;
            Ok(Some(json!({"closed_episode_id": ep_id, "ended_at": stamp, "closed_at": stamp})))
        })
        .await?;
    if let Some(val) = closed {
        c.events.publish("episode.closed", "info", "Episode closed", val.clone());
        Ok(Json(val))
    } else {
        Ok(Json(json!({"closed_episode_id": null})))
    }
}

// --- Memory index status, topic patch, commitment patch ---

async fn index_status(State(c): State<Arc<Core>>) -> HttpResult {
    Ok(Json(
        c.store
            .call(|p| {
                let semantic = p.enabled() && p.settings.semantic();
                let provider = crate::recall::provider(&p.e5).model().to_owned();
                let vectors: i64 = p.db.query_row(
                    "SELECT COUNT(*) FROM semantic_vectors",
                    [],
                    |r| r.get(0),
                ).unwrap_or(0);
                let active_memories: i64 = p.db.query_row(
                    "SELECT COUNT(*) FROM memory_items WHERE relationship_id='primary' AND status='active'",
                    [],
                    |r| r.get(0),
                ).unwrap_or(0);
                Ok(json!({
                    "state": "healthy",
                    "backend": "sqlite",
                    "semantic_enabled": semantic,
                    "provider": provider,
                    "vector_count": vectors,
                    "active_memory_count": active_memories,
                    "missing_ids": [],
                    "stale_ids": [],
                }))
            })
            .await?,
    ))
}

async fn patch_topic(
    State(c): State<Arc<Core>>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> HttpResult {
    let result = c
        .store
        .call(move |p| {
            use rusqlite::OptionalExtension;
            let current_title: Option<String> = p
                .db
                .query_row(
                    "SELECT title FROM memory_topics WHERE id=?1 AND relationship_id='primary'",
                    [&id],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(cur_title) = current_title else {
                return Ok(None);
            };
            let title = body["title"].as_str().map(str::trim).filter(|s| !s.is_empty());
            let summary = body["summary_text"]
                .as_str()
                .or_else(|| body["summary"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let status = body["status"]
                .as_str()
                .filter(|s| matches!(*s, "active" | "paused" | "resolved" | "archived"));
            let stamp = crate::now();
            let tx = p.db.transaction()?;
            if let Some(t) = title {
                tx.execute(
                    "UPDATE memory_topics SET title=?1,updated_at=?2 WHERE id=?3",
                    rusqlite::params![t, stamp, id],
                )?;
            }
            if let Some(s) = summary {
                let next_ver: i64 = tx.query_row(
                    "SELECT COALESCE(MAX(version), 0) + 1 FROM memory_topic_versions WHERE topic_id=?1",
                    [&id],
                    |r| r.get(0),
                )?;
                tx.execute(
                    "UPDATE memory_topics SET summary_text=?1,updated_at=?2 WHERE id=?3",
                    rusqlite::params![s, stamp, id],
                )?;
                let _ = tx.execute(
                    "INSERT INTO memory_topic_versions(id,topic_id,version,title,summary_text,reason,created_at) VALUES(?1,?2,?3,?4,?5,'user_edit',?6)",
                    rusqlite::params![crate::id(), id, next_ver, title.unwrap_or(&cur_title), s, stamp],
                );
            }
            if let Some(st) = status {
                tx.execute(
                    "UPDATE memory_topics SET status=?1,updated_at=?2 WHERE id=?3",
                    rusqlite::params![st, stamp, id],
                )?;
            }
            let item = tx.query_row(
                "SELECT * FROM memory_topics WHERE id=?1 AND relationship_id='primary'",
                [&id],
                crate::memory::object,
            )?;
            tx.commit()?;
            Ok(Some(json!({"topic": item})))
        })
        .await?;
    result
        .map(Json)
        .ok_or_else(|| HttpError::new(StatusCode::NOT_FOUND, "Topic not found"))
}

async fn patch_commitment(
    State(c): State<Arc<Core>>,
    Path(key): Path<String>,
    Json(body): Json<Value>,
) -> HttpResult {
    let result = c
        .store
        .call(move |p| {
            use rusqlite::OptionalExtension;
            let exists: bool = p.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM memory_commitments WHERE id=?1 AND relationship_id='primary')",
                [&key],
                |r| r.get(0),
            )?;
            if !exists {
                return Ok(None);
            }
            let stamp = crate::now();
            let tx = p.db.transaction()?;
            if let Some(status) = body["status"]
                .as_str()
                .filter(|s| matches!(*s, "open" | "completed" | "cancelled"))
            {
                let completed_at: Option<&str> = if status == "completed" { Some(&stamp) } else { None };
                tx.execute(
                    "UPDATE memory_commitments SET status=?1,completed_at=?2,updated_at=?3,user_locked=1 WHERE id=?4 AND relationship_id='primary'",
                    rusqlite::params![status, completed_at, stamp, key],
                )?;
                tx.execute(
                    "UPDATE scheduled_reminders SET revision=?1 WHERE commitment_id=?2",
                    rusqlite::params![crate::id(), key],
                )?;
            }
            if let Some(title) = body["title"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                tx.execute(
                    "UPDATE memory_commitments SET title=?1,updated_at=?2,user_locked=1 WHERE id=?3 AND relationship_id='primary'",
                    rusqlite::params![title, stamp, key],
                )?;
            }
            let item = tx
                .query_row(
                    "SELECT * FROM memory_commitments WHERE id=?1 AND relationship_id='primary'",
                    [&key],
                    crate::memory::object,
                )
                .optional()?;
            tx.commit()?;
            Ok(item.map(|it| json!({"commitment": it})))
        })
        .await?;
    c.reminder_wake.notify_one();
    result
        .map(Json)
        .ok_or_else(|| HttpError::new(StatusCode::NOT_FOUND, "Memory commitment not found"))
}
