//! A single in-flight frame per process. Dropping an exchange drops its child too:
// unread bytes can never become the response to the next caller.
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    sync::{Mutex as AsyncMutex, Notify, Semaphore},
};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Stt,
    Vad,
    Turn,
    Tts,
    Accent,
    E5,
}
pub const VOICE: [Kind; 5] = [Kind::Stt, Kind::Vad, Kind::Turn, Kind::Accent, Kind::Tts];
impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Stt => "stt",
            Self::Vad => "vad",
            Self::Turn => "turn",
            Self::Tts => "tts",
            Self::Accent => "accent",
            Self::E5 => "e5",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Stt => "GigaAM (STT)",
            Self::Vad => "Silero VAD",
            Self::Turn => "Smart Turn",
            Self::Tts => "TeraTTSv2 (TTS)",
            Self::Accent => "RUAccent",
            Self::E5 => "Multilingual E5",
        }
    }
    fn threads(self) -> usize {
        let count = |key: &str| {
            std::env::var(key)
                .ok()
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(4)
                .clamp(1, 16)
        };
        match self {
            Self::Stt => count(
                if std::env::var("VOICE_STT_DEVICE").as_deref() == Ok("cuda") {
                    "VOICE_STT_ONNX_THREADS"
                } else {
                    "VOICE_STT_ONNX_CPU_THREADS"
                },
            ),
            Self::Tts => count("VOICE_TERATTS_THREADS"),
            Self::Vad | Self::Accent => 1,
            Self::Turn => 2,
            _ => 4,
        }
    }
}
struct WorkerProcess {
    child: Child,
    stderr: Arc<Mutex<Vec<u8>>>,
}

fn format_stderr_tail(buf: &Mutex<Vec<u8>>) -> String {
    let Ok(bytes) = buf.lock() else {
        return String::new();
    };
    let text = String::from_utf8_lossy(&bytes);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() > 300 {
        chars[chars.len() - 300..].iter().collect()
    } else {
        trimmed.to_owned()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrepPhase {
    Disabled,
    Waiting,
    Loading,
    Stopping,
    Unloading,
    Unloaded,
    Paused,
    Suspending,
    Suspended,
    Ready,
    Failed,
}

impl PrepPhase {
    fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Waiting => "waiting",
            Self::Loading => "loading",
            Self::Stopping => "stopping",
            Self::Unloading => "unloading",
            Self::Unloaded => "unloaded",
            Self::Paused => "paused",
            Self::Suspending => "suspending",
            Self::Suspended => "suspended",
            Self::Ready => "ready",
            Self::Failed => "failed",
        }
    }
}

struct PrepState {
    phase: PrepPhase,
    current: Option<&'static str>,
    completed: usize,
    total: usize,
    error: Option<String>,
    manual_unloaded: bool,
    manual_paused: bool,
    game_suspended: bool,
    ui_ready: bool,
    resume_after_game: bool,
    resume_e5: bool,
    run_id: u64,
    cancel: Option<CancellationToken>,
}

impl Default for PrepState {
    fn default() -> Self {
        Self {
            phase: PrepPhase::Waiting,
            current: None,
            completed: 0,
            total: 0,
            error: None,
            manual_unloaded: false,
            manual_paused: false,
            game_suspended: false,
            ui_ready: false,
            resume_after_game: false,
            resume_e5: false,
            run_id: 0,
            cancel: None,
        }
    }
}

#[derive(Default)]
struct State {
    manual: bool,
    game: bool,
    loaded: bool,
    cancel: CancellationToken,
    last_used: Option<Instant>,
    device: Option<String>,
    fallback_reason: Option<String>,
    load_ms: Option<u64>,
    last_error: Option<String>,
    ttl_reaped: bool,
}
#[derive(Default)]
struct Slot {
    state: Mutex<State>,
    child: AsyncMutex<Option<WorkerProcess>>,
}
pub struct Models {
    pub catalog: crate::catalog::Catalog,
    pub root: PathBuf,
    slots: [Slot; 6],
    pub(crate) input_lock: Arc<Semaphore>,
    pub(crate) input_cancel: Mutex<Option<CancellationToken>>,
    budget: Semaphore,
    limit: usize,
    transition: AsyncMutex<()>,
    seq: AtomicU64,
    exe: PathBuf,
    wake_reaper: Notify,
    stt_device: Mutex<String>,
    tts_device: Mutex<String>,
    prep: Mutex<PrepState>,
}
impl Models {
    pub fn new(profile: &std::path::Path) -> Arc<Self> {
        let root = std::env::var_os("IRIS_MODEL_DIR")
            .map(PathBuf::from)
            .or_else(|| {
                let v: Value = serde_json::from_slice(
                    &std::fs::read(profile.join("models-location.json")).ok()?,
                )
                .ok()?;
                Some(PathBuf::from(v["directory"].as_str()?)).filter(|dir| dir.is_absolute())
            })
            .unwrap_or_else(|| profile.join("models"));
        let limit = std::thread::available_parallelism()
            .map_or(2, usize::from)
            .clamp(1, 8);
        let exe = std::env::var_os("IRIS_MODEL_WORKER")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::current_exe()
                    .unwrap_or_default()
                    .with_file_name(if cfg!(windows) {
                        "iris-model.exe"
                    } else {
                        "iris-model"
                    })
            });
        Arc::new(Self {
            catalog: Default::default(),
            root,
            exe,
            limit,
            transition: AsyncMutex::new(()),
            budget: Semaphore::new(limit),
            input_lock: Arc::new(Semaphore::new(1)),
            input_cancel: Mutex::new(None),
            slots: Default::default(),
            seq: AtomicU64::new(1),
            wake_reaper: Notify::new(),
            stt_device: Mutex::new(
                std::env::var("IRIS_STT_DEVICE")
                    .or_else(|_| std::env::var("VOICE_STT_DEVICE"))
                    .unwrap_or_else(|_| "auto".into()),
            ),
            tts_device: Mutex::new(
                std::env::var("IRIS_TTS_DEVICE")
                    .or_else(|_| std::env::var("VOICE_TTS_DEVICE"))
                    .unwrap_or_else(|_| "cpu".into()),
            ),
            prep: Mutex::new(PrepState::default()),
        })
    }

    pub fn apply_device_settings(&self, settings: &Value) -> (bool, bool) {
        let update = |key: &str, device: &Mutex<String>| {
            let Some(value) = settings[key].as_str() else { return false };
            let mut current = device.lock().unwrap();
            if *current == value {
                return false;
            }
            *current = value.to_owned();
            true
        };
        (update("voice_stt_device", &self.stt_device), update("voice_tts_device", &self.tts_device))
    }

    fn idle_ttl(k: Kind) -> Option<Duration> {
        let env_secs = |key: &str, default: u64| -> Option<Duration> {
            let secs = std::env::var(key)
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(default);
            (secs > 0).then(|| Duration::from_secs(secs))
        };
        match k {
            Kind::E5 => env_secs("IRIS_E5_IDLE_SECONDS", 180),
            Kind::Tts | Kind::Accent => env_secs("IRIS_TTS_IDLE_SECONDS", 300),
            _ => None,
        }
    }

    pub(crate) fn voice_session_ended(&self) {
        self.wake_reaper.notify_one();
    }

    pub fn spawn_reaper(
        models: Arc<Self>,
        shutdown: CancellationToken,
        voice_active: Arc<AtomicBool>,
        ws_input_sessions: Arc<std::sync::atomic::AtomicUsize>,
    ) {
        tokio::spawn(async move {
            loop {
                let mut next_wait: Option<Duration> = None;
                let now = Instant::now();
                let any_voice = || voice_active.load(Ordering::Acquire)
                    || ws_input_sessions.load(Ordering::Acquire) > 0;
                for k in [Kind::E5, Kind::Tts, Kind::Accent] {
                    let Some(ttl) = Self::idle_ttl(k) else {
                        continue;
                    };
                    let slot = &models.slots[k as usize];
                    let (last_used, manual, game) = {
                        let s = slot.state.lock().unwrap();
                        (s.last_used, s.manual, s.game)
                    };
                    if manual || game {
                        continue;
                    }
                    let Some(last) = last_used else {
                        continue;
                    };
                    // Both native and WebSocket sessions wake us on exit.
                    let in_use = || matches!(k, Kind::Tts | Kind::Accent) && any_voice();
                    if in_use() {
                        continue;
                    }
                    let elapsed = now.saturating_duration_since(last);
                    if elapsed >= ttl {
                        if let Ok(mut guard) = slot.child.try_lock() {
                            // A request may have completed after the initial snapshot.
                            // Check again while holding the same child lock it uses.
                            let still_idle = {
                                let s = slot.state.lock().unwrap();
                                !s.manual && !s.game && !in_use()
                                    && s.last_used.is_some_and(|last| last.elapsed() >= ttl)
                            };
                            if !still_idle {
                                next_wait = Some(next_wait.map_or(ttl, |w| w.min(ttl)));
                                continue;
                            }
                            if let Some(mut w) = guard.take() {
                                let _ = w.child.kill().await;
                                let mut s = slot.state.lock().unwrap();
                                s.loaded = false;
                                s.last_used = None;
                                s.device = None;
                                s.fallback_reason = None;
                                s.ttl_reaped = true;
                            }
                        } else {
                            // Busy right now; recheck after a full TTL.
                            next_wait = Some(next_wait.map_or(ttl, |w| w.min(ttl)));
                        }
                    } else {
                        let rem = ttl - elapsed;
                        next_wait = Some(next_wait.map_or(rem, |w| w.min(rem)));
                    }
                }
                tokio::select! {
                    _ = shutdown.cancelled() => break,
                    _ = models.wake_reaper.notified() => {}
                    _ = async {
                        match next_wait {
                            Some(d) => tokio::time::sleep(d).await,
                            None => std::future::pending::<()>().await,
                        }
                    } => {}
                }
            }
        });
    }
    pub(crate) fn epoch(&self, k: Kind) -> Result<CancellationToken> {
        let state = self.slots[k as usize].state.lock().unwrap();
        ensure!(
            !state.game && !state.manual && !state.cancel.is_cancelled(),
            "model suspended"
        );
        Ok(state.cancel.clone())
    }
    fn spawn(&self, k: Kind, n: usize) -> Result<WorkerProcess> {
        let mut cmd = Command::new(&self.exe);
        #[cfg(windows)]
        cmd.creation_flags(0x08000000);
        let stt_dev = self.stt_device.lock().map(|g| g.clone()).unwrap_or_else(|_| "auto".into());
        let tts_dev = self.tts_device.lock().map(|g| g.clone()).unwrap_or_else(|_| "cpu".into());
        use std::process::Stdio;
        let mut child = cmd
            .arg(k.name())
            .arg(&self.root)
            .arg(n.to_string())
            .env("OMP_NUM_THREADS", n.to_string())
            .env("RAYON_NUM_THREADS", "1")
            .env("IRIS_STT_DEVICE", &stt_dev)
            .env("VOICE_STT_DEVICE", &stt_dev)
            .env("IRIS_TTS_DEVICE", &tts_dev)
            .env("VOICE_TTS_DEVICE", &tts_dev)
            .env_remove("DEEPSEEK_API_KEY")
            .env_remove("TAVILY_API_KEY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        #[cfg(windows)]
        if let Some(pid) = child.id() {
            assign_to_kill_job(pid);
        }
        let stderr = Arc::new(Mutex::new(Vec::new()));
        if let Some(mut err_pipe) = child.stderr.take() {
            let sink = stderr.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                while let Ok(n) = err_pipe.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    if let Ok(mut guard) = sink.lock() {
                        const CAP: usize = 4096;
                        if guard.len() + n > CAP {
                            let drop_len = (guard.len() + n) - CAP;
                            if drop_len >= guard.len() {
                                guard.clear();
                            } else {
                                guard.drain(..drop_len);
                            }
                        }
                        let take = n.min(CAP);
                        guard.extend_from_slice(&buf[n - take..n]);
                    }
                }
            });
        }
        Ok(WorkerProcess { child, stderr })
    }
    pub async fn request(&self, k: Kind, meta: Value, data: &[u8]) -> Result<(Value, Vec<u8>)> {
        ensure!(meta["stream"] != true, "use streaming API");
        self.exchange_with_cancel(k, meta, data, None, |_| Ok(())).await
    }
    pub async fn request_with_cancel(
        &self,
        k: Kind,
        meta: Value,
        data: &[u8],
        extra_cancel: &CancellationToken,
    ) -> Result<(Value, Vec<u8>)> {
        ensure!(meta["stream"] != true, "use streaming API");
        self.exchange_with_cancel(k, meta, data, Some(extra_cancel), |_| Ok(()))
            .await
    }
    pub(crate) async fn exchange(
        &self,
        k: Kind,
        meta: Value,
        data: &[u8],
        emit: impl FnMut(Vec<u8>) -> Result<()> + Send,
    ) -> Result<(Value, Vec<u8>)> {
        self.exchange_with_cancel(k, meta, data, None, emit).await
    }
    pub(crate) async fn exchange_with_cancel(
        &self,
        k: Kind,
        mut meta: Value,
        data: &[u8],
        extra_cancel: Option<&CancellationToken>,
        mut emit: impl FnMut(Vec<u8>) -> Result<()> + Send,
    ) -> Result<(Value, Vec<u8>)> {
        ensure!(meta.is_object());
        let slot = &self.slots[k as usize];
        let cancel = {
            let s = slot.state.lock().unwrap();
            ensure!(!s.manual && !s.game, "model suspended");
            s.cancel.clone()
        };
        let is_cancelled = || cancel.is_cancelled() || extra_cancel.is_some_and(CancellationToken::is_cancelled);
        let wait_extra = async {
            match extra_cancel {
                Some(t) => t.cancelled().await,
                None => std::future::pending::<()>().await,
            }
        };
        let n = k.threads().min(self.limit);
        let id = self.seq.fetch_add(1, Ordering::Relaxed);
        meta["id"] = json!(id);
        // Avoid compiling the full user dictionary into a regex for each short TTS segment.
        if k == Kind::Accent && meta["pronunciations"].is_object() {
            let text = meta["text"].as_str().unwrap_or_default().to_lowercase();
            if let Some(entries) = meta["pronunciations"].as_object_mut() {
                entries.retain(|name, _| text.contains(&name.to_lowercase()));
            }
        }
        let header = serde_json::to_vec(&meta)?;
        ensure!(header.len() <= 65536 && data.len() <= 16 << 20);
        let mut guard = tokio::select! {
            g = slot.child.lock() => g,
            _ = cancel.cancelled() => anyhow::bail!("cancelled"),
            _ = wait_extra => anyhow::bail!("cancelled"),
        };
        let wait_extra = async {
            match extra_cancel {
                Some(t) => t.cancelled().await,
                None => std::future::pending::<()>().await,
            }
        };
        let _permit = tokio::select! {
            p = self.budget.acquire_many(n as u32) => p?,
            _ = cancel.cancelled() => anyhow::bail!("cancelled"),
            _ = wait_extra => anyhow::bail!("cancelled"),
        };
        ensure!(!is_cancelled(), "cancelled");
        let mut freshly_spawned = false;
        let spawn_started = Instant::now();
        let mut worker = match guard.take() {
            Some(mut w) if w.child.id().is_some() => {
                if w.child.try_wait()?.is_none() {
                    w
                } else {
                    freshly_spawned = true;
                    self.spawn(k, n)?
                }
            }
            _ => {
                freshly_spawned = true;
                self.spawn(k, n)?
            }
        };
        let exchange = async {
            let input = worker.child.stdin.as_mut().unwrap();
            input.write_u32_le(header.len() as u32).await?;
            input.write_u32_le(data.len() as u32).await?;
            input.write_all(&header).await?;
            input.write_all(data).await?;
            input.flush().await?;
            let out = worker.child.stdout.as_mut().unwrap();
            loop {
                let h = out.read_u32_le().await? as usize;
                let b = out.read_u32_le().await? as usize;
                ensure!(h <= 65536 && b <= 32 << 20, "invalid frame");
                let mut m = vec![0; h];
                out.read_exact(&mut m).await?;
                let response: Value = serde_json::from_slice(&m)?;
                ensure!(response["id"] == id, "stale worker response");
                let mut audio = vec![0; b];
                out.read_exact(&mut audio).await?;
                ensure!(!is_cancelled(), "cancelled");
                if response["more"] != true {
                    break Ok::<_, anyhow::Error>((response, audio));
                }
                ensure!(k == Kind::Tts && meta["stream"] == true);
                emit(audio)?;
            }
        };
        let timeout = match k {
            Kind::Turn if meta["op"] != "load" => {
                if freshly_spawned {
                    Duration::from_secs(15)
                } else {
                    Duration::from_millis(1500)
                }
            }
            Kind::Vad | Kind::Turn => Duration::from_secs(20),
            _ if freshly_spawned => Duration::from_secs(120),
            _ => Duration::from_secs(45),
        };
        let wait_extra = async {
            match extra_cancel {
                Some(t) => t.cancelled().await,
                None => std::future::pending::<()>().await,
            }
        };
        let result = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(anyhow::anyhow!("cancelled")),
            _ = wait_extra => Err(anyhow::anyhow!("cancelled")),
            _ = tokio::time::sleep(timeout) => Err(anyhow::anyhow!("model timeout ({}s)", timeout.as_secs())),
            r = exchange => r,
        };
        if result.is_err() || is_cancelled() {
            {
                let mut s = slot.state.lock().unwrap();
                s.loaded = false;
                s.last_used = None;
                s.device = None;
                s.fallback_reason = None;
            }
            let _ = worker.child.kill().await;
            if is_cancelled() {
                anyhow::bail!("cancelled");
            }
            // Brief yield so stderr drain task collects the worker's final error line.
            tokio::time::sleep(Duration::from_millis(30)).await;
            let raw_err = result.unwrap_err().to_string();
            let stderr_tail = format_stderr_tail(&worker.stderr);
            let msg = if stderr_tail.is_empty() {
                format!("{}: {raw_err}", k.label())
            } else {
                format!("{}: {stderr_tail}", k.label())
            };
            let mut s = slot.state.lock().unwrap();
            s.last_error = Some(msg.clone());
            anyhow::bail!("{msg}");
        }
        *guard = Some(worker);
        let (response, audio) = result?;
        if let Some(err) = response["error"].as_str() {
            let msg = format!("{}: {err}", k.label());
            let mut s = slot.state.lock().unwrap();
            s.last_error = Some(msg.clone());
            anyhow::bail!("{msg}");
        }
        {
            let mut s = slot.state.lock().unwrap();
            s.loaded = true;
            s.last_used = Some(Instant::now());
            s.last_error = None;
            s.ttl_reaped = false;
            if freshly_spawned {
                s.load_ms = Some(spawn_started.elapsed().as_millis() as u64);
            }
            if let Some(dev) = response["device"].as_str() {
                s.device = Some(dev.to_owned());
            } else if response["cuda"] == true {
                s.device = Some("cuda".to_owned());
            }
            if response.get("fallback_reason").is_some() {
                s.fallback_reason = response["fallback_reason"].as_str().map(str::to_owned);
            }
        }
        if Self::idle_ttl(k).is_some() {
            self.wake_reaper.notify_one();
        }
        Ok((response, audio))
    }
    pub async fn stop(&self, k: Kind, manual: bool) {
        let slot = &self.slots[k as usize];
        {
            let mut s = slot.state.lock().unwrap();
            s.manual |= manual;
            s.cancel.cancel();
        }
        let mut guard = slot.child.lock().await;
        if let Some(mut w) = guard.take() {
            let _ = w.child.kill().await;
        }
        {
            let mut s = slot.state.lock().unwrap();
            s.cancel = CancellationToken::new();
            s.loaded = false;
            s.last_used = None;
            s.device = None;
            s.fallback_reason = None;
            s.last_error = None;
            s.ttl_reaped = false;
        }
    }
    pub fn restore(&self, k: Kind) {
        let mut s = self.slots[k as usize].state.lock().unwrap();
        s.manual = false;
        s.last_error = None;
        s.ttl_reaped = false;
    }
    // Called before serving requests or starting background jobs. The shell
    // passes the current game profile to every new core generation.
    pub(crate) fn initialize(self: &Arc<Self>, settings: &Value, initial: Option<&str>, safe: bool) {
        let mut p = self.prep.lock().unwrap();
        if safe {
            p.phase = PrepPhase::Disabled;
            return;
        }
        for kind in VOICE.into_iter().chain([Kind::E5]) {
            self.slots[kind as usize].state.lock().unwrap().game = Self::paused_by(initial, kind);
        }
        p.game_suspended = Self::paused_by(initial, Kind::Stt);
        if p.game_suspended {
            p.phase = PrepPhase::Suspended;
        } else if settings["voice_preparation_mode"] == "startup" {
            self.start_locked(&mut p, settings);
        }
    }

    fn paused_by(profile: Option<&str>, kind: Kind) -> bool {
        match profile {
            Some("all") => true,
            Some("voice") => kind != Kind::E5,
            Some("tts") => matches!(kind, Kind::Tts | Kind::Accent),
            _ => false,
        }
    }

    pub async fn unload_voice(self: &Arc<Self>, settings: &Value) -> Value {
        let _transition = self.transition.lock().await;
        let cancel = {
            let mut p = self.prep.lock().unwrap();
            if p.phase == PrepPhase::Disabled {
                return self.snapshot_locked(&p, settings);
            }
            p.phase = PrepPhase::Unloading;
            p.current = None;
            p.resume_after_game = false;
            p.run_id = p.run_id.wrapping_add(1);
            p.cancel.take()
        };
        if let Some(token) = cancel {
            token.cancel();
        }
        for k in VOICE {
            self.stop(k, true).await;
        }
        let total = self.count_steps(settings);
        let mut p = self.prep.lock().unwrap();
        p.manual_unloaded = true;
        p.manual_paused = false;
        p.completed = 0;
        p.total = total;
        p.error = None;
        p.current = None;
        p.phase = if p.game_suspended {
            PrepPhase::Suspended
        } else {
            PrepPhase::Unloaded
        };
        self.snapshot_locked(&p, settings)
    }
    pub async fn game(self: &Arc<Self>, profile: Option<&str>, settings: &Value) {
        let _transition = self.transition.lock().await;
        let suspend_voice = Self::paused_by(profile, Kind::Stt);
        let mut stop = Vec::new();
        let resume_e5;
        let voice_changed;
        {
            let mut p = self.prep.lock().unwrap();
            if p.phase == PrepPhase::Disabled {
                return;
            }
            let tts_was_paused = self.slots[Kind::Tts as usize].state.lock().unwrap().game;
            let tts_changed = tts_was_paused != Self::paused_by(profile, Kind::Tts);
            voice_changed = p.game_suspended != suspend_voice || tts_changed;
            // Publish all gates before waiting for a worker to stop. A racing
            // request cannot reopen another slot while its siblings shut down.
            let mut held_voice = false;
            for k in VOICE.into_iter().chain([Kind::E5]) {
                let mut s = self.slots[k as usize].state.lock().unwrap();
                let paused = Self::paused_by(profile, k);
                if paused && !s.game {
                    if k == Kind::E5 {
                        p.resume_e5 |= s.loaded;
                    } else {
                        held_voice |= s.loaded;
                    }
                    stop.push(k);
                }
                s.game = paused;
            }
            resume_e5 = !Self::paused_by(profile, Kind::E5) && std::mem::take(&mut p.resume_e5);
            if voice_changed {
                if !p.manual_unloaded && !p.manual_paused {
                    p.resume_after_game |= held_voice || matches!(p.phase, PrepPhase::Loading | PrepPhase::Ready);
                }
                // A TTS-only transition must not let an old warm-up mark
                // the new profile ready (or failed) with stale settings.
                if suspend_voice || (tts_changed && p.phase == PrepPhase::Loading) {
                    p.run_id = p.run_id.wrapping_add(1);
                    if let Some(token) = p.cancel.take() {
                        token.cancel();
                    }
                    p.current = None;
                    p.completed = 0;
                    p.error = None;
                    p.phase = if suspend_voice { PrepPhase::Suspending } else { PrepPhase::Waiting };
                }
                p.game_suspended = suspend_voice;
            }
        }
        for kind in stop {
            self.stop(kind, false).await;
        }
        if voice_changed {
            let mut p = self.prep.lock().unwrap();
            if suspend_voice {
                p.phase = PrepPhase::Suspended;
            } else if p.manual_unloaded {
                p.phase = PrepPhase::Unloaded;
            } else if p.manual_paused {
                p.phase = PrepPhase::Paused;
            } else {
                if matches!(p.phase, PrepPhase::Suspended | PrepPhase::Suspending) {
                    p.phase = PrepPhase::Waiting;
                }
                if p.resume_after_game || (p.phase == PrepPhase::Waiting && Self::auto_ready(&p, settings)) {
                    self.start_locked(&mut p, settings);
                }
            }
        }
        if resume_e5 {
            let models = self.clone();
            tokio::spawn(async move {
                // Memory search can still fall back to text if E5 is unavailable.
                let _ = models.warm(Kind::E5).await;
            });
        }
    }
    pub async fn close(&self) {
        self.catalog.close();
        self.budget.close();
        let cancel = self.prep.lock().unwrap().cancel.take();
        if let Some(token) = cancel {
            token.cancel();
        }
        for k in VOICE.into_iter().chain([Kind::E5]) {
            self.stop(k, true).await
        }
    }
    pub fn status(&self, k: Kind) -> Value {
        let slot = &self.slots[k as usize];
        let mut s = slot.state.lock().unwrap();
        let status = if s.manual || s.game {
            "suspended"
        } else if let Ok(mut g) = slot.child.try_lock() {
            if s.loaded && g.as_mut().is_some_and(|w| matches!(w.child.try_wait(), Ok(None))) {
                "ready"
            } else {
                // A cancelled future or a crashed worker can drop the child
                // without passing through the ordinary stop path.
                s.loaded = false;
                s.last_used = None;
                s.device = None;
                s.fallback_reason = None;
                "unloaded"
            }
        } else {
            "busy"
        };
        json!({
            "id": k.name(),
            "status": status,
            "loaded": s.loaded,
            "game": s.game,
            "manual": s.manual,
            "device": s.device,
            "fallback_reason": s.fallback_reason,
            "load_ms": s.load_ms,
            "error": s.last_error,
            "ttl_reaped": s.ttl_reaped,
        })
    }
    pub async fn warm(&self, k: Kind) -> Result<()> {
        self.warm_with_cancel(k, None).await
    }
    pub async fn warm_with_cancel(
        &self,
        k: Kind,
        extra_cancel: Option<&CancellationToken>,
    ) -> Result<()> {
        if self.is_loaded_ready(k) {
            return Ok(());
        }
        match extra_cancel {
            Some(t) => self.request_with_cancel(k, json!({"op":"load"}), &[], t).await?,
            None => self.request(k, json!({"op":"load"}), &[]).await?,
        };
        let (meta, n) = match k {
            Kind::Stt => (json!({}), 16000),
            Kind::Vad => return Ok(()), // a warm-up frame would advance the live recurrent state
            Kind::Turn => (json!({}), 0),
            Kind::Accent => (json!({"text":"Привет."}), 0),
            Kind::Tts => (json!({"model_text":"<ru>Прив+ет.</ru>"}), 0),
            Kind::E5 => (json!({"op":"query","text":"тест"}), 0),
        };
        let payload = vec![0; n];
        match extra_cancel {
            Some(t) => self.request_with_cancel(k, meta, &payload, t).await?,
            None => self.request(k, meta, &payload).await?,
        };
        Ok(())
    }
    pub fn wanted(&self, k: Kind, settings: &Value) -> bool {
        match k {
            Kind::Tts | Kind::Accent => settings["voice_tts_enabled"] == true,
            Kind::Vad => std::env::var("VOICE_VAD_PROVIDER").as_deref() != Ok("energy"),
            _ => true,
        }
    }
    fn count_steps(&self, settings: &Value) -> usize {
        let mut n = 2; // stt + smart_turn
        if self.wanted(Kind::Vad, settings) {
            n += 1;
        }
        if settings["voice_tts_enabled"] == true && !self.slots[Kind::Tts as usize].state.lock().unwrap().game {
            n += 1; // tts (accent + tts)
        }
        n
    }
    fn snapshot_locked(&self, p: &PrepState, settings: &Value) -> Value {
        let total = self.count_steps(settings);
        let completed = p.completed.min(total);
        json!({
            "phase": p.phase.as_str(),
            "mode": settings["voice_preparation_mode"],
            "current": p.current,
            "completed": completed,
            "total": total,
            "suspended": p.game_suspended,
            "error": p.error,
        })
    }
    pub fn readiness_slot(&self, k: Kind, settings: &Value) -> (&'static str, Option<String>) {
        let st = self.status(k);
        let raw = st["status"].as_str().unwrap_or("unloaded");
        let loaded = st["loaded"] == true;
        let err = st["error"].as_str().map(str::to_owned);
        let game = st["game"] == true;
        let manual = st["manual"] == true;
        let ttl_reaped = st["ttl_reaped"] == true;

        if matches!(k, Kind::Tts | Kind::Accent) && settings["voice_tts_enabled"] != true {
            return ("disabled", None);
        }
        if k == Kind::Vad && !self.wanted(Kind::Vad, settings) {
            return ("fallback", None);
        }
        if raw == "ready" {
            return ("ready", None);
        }
        if k == Kind::Vad && err.is_some() {
            return ("fallback", err);
        }
        if k == Kind::Turn && err.is_some() {
            return ("fallback", err);
        }
        if err.is_some() {
            return ("failed", err);
        }
        if raw == "busy" {
            return (if loaded { "ready" } else { "loading" }, None);
        }
        if game || manual {
            return ("deferred", None);
        }
        if matches!(k, Kind::Tts | Kind::Accent) && ttl_reaped {
            return ("ready", None);
        }
        let prep = self.prep.lock().unwrap();
        let (prep_phase, prep_current) = (prep.phase, prep.current);
        if prep_phase == PrepPhase::Loading
            && match k {
                Kind::Vad => prep_current == Some("vad"),
                Kind::Stt => prep_current == Some("stt"),
                Kind::Turn => prep_current == Some("smart_turn"),
                Kind::Tts | Kind::Accent => prep_current == Some("tts"),
                Kind::E5 => false,
            }
        {
            return ("loading", None);
        }
        ("deferred", None)
    }
    fn auto_ready(p: &PrepState, settings: &Value) -> bool {
        match settings["voice_preparation_mode"].as_str().unwrap_or("background") {
            "startup" => true,
            "background" => p.ui_ready,
            _ => false,
        }
    }

    fn start_locked(self: &Arc<Self>, p: &mut PrepState, settings: &Value) {
        if matches!(p.phase, PrepPhase::Loading | PrepPhase::Unloading | PrepPhase::Disabled) {
            return;
        }
        p.manual_unloaded = false;
        p.manual_paused = false;
        p.resume_after_game = p.game_suspended;
        if p.game_suspended {
            return;
        }
        for k in VOICE {
            self.restore(k);
        }
        p.error = None;
        p.current = None;
        p.total = self.count_steps(settings);
        p.run_id = p.run_id.wrapping_add(1);
        if self.all_wanted_ready(settings) {
            p.phase = PrepPhase::Ready;
            p.completed = p.total;
            return;
        }
        let run_id = p.run_id;
        let token = CancellationToken::new();
        p.cancel = Some(token.clone());
        p.phase = PrepPhase::Loading;
        p.completed = 0;
        let models = self.clone();
        let settings = settings.clone();
        tokio::spawn(async move {
            models.run_preparation(run_id, token, settings).await;
        });
    }

    pub fn prepare_action(self: &Arc<Self>, action: &str, settings: &Value) -> Result<Value> {
        let mut p = self.prep.lock().unwrap();
        match action {
            "start" => self.start_locked(&mut p, settings),
            "interface" | "dialog" => {
                p.ui_ready = true;
                let dialog = action == "dialog" && settings["voice_preparation_mode"] == "dialog";
                if (p.phase == PrepPhase::Waiting || p.game_suspended)
                    && !p.manual_unloaded && !p.manual_paused
                    && (dialog || Self::auto_ready(&p, settings))
                {
                    self.start_locked(&mut p, settings);
                }
            }
            "stop" => {
                if p.game_suspended || matches!(p.phase, PrepPhase::Loading | PrepPhase::Stopping) {
                    p.manual_paused = true;
                    p.resume_after_game = false;
                    if !p.game_suspended {
                        p.phase = PrepPhase::Stopping;
                    }
                    if let Some(token) = p.cancel.take() {
                        token.cancel();
                    }
                }
            }
            _ => anyhow::bail!("Unknown voice action"),
        }
        Ok(self.snapshot_locked(&p, settings))
    }
    fn is_loaded_ready(&self, k: Kind) -> bool {
        let slot = &self.slots[k as usize];
        let s = slot.state.lock().unwrap();
        if !s.loaded || s.manual || s.game {
            return false;
        }
        match slot.child.try_lock() {
            Ok(mut guard) => guard.as_mut().is_some_and(|w| matches!(w.child.try_wait(), Ok(None))),
            // An in-flight request holds the child lock. A loaded worker is ready.
            Err(_) => true,
        }
    }
    pub fn on_settings_changed(self: &Arc<Self>, settings: &Value) {
        let mut p = self.prep.lock().unwrap();
        if p.manual_unloaded || p.manual_paused || p.game_suspended
            || matches!(p.phase, PrepPhase::Disabled | PrepPhase::Unloading)
        {
            return;
        }
        let was_loading = p.phase == PrepPhase::Loading;
        if was_loading {
            if let Some(token) = p.cancel.take() {
                token.cancel();
            }
            p.phase = PrepPhase::Waiting;
        } else if p.phase == PrepPhase::Ready && !self.all_wanted_ready(settings) {
            p.phase = PrepPhase::Waiting;
        } else if p.phase == PrepPhase::Failed && settings["voice_tts_enabled"] != true
            && self.is_loaded_ready(Kind::Stt)
        {
            p.phase = PrepPhase::Ready;
            p.error = None;
        }
        if p.phase == PrepPhase::Waiting && (was_loading || Self::auto_ready(&p, settings)) {
            self.start_locked(&mut p, settings);
        }
    }
    fn all_wanted_ready(&self, settings: &Value) -> bool {
        let stt_ok = self.is_loaded_ready(Kind::Stt);
        let vad_ok = !self.wanted(Kind::Vad, settings) || self.is_loaded_ready(Kind::Vad);
        let turn_ok = self.is_loaded_ready(Kind::Turn);
        let tts_ok = settings["voice_tts_enabled"] != true
            || self.slots[Kind::Tts as usize].state.lock().unwrap().game
            || (self.is_loaded_ready(Kind::Tts) && self.is_loaded_ready(Kind::Accent));
        stt_ok && vad_ok && turn_ok && tts_ok
    }
    async fn run_preparation(self: Arc<Self>, run_id: u64, token: CancellationToken, settings: Value) {
        let mut completed = 0usize;
        let mut stt_err: Option<String> = None;
        let mut tts_err: Option<String> = None;

        let step = |name: &'static str, completed: usize| {
            let mut p = self.prep.lock().unwrap();
            if p.run_id != run_id || token.is_cancelled() {
                return false;
            }
            p.current = Some(name);
            p.completed = completed;
            true
        };

        // 1. Silero VAD (optional: falls back to energy VAD on failure)
        if self.wanted(Kind::Vad, &settings) && step("vad", completed) {
            if let Err(err) = self.warm_with_cancel(Kind::Vad, Some(&token)).await {
                if !token.is_cancelled() {
                    let msg = err.to_string();
                    self.slots[Kind::Vad as usize].state.lock().unwrap().last_error = Some(msg);
                }
            }
            completed += 1;
        }

        // 2. GigaAM STT (required)
        if step("stt", completed) {
            match self.warm_with_cancel(Kind::Stt, Some(&token)).await {
                Ok(()) => completed += 1,
                Err(err) => {
                    if !token.is_cancelled() {
                        stt_err = Some(format!("Распознавание речи: {err}"));
                    }
                }
            }
        }

        // 3. Smart Turn (optional: falls back to silence endpointing on failure)
        if stt_err.is_none() && step("smart_turn", completed) {
            if let Err(err) = self.warm_with_cancel(Kind::Turn, Some(&token)).await {
                if !token.is_cancelled() {
                    let msg = err.to_string();
                    self.slots[Kind::Turn as usize].state.lock().unwrap().last_error = Some(msg);
                }
            }
            completed += 1;
        }

        // 4. RUAccent + TeraTTSv2 (optional for speech recognition; only when enabled and not game-paused)
        let tts_wanted = settings["voice_tts_enabled"] == true
            && !self.slots[Kind::Tts as usize].state.lock().unwrap().game;
        if stt_err.is_none() && tts_wanted && step("tts", completed) {
            if let Err(err) = self.warm_with_cancel(Kind::Accent, Some(&token)).await {
                if !token.is_cancelled() {
                    let msg = err.to_string();
                    self.slots[Kind::Tts as usize].state.lock().unwrap().last_error = Some(msg.clone());
                    tts_err = Some(format!("Озвучивание: {msg}"));
                }
            } else if !token.is_cancelled() {
                if let Err(err) = self.warm_with_cancel(Kind::Tts, Some(&token)).await {
                    if !token.is_cancelled() {
                        tts_err = Some(format!("Озвучивание: {err}"));
                    }
                }
            }
            completed += 1;
        }

        let mut p = self.prep.lock().unwrap();
        if p.run_id != run_id {
            return;
        }
        p.cancel = None;
        p.current = None;
        p.completed = completed;
        p.total = self.count_steps(&settings);
        if token.is_cancelled() {
            if p.game_suspended {
                p.phase = PrepPhase::Suspended;
            } else if p.manual_unloaded {
                p.phase = PrepPhase::Unloaded;
            } else {
                p.phase = PrepPhase::Paused;
            }
            return;
        }
        if let Some(err) = stt_err {
            p.phase = PrepPhase::Failed;
            p.error = Some(err);
        } else if let Some(err) = tts_err {
            p.phase = PrepPhase::Failed;
            p.error = Some(err);
        } else {
            p.phase = PrepPhase::Ready;
            p.error = None;
        }
    }
    pub fn preparation(&self, settings: &Value) -> Value {
        let p = self.prep.lock().unwrap();
        self.snapshot_locked(&p, settings)
    }
    pub fn list(&self) -> Value {
        Value::Array(
            VOICE
                .into_iter()
                .chain([Kind::E5])
                .map(|k| self.status(k))
                .collect(),
        )
    }
}

#[cfg(windows)]
fn assign_to_kill_job(pid: u32) {
    use std::sync::OnceLock;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};

    struct Job(isize);
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    static JOB: OnceLock<Option<Job>> = OnceLock::new();
    let job = JOB.get_or_init(|| unsafe {
        let h = CreateJobObjectW(None, None).ok()?;
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let _ = SetInformationJobObject(
            h,
            JobObjectExtendedLimitInformation,
            (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        Some(Job(h.0 as isize))
    });
    let Some(job) = job else {
        return;
    };
    unsafe {
        if let Ok(proc_h) = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid) {
            let _ = AssignProcessToJobObject(HANDLE(job.0 as *mut _), proc_h);
            let _ = CloseHandle(proc_h);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_process_clears_stale_loaded_state() {
        let tmp = tempfile::tempdir().unwrap();
        let models = Models::new(tmp.path());
        let slot = &models.slots[Kind::Stt as usize];
        {
            let mut state = slot.state.lock().unwrap();
            state.loaded = true;
            state.device = Some("cpu".into());
            state.last_used = Some(Instant::now());
        }
        let status = models.status(Kind::Stt);
        assert_eq!(status["status"], "unloaded");
        assert_eq!(status["loaded"], false);
        assert!(status["device"].is_null());
        assert!(slot.state.lock().unwrap().last_used.is_none());
    }

    #[test]
    fn identical_device_settings_do_not_restart_workers() {
        let tmp = tempfile::tempdir().unwrap();
        let models = Models::new(tmp.path());
        let settings = json!({"voice_stt_device":"cpu","voice_tts_device":"cpu"});
        models.apply_device_settings(&settings);
        assert_eq!(models.apply_device_settings(&settings), (false, false));
        assert_eq!(
            models.apply_device_settings(&json!({"voice_stt_device":"cuda","voice_tts_device":"cpu"})),
            (true, false)
        );
        assert_eq!(models.apply_device_settings(&json!({})), (false, false));
    }

    #[tokio::test]
    async fn automatic_preparation_obeys_launch_mode_and_safe_mode() {
        let tmp = tempfile::tempdir().unwrap();
        for mode in ["startup", "background", "dialog", "ask"] {
            let settings = json!({"voice_preparation_mode":mode});
            let models = Models::new(tmp.path());
            models.initialize(&settings, None, false);
            let phase = || models.preparation(&settings)["phase"].clone();
            assert_eq!(phase(), if mode == "startup" { "loading" } else { "waiting" });
            models.prepare_action("interface", &settings).unwrap();
            assert_eq!(phase(), if matches!(mode, "startup" | "background") { "loading" } else { "waiting" });
            models.prepare_action("dialog", &settings).unwrap();
            assert_eq!(phase(), if mode == "ask" { "waiting" } else { "loading" });
            assert_eq!(models.prep.lock().unwrap().run_id, u64::from(mode != "ask"));
            let safe = Models::new(tmp.path());
            safe.initialize(&settings, None, true);
            assert_eq!(safe.prepare_action("start", &settings).unwrap()["phase"], "disabled");
        }
    }

    #[tokio::test]
    async fn core_restart_in_game_defers_autoload_and_ignores_duplicate_updates() {
        let tmp = tempfile::tempdir().unwrap();
        for mode in ["startup", "background", "dialog"] {
            let settings = json!({"voice_preparation_mode": mode, "voice_tts_enabled":true});
            let models = Models::new(tmp.path());
            models.initialize(&settings, Some("all"), false);
            assert_eq!(models.status(Kind::E5)["game"], true);
            if mode != "startup" {
                let action = if mode == "dialog" { "dialog" } else { "interface" };
                models.prepare_action(action, &settings).unwrap();
            }
            models.game(Some("all"), &settings).await;
            assert_eq!(models.preparation(&settings)["phase"], "suspended");
            assert_eq!(models.status(Kind::Stt)["game"], true);
            models.game(None, &settings).await;
            assert_eq!(models.preparation(&settings)["phase"], "loading");
            assert_eq!(models.status(Kind::Stt)["game"], false);
            let id = models.prep.lock().unwrap().run_id;
            models.game(None, &settings).await;
            assert_eq!(models.prep.lock().unwrap().run_id, id);
        }
    }

    #[tokio::test]
    async fn manual_pause_is_preserved_until_explicit_reload() {
        let tmp = tempfile::tempdir().unwrap();
        let models = Models::new(tmp.path());
        let settings = json!({"voice_preparation_mode":"startup"});
        models.initialize(&settings, None, false);
        models.prepare_action("stop", &settings).unwrap();
        models.game(Some("voice"), &settings).await;
        models.prepare_action("interface", &settings).unwrap();
        models.game(None, &settings).await;
        assert_eq!(models.preparation(&settings)["phase"], "paused");
        assert_eq!(models.prepare_action("start", &settings).unwrap()["phase"], "loading");
        models.unload_voice(&settings).await;
        models.game(Some("voice"), &settings).await;
        assert_eq!(models.prepare_action("start", &settings).unwrap()["phase"], "suspended");
        models.game(None, &settings).await;
        assert_eq!(models.preparation(&settings)["phase"], "loading");
        assert_eq!(models.status(Kind::Stt)["manual"], false);
    }

    #[tokio::test]
    async fn changed_stt_moves_ready_preparation_to_waiting_in_ask_mode() {
        let tmp = tempfile::tempdir().unwrap();
        let models = Models::new(tmp.path());
        {
            let mut prep = models.prep.lock().unwrap();
            prep.phase = PrepPhase::Ready;
            prep.ui_ready = true;
        }
        let settings = json!({"voice_tts_enabled":false,"voice_preparation_mode":"ask"});
        models.on_settings_changed(&settings);
        assert_eq!(models.preparation(&settings)["phase"], "waiting");
    }

    #[tokio::test]
    async fn switching_full_game_profile_to_tts_releases_voice_suspension() {
        let tmp = tempfile::tempdir().unwrap();
        let models = Models::new(tmp.path());
        let settings = json!({"voice_tts_enabled":true,"voice_preparation_mode":"ask"});
        models.prep.lock().unwrap().phase = PrepPhase::Ready;
        models.game(Some("all"), &settings).await;
        assert!(models.prep.lock().unwrap().resume_after_game);
        models.game(Some("voice"), &settings).await;
        assert!(models.prep.lock().unwrap().resume_after_game);
        models.game(Some("tts"), &settings).await;
        assert!(!models.prep.lock().unwrap().game_suspended);
        assert_eq!(models.prep.lock().unwrap().phase, PrepPhase::Loading);
        assert!(!models.slots[Kind::Stt as usize].state.lock().unwrap().game);
        assert!(models.slots[Kind::Tts as usize].state.lock().unwrap().game);
        assert!(!models.slots[Kind::E5 as usize].state.lock().unwrap().game);
        let first = models.prep.lock().unwrap().run_id;
        models.game(None, &settings).await;
        assert_eq!(models.prep.lock().unwrap().phase, PrepPhase::Loading);
        assert!(models.prep.lock().unwrap().run_id > first);
    }

    #[test]
    fn cold_start_preparation_is_waiting_and_readiness_never_exposes_raw_states() {
        let tmp = tempfile::tempdir().unwrap();
        let models = Models::new(tmp.path());
        let settings = json!({
            "voice_tts_enabled": true,
            "voice_preparation_mode": "background"
        });
        let prep = models.preparation(&settings);
        assert_eq!(prep["phase"], "waiting");
        assert_eq!(prep["total"], 4);

        for k in [Kind::Stt, Kind::Vad, Kind::Turn, Kind::Tts] {
            let (state, err) = models.readiness_slot(k, &settings);
            assert!(
                matches!(state, "ready" | "loading" | "failed" | "disabled" | "deferred" | "fallback"),
                "unexpected readiness state for {}: {}",
                k.name(),
                state
            );
            assert!(err.is_none());
        }

        let settings_no_tts = json!({
            "voice_tts_enabled": false,
            "voice_preparation_mode": "ask"
        });
        assert_eq!(models.preparation(&settings_no_tts)["total"], 3);
        assert_eq!(models.readiness_slot(Kind::Tts, &settings_no_tts).0, "disabled");
    }

    #[tokio::test]
    async fn single_flight_stop_unload_and_game_suspend_transitions() {
        let tmp = tempfile::tempdir().unwrap();
        let models = Models::new(tmp.path());
        let settings = json!({
            "voice_tts_enabled": false,
            "voice_preparation_mode": "ask"
        });

        // Unknown action rejected
        assert!(models.prepare_action("bogus", &settings).is_err());

        // Start & cancel transitions cleanly without hanging
        let s1 = models.prepare_action("start", &settings).unwrap();
        assert_eq!(s1["phase"], "loading");
        let s2 = models.prepare_action("start", &settings).unwrap();
        assert_eq!(s2["phase"], "loading"); // single-flight dedupe
        let stopped = models.prepare_action("stop", &settings).unwrap();
        assert!(matches!(stopped["phase"].as_str(), Some("stopping" | "paused")));

        // Manual unload sets unloaded
        let unloaded = models.unload_voice(&settings).await;
        assert_eq!(unloaded["phase"], "unloaded");

        // Game mode suspend & resume respects manual_unloaded
        models.game(Some("voice"), &settings).await;
        assert_eq!(models.preparation(&settings)["phase"], "suspended");
        models.game(None, &settings).await;
        assert_eq!(models.preparation(&settings)["phase"], "unloaded");
    }

    #[tokio::test]
    async fn busy_loaded_model_stays_ready_while_unloaded_busy_is_loading() {
        let tmp = tempfile::tempdir().unwrap();
        let models = Models::new(tmp.path());
        let settings = json!({
            "voice_tts_enabled": true,
            "voice_preparation_mode": "background"
        });
        let slot = &models.slots[Kind::Vad as usize];
        let _guard = slot.child.lock().await;
        assert_eq!(models.readiness_slot(Kind::Vad, &settings).0, "loading");
        slot.state.lock().unwrap().loaded = true;
        assert_eq!(models.readiness_slot(Kind::Vad, &settings).0, "ready");
        assert!(models.is_loaded_ready(Kind::Vad));
    }
}
