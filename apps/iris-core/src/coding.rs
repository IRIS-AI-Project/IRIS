use crate::{
    coding_sandbox::{Limits, Sandbox},
    core::{Core, Error},
    id, now,
    provider::Provider,
};
use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command, sync::Notify};
use tokio_util::sync::CancellationToken;

#[path = "coding_chat.rs"]
mod chat;
pub(crate) use chat::chat_action;

const IMAGE: &str = "neuroasist-coding:1.0.0";
const DOCKERFILE: &str = include_str!("../../backend/docker/coding.Dockerfile");

fn strip_unc_prefix(p: &std::path::Path) -> String {
    let s = p.to_string_lossy();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_owned()
}

fn docker_bin() -> String {
    if let Ok(explicit) = std::env::var("DOCKER_CLI") {
        if !explicit.trim().is_empty() && std::path::Path::new(&explicit).exists() {
            return explicit;
        }
    }
    if let Some(path_os) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_os) {
            for name in ["docker.exe", "docker"] {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return candidate.to_string_lossy().into_owned();
                }
            }
        }
    }
    #[cfg(windows)]
    {
        for candidate in [
            r"C:\Program Files\Docker\Docker\resources\bin\docker.exe",
            r"C:\ProgramData\DockerDesktop\version-bin\docker.exe",
        ] {
            if std::path::Path::new(candidate).exists() {
                return candidate.to_owned();
            }
        }
    }
    "docker".to_owned()
}

fn reject_code(status: StatusCode, code: &str, message: &str) -> (StatusCode, Json<Value>) {
    (status, Json(json!({"detail":{"code":code,"message":message}})))
}

type Reply = Result<Json<Value>, (StatusCode, Json<Value>)>;
fn reject(s: &str) -> (StatusCode, Json<Value>) {
    (StatusCode::CONFLICT, Json(json!({"detail":s})))
}
pub struct Agent {
    key: Option<String>,
    wake: Notify,
    active: Mutex<Option<(String, CancellationToken)>>,
    worker: Mutex<Option<tokio::task::JoinHandle<()>>>,
    apply: tokio::sync::Mutex<()>,
    image_prepare: Mutex<Option<CancellationToken>>,
    image_state: Mutex<Value>,
}
impl Agent {
    pub fn new(key: Option<String>) -> Self {
        Self {
            key,
            wake: Notify::new(),
            active: Mutex::new(None),
            worker: Mutex::new(None),
            apply: Default::default(),
            image_prepare: Mutex::new(None),
            image_state: Mutex::new(json!({
                "status": "idle",
                "phase": null,
                "progress": null,
                "error": null,
                "started_at": null,
                "completed_at": null,
            })),
        }
    }
    pub fn cancel(&self, key: &str) {
        if let Some((id, t)) = &*self.active.lock().unwrap()
            && id == key
        {
            t.cancel()
        }
        self.wake.notify_one();
    }
    pub async fn stop(&self) {
        if let Some(t) = self.image_prepare.lock().unwrap().take() {
            t.cancel();
        }
        let handle = self.worker.lock().unwrap().take();
        if let Some(h) = handle {
            let _ = h.await;
        }
    }
}
pub fn routes() -> Router<Arc<Core>> {
    Router::new()
        .route("/coding/status", get(status))
        .route("/coding/image", get(image_status))
        .route("/coding/image/prepare", post(image_prepare))
        .route("/coding/image/cancel", post(image_cancel))
        .route("/coding/projects", post(register))
        .route("/skills/plugins/{skill_id}", axum::routing::patch(toggle_plugin))
        .route("/coding/tasks", post(create).delete(clear_tasks))
        .route("/coding/tasks/{id}/retry", post(retry))
        .route("/coding/tasks/{id}/instructions", post(instruct))
        .route("/coding/tasks/{id}/apply", post(apply))
}
fn roots(c: &Core) -> Vec<PathBuf> {
    let Ok(profile) = c.config.profile.canonicalize() else {
        return vec![];
    };
    let mut paths: Vec<String> = std::fs::read(c.config.profile.join("coding-projects.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    paths.extend(
        std::env::var("CODING_ALLOWED_PROJECT_ROOTS")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_owned()),
    );
    paths
        .into_iter()
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_dir())
        .filter_map(|p| p.canonicalize().ok())
        .filter(|p| p.parent().is_some() && !p.starts_with(&profile) && !profile.starts_with(p))
        .collect()
}
fn project(c: &Core, s: &str) -> Result<Option<PathBuf>> {
    if s.is_empty() {
        return Ok(None);
    }
    let path = PathBuf::from(s).canonicalize()?;
    ensure!(roots(c).contains(&path), "Unapproved project");
    Ok(Some(path))
}
fn workspace(c: &Core, key: &str) -> Result<PathBuf> {
    ensure!(
        key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid task"
    );
    let root = c.config.profile.join("coding-workspaces");
    std::fs::create_dir_all(&root)?;
    ensure!(
        root.canonicalize()? == c.config.profile.canonicalize()?.join("coding-workspaces"),
        "Invalid workspace"
    );
    let path = root.join(key);
    if path.exists() {
        ensure!(
            path.canonicalize()? == root.canonicalize()?.join(key),
            "Workspace redirected"
        )
    }
    Ok(path)
}
pub async fn enabled(c: &Core) -> bool {
    c.store
        .call(|p| Ok(p.settings.coding_enabled()))
        .await
        .unwrap_or(false)
}
fn accepting(p: &crate::storage::Profile) -> bool {
    p.settings.coding_enabled() && p.settings.coding_disabling_mode().is_none()
}

// Waiting for user input cannot drain without a new instruction. Keep those
// tasks saved, and finish disabling once all runnable tasks have completed.
fn finish_wait(p: &mut crate::storage::Profile) -> crate::core::Result<()> {
    if p.settings.coding_disabling_mode().as_deref() == Some("wait") {
        let busy: bool = p.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM coding_tasks WHERE status IN ('pending','running'))",
            [], |r| r.get(0),
        )?;
        if !busy {
            p.settings.set_coding_with_mode(false, None)
                .map_err(|(k, d)| Error::new(k, d))?;
        }
    }
    Ok(())
}
async fn docker(args: &[&str]) -> bool {
    let mut cmd = Command::new(docker_bin());
    cmd.args(args)
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    matches!(tokio::time::timeout(Duration::from_secs(5),cmd.status()).await,Ok(Ok(v)) if v.success())
}
async fn image_status(State(c): State<Arc<Core>>) -> Reply {
    let cli = docker(&["--version"]).await;
    let daemon = cli && docker(&["info"]).await;
    let available = daemon && docker(&["image", "inspect", IMAGE]).await;
    let state = c.coding.image_state.lock().unwrap().clone();
    Ok(Json(json!({
        "docker_cli_available": cli,
        "docker_daemon_available": daemon,
        "docker_image_available": available,
        "docker_image_name": IMAGE,
        "prepare": state,
    })))
}
async fn image_prepare(State(c): State<Arc<Core>>) -> Reply {
    if c.coding.image_prepare.lock().unwrap().is_some() {
        return Err(reject_code(StatusCode::CONFLICT, "image_preparing", "Docker image build already running"));
    }
    let token = c.shutdown_token().child_token();
    *c.coding.image_prepare.lock().unwrap() = Some(token.clone());
    *c.coding.image_state.lock().unwrap() = json!({
        "status": "building",
        "phase": "building",
        "progress": 0,
        "error": null,
        "started_at": now(),
        "completed_at": null,
    });
    let owner = c.clone();
    tokio::spawn(async move {
        let res: Result<()> = (async {
            let tmp = tempfile::tempdir()?;
            std::fs::write(tmp.path().join("Dockerfile"), DOCKERFILE)?;
            let mut cmd = Command::new(docker_bin());
            cmd.args(["build", "-t", IMAGE, &strip_unc_prefix(tmp.path())])
                .kill_on_drop(true)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped());
            #[cfg(windows)]
            cmd.creation_flags(0x08000000);
            let status = tokio::select! {
                _ = token.cancelled() => anyhow::bail!("Cancelled"),
                r = cmd.status() => r?,
            };
            ensure!(status.success(), "Docker build failed");
            Ok(())
        })
        .await;
        let cancelled = token.is_cancelled();
        *owner.coding.image_prepare.lock().unwrap() = None;
        *owner.coding.image_state.lock().unwrap() = json!({
            "status": if cancelled { "cancelled" } else if res.is_ok() { "ready" } else { "failed" },
            "phase": if res.is_ok() { "done" } else { "error" },
            "progress": if res.is_ok() { 100 } else { 0 },
            "error": res.err().map(|e| e.to_string()),
            "completed_at": now(),
        });
    });
    Ok(Json(json!({"status": "building", "image": IMAGE})))
}
async fn image_cancel(State(c): State<Arc<Core>>) -> Reply {
    if let Some(t) = c.coding.image_prepare.lock().unwrap().take() {
        t.cancel();
        Ok(Json(json!({"cancelled": true})))
    } else {
        Ok(Json(json!({"cancelled": false})))
    }
}
async fn status(State(c): State<Arc<Core>>) -> Reply {
    let (en, disabling_mode) = c
        .store
        .call(|p| Ok((p.settings.coding_enabled(), p.settings.coding_disabling_mode())))
        .await
        .map_err(|_| reject("Settings unavailable"))?;
    let s = c
        .settings()
        .await
        .map_err(|_| reject("Settings unavailable"))?;
    let cli = docker(&["--version"]).await;
    let daemon = cli && docker(&["info"]).await;
    let image = daemon && docker(&["image", "inspect", IMAGE]).await;
    let queued = c
        .store
        .call(|p| {
            Ok(p.db.query_row(
                "SELECT count(*) FROM coding_tasks WHERE status='pending'",
                [],
                |r| r.get::<_, i64>(0),
            )?)
        })
        .await
        .unwrap_or_default();
    let active = c
        .coding
        .active
        .lock()
        .unwrap()
        .as_ref()
        .map(|(k, _)| k.clone());
    let allowed_roots: Vec<String> = roots(&c).iter().map(|p| strip_unc_prefix(p)).collect();
    let available = en && image && c.coding.key.is_some();
    Ok(Json(
        json!({"enabled":en,"configured_enabled":en,"disabling":disabling_mode.is_some(),"disabling_mode":disabling_mode,"available":available,"availability_reason":if available{None}else if !en{Some("Coding Agent disabled")}else{Some("Coding API key and local Docker image required")},"docker_cli_available":cli,"docker_daemon_available":daemon,"docker_image_available":image,"docker_image_name":IMAGE,"model":s["coding_model"],"available_models":s["coding_available_models"],"project_root":s["coding_project_root"],"allowed_project_roots":allowed_roots,"workspace_name":s["coding_workspace_name"],"workspace_root":strip_unc_prefix(&c.config.profile.join("coding-workspaces")),"auto_delegate":s["coding_auto_delegate"].as_bool().unwrap_or(false),"active_task_id":active,"active_task_status":active.as_ref().map(|_|"running"),"queued_count":queued}),
    ))
}
async fn detail(c: &Core, k: String) -> Reply {
    c.store
        .call(move |p| crate::coding_history::tasks(p, Some(k), 1, false))
        .await
        .map_err(|_| reject("Task unavailable"))?
        .map(Json)
        .ok_or_else(|| reject("Unknown task"))
}
fn queue(db: &rusqlite::Connection, key: &str) -> rusqlite::Result<()> {
    db.execute("INSERT INTO background_jobs(id,type,status,payload_json,idempotency_key,available_at,created_at,updated_at) VALUES(?1,'coding_task','pending',?2,?3,?4,?4,?4) ON CONFLICT(type,idempotency_key) WHERE idempotency_key IS NOT NULL DO UPDATE SET status='pending',available_at=excluded.available_at,completed_at=NULL,updated_at=excluded.updated_at",params![id(),json!({"task_id":key}).to_string(),format!("coding-task:{key}"),now()])?;
    event(db, key, "task.queued", "Coding task queued")
}
fn event(db: &rusqlite::Connection, key: &str, kind: &str, msg: &str) -> rusqlite::Result<()> {
    db.execute("INSERT INTO coding_task_events(task_id,type,level,message,payload_json,created_at) VALUES(?,?,'info',?,'{}',?)",params![key,kind,msg,now()])?;
    Ok(())
}
fn cancel_queued_jobs(db: &rusqlite::Connection) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE background_jobs SET status='cancelled',lease_owner=NULL,lease_until=NULL,completed_at=?1,updated_at=?1
         WHERE type='coding_task' AND status IN ('pending','running')
         AND EXISTS (SELECT 1 FROM coding_tasks t WHERE t.status='cancelled'
                     AND background_jobs.idempotency_key='coding-task:' || t.id)",
        [now()],
    )?;
    Ok(())
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    objective: String,
    session_id: Option<String>,
    project_root: Option<String>,
    #[serde(default)]
    context_files: Vec<String>,
}
async fn create(
    State(c): State<Arc<Core>>,
    Json(input): Json<Create>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    if !enabled(&c).await || c.coding.key.is_none() {
        return Err(reject("Coding Agent unavailable"));
    }
    if !(3..=12000).contains(&input.objective.trim().chars().count())
        || input.context_files.len() > 40
    {
        return Err(reject("Invalid objective or context"));
    }
    let s = c
        .settings()
        .await
        .map_err(|_| reject("Settings unavailable"))?;
    let requested = input.project_root.as_deref().unwrap_or_else(|| {
        if input.context_files.is_empty() {
            ""
        } else {
            s["coding_project_root"].as_str().unwrap_or_default()
        }
    });
    let root = project(&c, requested).map_err(|_| reject("Project not approved"))?;
    if root.is_none() && !input.context_files.is_empty() {
        return Err(reject("No project selected"));
    }
    let k = id();
    let key = k.clone();
    c.store.call(move|p|{
 if !accepting(p) { return Err(Error::conflict("Coding Agent is disabling")); }
 let tx=p.db.transaction()?;
 tx.execute("INSERT INTO coding_tasks(id,session_id,objective,model,project_root,workspace_name,context_files_json,status,cancellation_requested,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,'pending',0,?8,?8)",params![key,input.session_id,input.objective,s["coding_model"].as_str(),root.unwrap_or_default().to_string_lossy(),s["coding_workspace_name"].as_str(),json!(input.context_files).to_string(),now()])?;
 queue(&tx,&key)?;tx.commit()?;Ok(())
 }).await.map_err(|_|reject("Failed to queue task"))?;
    c.coding.wake.notify_one();
    Ok((StatusCode::CREATED, detail(&c, k).await?))
}
async fn retry(State(c): State<Arc<Core>>, Path(k): Path<String>) -> Reply {
    resume(c, k, None).await
}
async fn instruct(
    State(c): State<Arc<Core>>,
    Path(k): Path<String>,
    Json(data): Json<Value>,
) -> Reply {
    let text = data["text"]
        .as_str()
        .map(str::trim)
        .filter(|t| !t.is_empty() && t.chars().count() <= 4000)
        .ok_or_else(|| reject("Invalid instruction"))?;
    resume(c, k, Some(text.to_owned())).await
}
async fn resume(c: Arc<Core>, k: String, text: Option<String>) -> Reply {
    if !enabled(&c).await || c.coding.key.is_none() {
        return Err(reject("Coding Agent unavailable"));
    }
    let key = k.clone();
    c.store.call(move|p|{
 if !accepting(p) { return Err(Error::conflict("Coding Agent is disabling")); }
 let tx=p.db.transaction()?;
 let state:String=tx.query_row("SELECT status FROM coding_tasks WHERE id=?",[&key],|r|r.get(0))?;
 if let Some(t)=text{
 if !matches!(state.as_str(),"waiting_for_input"|"running"|"pending"){return Err(Error::conflict("Inactive task"))}
 tx.execute("INSERT INTO coding_task_instructions(task_id,text,status,created_at) VALUES(?,?,'pending',?)",params![key,t,now()])?;
 }else if !matches!(state.as_str(),"failed"|"cancelled"|"waiting_for_input"){return Err(Error::conflict("Cannot retry"))}
 if !matches!(state.as_str(),"running"|"pending"){
 tx.execute("UPDATE coding_tasks SET status='pending',cancellation_requested=0,error_text=NULL,completed_at=NULL,updated_at=? WHERE id=?",params![now(),key])?;
 queue(&tx,&key)?;
 }
 tx.commit()?;Ok(())
 }).await.map_err(|_|reject("Cannot resume task"))?;
    c.coding.wake.notify_one();
    detail(&c, k).await
}
fn reopen(c: &Core, t: &Value) -> Result<Sandbox> {
    let path = workspace(c, t["id"].as_str().context("id")?)?;
    let project = project(c, t["project_root"].as_str().context("project")?)?;
    Sandbox::open(
        &path,
        project.as_deref(),
        serde_json::from_value(t["base_manifest"].clone())?,
        Limits::default(),
    )
}
async fn apply(State(c): State<Arc<Core>>, Path(k): Path<String>) -> Reply {
    let _guard = c.coding.apply.lock().await;
    let Json(t) = detail(&c, k.clone()).await?;
    let is_standalone = t["project_root"] == "" || t["project_root"].is_null();
    if t["status"] != "review_ready" || (!is_standalone && t["result"]["verified"] != true) {
        return Err(reject("Reviewed patch required"));
    }
    let applied_files: Vec<String> = t["result"]["changes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v["path"].as_str().map(str::to_owned))
        .collect();
    let applied = if is_standalone {
        true
    } else {
        let sandbox = reopen(&c, &t).map_err(|_| reject("Workspace or project changed"))?;
        tokio::task::spawn_blocking(move || -> Result<()> {
            ensure!(
                json!(sandbox.changes()?) == t["result"]["changes"]
                    && sandbox.diff_text(600001)? == t["patch_text"],
                "Review changed"
            );
            let reviewed: Vec<crate::coding_sandbox::Change> =
                serde_json::from_value(t["result"]["changes"].clone())?;
            sandbox.apply(&reviewed)?;
            Ok(())
        })
        .await
        .is_ok_and(|r| r.is_ok())
    };
    let key = k.clone();
    c.store.call(move|p|{
 let tx=p.db.transaction()?;
 let mut result: Value = tx.query_row("SELECT result_json FROM coding_tasks WHERE id=?",[&key],|r|r.get::<_,Option<String>>(0)).optional()?.flatten().and_then(|s|serde_json::from_str(&s).ok()).unwrap_or_else(||json!({}));
 if applied {
  result["applied_files"] = json!(applied_files);
 }
 tx.execute("UPDATE coding_tasks SET status=?,result_json=?,updated_at=? WHERE id=? AND status='review_ready'",params![if applied{"applied"}else{"conflicted"},result.to_string(),now(),key])?;
 event(&tx,&key,if applied{"task.applied"}else{"task.conflicted"},"Patch review completed")?;tx.commit()?;Ok(())
 }).await.map_err(|_|reject("Failed to persist apply result"))?;
    if !applied {
        return Err(reject("Patch conflict"));
    }
    detail(&c, k).await
}
async fn clear_tasks(State(c): State<Arc<Core>>) -> Reply {
    let cleared = c.store.call(|p| {
        let tx = p.db.transaction()?;
        let ids: Vec<String> = tx.prepare("SELECT id FROM coding_tasks WHERE status NOT IN ('pending','running')")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for tid in &ids {
            tx.execute("DELETE FROM coding_task_events WHERE task_id=?1", [tid])?;
            tx.execute("DELETE FROM coding_task_instructions WHERE task_id=?1", [tid])?;
            tx.execute("DELETE FROM coding_tasks WHERE id=?1", [tid])?;
        }
        tx.commit()?;
        Ok(ids)
    }).await.map_err(|_| reject("Failed to clear coding tasks"))?;
    for tid in &cleared {
        if let Ok(path) = workspace(&c, tid) {
            let _ = std::fs::remove_dir_all(path);
        }
    }
    Ok(Json(json!({"deleted": cleared.len()})))
}
pub fn start(c: &Arc<Core>) {
    let owner = c.clone();
    *c.coding.worker.lock().unwrap() = Some(tokio::spawn(async move {
        let stop = owner.shutdown_token();
        let _=owner.store.call(|p|{
            p.db.execute("UPDATE coding_tasks SET status=CASE WHEN cancellation_requested=1 THEN 'cancelled' ELSE 'failed' END,error_text='Interrupted isolated task. Verify workspace before retry.',completed_at=?1,updated_at=?1 WHERE status='running'",[now()])?;
            finish_wait(p)
        }).await;
        if owner.coding.key.is_none() {
            // A persisted drain cannot finish without credentials. Preserve
            // queued tasks and leave the plugin disabled until it is configured.
            let _ = owner.store.call(|p| {
                if p.settings.coding_disabling_mode().as_deref() == Some("wait") {
                    p.settings.set_coding_with_mode(false, None)
                        .map_err(|(k, d)| Error::new(k, d))?;
                }
                Ok(())
            }).await;
        }
        while !stop.is_cancelled() {
            let _ = owner.store.call(|p| {
                cancel_queued_jobs(&p.db)?;
                finish_wait(p)
            }).await;
            if owner.coding.key.is_some() && enabled(&owner).await {
                let claimed=owner.store.call(|p|{
 if !p.settings.coding_enabled(){return Ok(None)}
 let tx=p.db.transaction()?;
 let k=tx.query_row("SELECT id FROM coding_tasks WHERE status='pending' AND cancellation_requested=0 ORDER BY created_at LIMIT 1",[],|r|r.get::<_,String>(0)).optional()?;
 if let Some(key)=&k{tx.execute("UPDATE coding_tasks SET status='running',updated_at=? WHERE id=?",params![now(),key])?;event(&tx,key,"task.started","Coding task started")?;}
 tx.commit()?;Ok(k)
 }).await;
                if let Ok(Some(key)) = claimed {
                    let token = stop.child_token();
                    *owner.coding.active.lock().unwrap() = Some((key.clone(), token.clone()));
                    let result = execute(&owner, &key, &token).await;
                    *owner.coding.active.lock().unwrap() = None;
                    let _=owner.store.call(move|p|{
 let tx=p.db.transaction()?;
 let (state,result,patch)=result.unwrap_or_else(|_|("failed",json!({}),String::new()));
 let cancelled=tx.query_row("SELECT cancellation_requested FROM coding_tasks WHERE id=?",[&key],|r|r.get::<_,bool>(0))?;
 let state=if cancelled||token.is_cancelled(){"cancelled"}else{state};
 tx.execute("UPDATE coding_tasks SET status=?1,result_json=?2,patch_text=?3,updated_at=?4,completed_at=CASE WHEN ?1='waiting_for_input' THEN NULL ELSE ?4 END,error_text=CASE WHEN ?1='failed' THEN 'Isolated task failed; check Docker image, credentials and project permissions' ELSE NULL END WHERE id=?5",params![state,result.to_string(),patch,now(),key])?;
 tx.execute("UPDATE background_jobs SET status=?3,completed_at=?1,updated_at=?1 WHERE type='coding_task' AND idempotency_key=?2",params![now(),format!("coding-task:{key}"),if state=="cancelled"{"cancelled"}else{"completed"}])?;
 event(&tx,&key,&format!("task.{state}"),state)?;
 tx.commit()?;
 finish_wait(p)?;
 Ok(())
 }).await;
                    continue;
                }
            }
            tokio::select! {_=stop.cancelled()=>break,_=owner.coding.wake.notified()=>{}}
        }
    }));
}
async fn run_command(s: &Sandbox, args: &[String], token: &CancellationToken) -> Result<Value> {
    let mut cmd = Command::from(s.docker_command(IMAGE, args)?);
    cmd.kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let mut child = cmd.spawn()?;
    async fn read(mut pipe: impl tokio::io::AsyncRead + Unpin) -> Result<String> {
        let mut bytes = Vec::new();
        let mut buf = [0; 8192];
        loop {
            let n = pipe.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&buf[..n.min(100000 - bytes.len())]);
        }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
    let out = child.stdout.take().unwrap();
    let err = child.stderr.take().unwrap();
    let finished = tokio::select! {_=token.cancelled()=>None,_=tokio::time::sleep(Duration::from_secs(180))=>None,r=async{tokio::join!(child.wait(),read(out),read(err))}=>Some(r)};
    if let Some((status, out, err)) = finished {
        return Ok(json!({"exit_code":status?.code(),"stdout":out?,"stderr":err?}));
    }
    let _ = child.kill().await;
    let name = format!(
        "iris-{}",
        s.work_root()
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
    );
    docker(&["rm", "-f", &name]).await;
    anyhow::bail!("Stopped")
}
async fn execute(
    c: &Core,
    k: &str,
    token: &CancellationToken,
) -> Result<(&'static str, Value, String)> {
    let key = k.to_owned();
    let t = c
        .store
        .call(move |p| crate::coding_history::tasks(p, Some(key), 1, false))
        .await?
        .context("Task")?;
    ensure!(
        !token.is_cancelled()
            && c.coding.key.is_some()
            && enabled(c).await
            && t["cancellation_requested"] != true
            && docker(&["image", "inspect", IMAGE]).await,
        "Docker unavailable"
    );
    let path = workspace(c, k)?;
    let sandbox = if path.exists() {
        reopen(c, &t)?
    } else {
        let root = project(c, t["project_root"].as_str().context("root")?)?;
        let files: Vec<String> = serde_json::from_value(t["context_files"].clone())?;
        let copy = path.clone();
        let sandbox = tokio::task::spawn_blocking(move || {
            Sandbox::snapshot(&copy, root.as_deref(), &files, Limits::default())
        })
        .await??;
        let manifest = json!(sandbox.manifest()).to_string();
        let key = k.to_owned();
        c.store
            .call(move |p| {
                p.db.execute(
                    "UPDATE coding_tasks SET workspace_path=?,base_manifest_json=? WHERE id=?",
                    params![path.to_string_lossy(), manifest, key],
                )?;
                Ok(())
            })
            .await?;
        sandbox
    };
    ensure!(
        matches!(
            t["model"].as_str(),
            Some("deepseek-flash" | "deepseek-v4-pro")
        ),
        "Unapproved coding model"
    );
    let provider = Provider::new(
        &c.config.provider_url,
        t["model"].as_str().context("model")?.to_owned(),
        c.coding.key.clone(),
        c.config.provider_limits,
    )?;
    let mut history = vec![
        json!({"role":"system","content":include_str!("coding.txt")}),
        json!({"role":"user","content":json!({"objective":t["objective"],"previous_result":t["result"]}).to_string()}),
    ];
    let mut verified = None;
    for _ in 0..48 {
        ensure!(!token.is_cancelled() && enabled(c).await, "Stopped");
        let key = k.to_owned();
        let instructions=c.store.call(move|p|{
 let tx=p.db.transaction()?;
 let mut list=Vec::new();
 {let mut stmt=tx.prepare("SELECT id,text FROM coding_task_instructions WHERE task_id=? AND status='pending' ORDER BY id LIMIT 8")?;
 for row in stmt.query_map([key],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?)))?{list.push(row?)}}
 for (id,_) in &list{tx.execute("UPDATE coding_task_instructions SET status='consumed',consumed_at=? WHERE id=?",params![now(),id])?;}
 tx.commit()?;Ok(list)
 }).await?;
        for (_, text) in instructions {
            history.push(json!({"role":"user","content":text}));
        }
        while history.len() > 18 {
            history.remove(2);
        }
        let action = match tokio::select! {
            _ = token.cancelled() => anyhow::bail!("Cancelled"),
            r = provider.structured(history.clone(), 8192) => r,
        } {
            Ok(v) => v,
            Err(_) => {
                history.push(json!({"role":"user","content":"{\"ok\":false,\"error\":\"Invalid JSON response. Return a single valid JSON object with an action field.\"}"}));
                continue;
            }
        };
        ensure!(!token.is_cancelled(), "Cancelled");
        let path = action["path"].as_str().unwrap_or_default();
        let response = match action["action"].as_str().unwrap_or_default() {
            "list_files" => match sandbox.list() {
                Ok(v) => json!(v),
                Err(e) => json!({"ok": false, "error": e.to_string()}),
            },
            "read_file" => match sandbox.read(path) {
                Ok(v) => json!(v),
                Err(e) => json!({"ok": false, "error": e.to_string()}),
            },
            "write_file" => match action["content"].as_str() {
                Some(content) => match sandbox.write(path, content) {
                    Ok(()) => json!({"written": true}),
                    Err(e) => json!({"ok": false, "error": e.to_string()}),
                },
                None => json!({"ok": false, "error": "Missing content field"}),
            },
            "delete_file" => match sandbox.delete(path) {
                Ok(()) => json!({"deleted": true}),
                Err(e) => json!({"ok": false, "error": e.to_string()}),
            },
            "run_command" => {
                let Ok(argv) = serde_json::from_value::<Vec<String>>(action["argv"].clone()) else {
                    history.push(json!({"role":"assistant","content":action.to_string()}));
                    history.push(json!({"role":"user","content":"{\"ok\":false,\"error\":\"argv must be a JSON array of strings\"}"}));
                    continue;
                };
                let run = match run_command(&sandbox, &argv, token).await {
                    Ok(r) => r,
                    Err(e) => {
                        if token.is_cancelled() {
                            anyhow::bail!("Cancelled");
                        }
                        json!({"ok": false, "error": e.to_string()})
                    }
                };
                verified = if run["exit_code"] == 0 {
                    Some(sandbox.changes()?)
                } else {
                    None
                };
                let key = k.to_owned();
                let success = verified.is_some();
                c.store
                    .call(move |p| {
                        event(
                            &p.db,
                            &key,
                            "command.finished",
                            if success {
                                "Verification passed"
                            } else {
                                "Verification failed"
                            },
                        )?;
                        Ok(())
                    })
                    .await?;
                run
            }
            "wait_for_input" => {
                return Ok((
                    "waiting_for_input",
                    json!({"question":action["question"]}),
                    String::new(),
                ));
            }
            "finish"
                if !sandbox.changes()?.is_empty()
                    && verified.as_ref() != Some(&sandbox.changes()?) =>
            {
                json!({"ok":false,"error":"Changed code requires a successful sandbox verification command before finish."})
            }
            "finish" => {
                let patch = sandbox.diff_text(600001)?;
                ensure!(patch.len() <= 600000, "Patch too large");
                let changes = sandbox.changes()?;
                let changed_files: Vec<String> = changes.iter().map(|ch| ch.path.clone()).collect();
                return Ok((
                    "review_ready",
                    json!({"summary":action["summary"],"tests":action["tests"],"verified":verified.is_some(),"changes":changes,"changed_files":changed_files}),
                    patch,
                ));
            }
            other => json!({"ok": false, "error": format!("Unknown action: {other}")}),
        };
        history.push(json!({"role":"assistant","content":action.to_string()}));
        history.push(json!({"role":"user","content":response.to_string().chars().take(24000).collect::<String>()}));
    }
    anyhow::bail!("Iteration limit")
}

pub async fn plugin(c: &Core) -> Value {
    let (enabled, mode) = c.store
        .call(|p| Ok((p.settings.coding_enabled(), p.settings.coding_disabling_mode())))
        .await
        .unwrap_or((false, None));
    json!({"id":"coding-agent","title":"Coding Agent","experimental":true,
        "enabled":enabled,"disabling":mode.is_some(),"disabling_mode":mode})
}
async fn toggle_plugin(
    State(c): State<Arc<Core>>,
    Path(skill_id): Path<String>,
    Json(input): Json<Value>,
) -> Reply {
    if skill_id != "coding-agent" {
        return Err(reject_code(StatusCode::NOT_FOUND, "skill_not_found", "Unknown skill plugin"));
    }
    let flag = input["enabled"]
        .as_bool()
        .ok_or_else(|| reject_code(StatusCode::UNPROCESSABLE_ENTITY, "invalid_state", "Invalid plugin state"))?;
    let when_active = input["when_active"].as_str().unwrap_or("").to_owned();
    let has_key = c.coding.key.is_some();
    let res = c.store.call(move |p| {
        let busy: bool = p.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM coding_tasks WHERE status IN ('pending','running','waiting_for_input'))",
            [],
            |r| r.get(0),
        )?;
        if !flag && busy {
            match when_active.as_str() {
                "stop" => {
                    p.db.execute(
                        "UPDATE coding_tasks SET cancellation_requested=1,status=CASE WHEN status='running' THEN status ELSE 'cancelled' END,updated_at=? WHERE status IN ('pending','running','waiting_for_input')",
                        [now()],
                    )?;
                    cancel_queued_jobs(&p.db)?;
                    p.settings.set_coding_with_mode(false, None).map_err(|(k, d)| Error::new(k, d))?;
                    return Ok(false);
                }
                "wait" => {
                    if !has_key {
                        return Err(Error::conflict("coding_credentials_missing"));
                    }
                    p.settings.set_coding_with_mode(true, Some("wait")).map_err(|(k, d)| Error::new(k, d))?;
                    finish_wait(p)?;
                    return Ok(p.settings.coding_enabled());
                }
                _ => {
                    return Err(Error::conflict("skill_busy"));
                }
            }
        }
        p.settings.set_coding_with_mode(flag, None).map_err(|(k, d)| Error::new(k, d))?;
        Ok(p.settings.coding_enabled())
    }).await;
    let status = match res {
        Ok(v) => v,
        Err(e) if e.detail == "skill_busy" => {
            return Err(reject_code(
                StatusCode::CONFLICT,
                "skill_busy",
                "Stop or wait for active tasks before disabling Coding Agent",
            ));
        }
        Err(e) if e.detail == "coding_credentials_missing" => {
            return Err(reject_code(
                StatusCode::CONFLICT,
                "coding_credentials_missing",
                "Coding API key required to drain tasks. Stop the tasks or configure the key.",
            ));
        }
        Err(e) => {
            return Err(reject_code(
                StatusCode::CONFLICT,
                "skill_unavailable",
                e.detail,
            ));
        }
    };
    if !status && let Some((_, token)) = &*c.coding.active.lock().unwrap() {
        token.cancel()
    }
    c.coding.wake.notify_one();
    Ok(Json(plugin(&c).await))
}
async fn register(State(c): State<Arc<Core>>, Json(input): Json<Value>) -> Reply {
    let raw = PathBuf::from(
        input["path"]
            .as_str()
            .ok_or_else(|| reject("Project required"))?,
    );
    if !enabled(&c).await || !raw.is_absolute() || !raw.is_dir() {
        return Err(reject("Invalid project"));
    }
    let path = raw.canonicalize().map_err(|_| reject("Invalid project"))?;
    let profile = c
        .config
        .profile
        .canonicalize()
        .map_err(|_| reject("Invalid profile"))?;
    let exe = std::env::current_exe().map_err(|_| reject("Invalid installation"))?;
    if path.parent().is_none()
        || path.starts_with(&profile)
        || profile.starts_with(&path)
        || exe.starts_with(&path)
        || path.starts_with(exe.parent().unwrap())
    {
        return Err(reject("Protected directory"));
    }
    let _guard = c.coding.apply.lock().await;
    let result = (|| -> Result<()> {
        let target = profile.join("coding-projects.json");
        let mut list: Vec<PathBuf> = if target.exists() {
            serde_json::from_slice(&std::fs::read(&target)?)?
        } else {
            vec![]
        };
        if !list.contains(&path) {
            list.push(path);
            let mut temp = tempfile::NamedTempFile::new_in(&profile)?;
            serde_json::to_writer(&mut temp, &list)?;
            temp.as_file().sync_all()?;
            temp.persist(target)?;
        }
        Ok(())
    })();
    result.map_err(|_| reject("Failed to save approved project"))?;
    Ok(Json(json!({"allowed_project_roots":roots(&c)})))
}
