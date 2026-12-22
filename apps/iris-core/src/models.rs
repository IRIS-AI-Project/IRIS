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
#[derive(Default)]
struct State {
    manual: bool,
    game: bool,
    cancel: CancellationToken,
    last_used: Option<Instant>,
    device: Option<String>,
    fallback_reason: Option<String>,
    load_ms: Option<u64>,
}
#[derive(Default)]
struct Slot {
    state: Mutex<State>,
    child: AsyncMutex<Option<Child>>,
}
pub struct Models {
    pub catalog: crate::catalog::Catalog,
    pub root: PathBuf,
    slots: [Slot; 6],
    pub(crate) input_lock: Arc<Semaphore>,
    budget: Semaphore,
    limit: usize,
    transition: AsyncMutex<()>,
    seq: AtomicU64,
    exe: PathBuf,
    wake_reaper: Notify,
    stt_device: Mutex<String>,
    tts_device: Mutex<String>,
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
        })
    }

    pub fn apply_device_settings(&self, settings: &Value) {
        if let Some(d) = settings["voice_stt_device"].as_str() {
            if let Ok(mut g) = self.stt_device.lock() {
                *g = d.to_owned();
            }
        }
        if let Some(d) = settings["voice_tts_device"].as_str() {
            if let Ok(mut g) = self.tts_device.lock() {
                *g = d.to_owned();
            }
        }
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

    pub fn spawn_reaper(
        models: Arc<Self>,
        shutdown: CancellationToken,
        voice_active: Arc<AtomicBool>,
    ) {
        tokio::spawn(async move {
            loop {
                let mut next_wait: Option<Duration> = None;
                let now = Instant::now();
                for k in [Kind::E5, Kind::Tts, Kind::Accent] {
                    let Some(ttl) = Self::idle_ttl(k) else {
                        continue;
                    };
                    if matches!(k, Kind::Tts | Kind::Accent)
                        && voice_active.load(Ordering::Acquire)
                    {
                        continue;
                    }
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
                    let elapsed = now.saturating_duration_since(last);
                    if elapsed >= ttl {
                        if let Ok(mut guard) = slot.child.try_lock() {
                            if let Some(mut c) = guard.take() {
                                let _ = c.kill().await;
                                let mut s = slot.state.lock().unwrap();
                                s.last_used = None;
                                s.device = None;
                                s.fallback_reason = None;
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
    fn spawn(&self, k: Kind, n: usize) -> Result<Child> {
        let mut cmd = Command::new(&self.exe);
        #[cfg(windows)]
        cmd.creation_flags(0x08000000);
        let stt_dev = self.stt_device.lock().map(|g| g.clone()).unwrap_or_else(|_| "auto".into());
        let tts_dev = self.tts_device.lock().map(|g| g.clone()).unwrap_or_else(|_| "cpu".into());
        use std::process::Stdio;
        let child = cmd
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
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        #[cfg(windows)]
        if let Some(pid) = child.id() {
            assign_to_kill_job(pid);
        }
        Ok(child)
    }
    pub async fn request(&self, k: Kind, meta: Value, data: &[u8]) -> Result<(Value, Vec<u8>)> {
        ensure!(meta["stream"] != true, "use streaming API");
        self.exchange(k, meta, data, |_| Ok(())).await
    }
    pub(crate) async fn exchange(
        &self,
        k: Kind,
        mut meta: Value,
        data: &[u8],
        mut emit: impl FnMut(Vec<u8>) -> Result<()> + Send,
    ) -> Result<(Value, Vec<u8>)> {
        ensure!(meta.is_object());
        let slot = &self.slots[k as usize];
        let cancel = {
            let s = slot.state.lock().unwrap();
            ensure!(!s.manual && !s.game, "model suspended");
            s.cancel.clone()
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
        let mut guard = tokio::select! {g=slot.child.lock()=>g,_=cancel.cancelled()=>anyhow::bail!("cancelled")};
        let _permit = tokio::select! {p=self.budget.acquire_many(n as u32)=>p?,_=cancel.cancelled()=>anyhow::bail!("cancelled")};
        ensure!(!cancel.is_cancelled(), "cancelled");
        let mut freshly_spawned = false;
        let spawn_started = Instant::now();
        let mut child = match guard.take() {
            Some(mut c) if c.id().is_some() => {
                if c.try_wait()?.is_none() {
                    c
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
            let input = child.stdin.as_mut().unwrap();
            input.write_u32_le(header.len() as u32).await?;
            input.write_u32_le(data.len() as u32).await?;
            input.write_all(&header).await?;
            input.write_all(data).await?;
            input.flush().await?;
            let out = child.stdout.as_mut().unwrap();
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
                ensure!(!cancel.is_cancelled(), "cancelled");
                if response["more"] != true {
                    break Ok::<_, anyhow::Error>((response, audio));
                }
                ensure!(k == Kind::Tts && meta["stream"] == true);
                emit(audio)?;
            }
        };
        let timeout = if k == Kind::Turn && meta["op"] != "load" {
            if freshly_spawned {
                Duration::from_secs(15)
            } else {
                Duration::from_millis(1500)
            }
        } else {
            Duration::from_secs(60)
        };
        let result = tokio::select! {biased;_=cancel.cancelled()=>Err(anyhow::anyhow!("cancelled")),_=tokio::time::sleep(timeout)=>Err(anyhow::anyhow!("model timeout")),r=exchange=>r};
        if result.is_err() || cancel.is_cancelled() {
            let _ = child.kill().await;
            ensure!(!cancel.is_cancelled(), "cancelled");
            return result;
        }
        *guard = Some(child);
        let (response, audio) = result?;
        {
            let mut s = slot.state.lock().unwrap();
            s.last_used = Some(Instant::now());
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
        if let Some(err) = response["error"].as_str() {
            anyhow::bail!("{err}")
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
        if let Some(mut c) = guard.take() {
            let _ = c.kill().await;
        }
        slot.state.lock().unwrap().cancel = CancellationToken::new();
        {
            let mut s = slot.state.lock().unwrap();
            s.last_used = None;
            s.device = None;
            s.fallback_reason = None;
        }
    }
    pub fn restore(&self, k: Kind) {
        self.slots[k as usize].state.lock().unwrap().manual = false;
    }
    pub async fn game(&self, profile: Option<&str>) {
        let _transition = self.transition.lock().await;
        for k in VOICE.into_iter().chain([Kind::E5]) {
            let paused = match profile {
                None => false,
                Some("tts") => matches!(k, Kind::Tts | Kind::Accent),
                Some("voice") => k != Kind::E5,
                _ => true,
            };
            self.slots[k as usize].state.lock().unwrap().game = paused;
            if paused {
                self.stop(k, false).await
            }
        }
    }
    pub async fn close(&self) {
        self.catalog.close();
        self.budget.close();
        for k in VOICE.into_iter().chain([Kind::E5]) {
            self.stop(k, true).await
        }
    }
    pub fn status(&self, k: Kind) -> Value {
        let slot = &self.slots[k as usize];
        let s = slot.state.lock().unwrap();
        let status = if s.manual || s.game {
            "suspended"
        } else if let Ok(mut g) = slot.child.try_lock() {
            if g.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None))) {
                "ready"
            } else {
                "unloaded"
            }
        } else {
            "busy"
        };
        json!({
            "id": k.name(),
            "status": status,
            "game": s.game,
            "manual": s.manual,
            "device": s.device,
            "fallback_reason": s.fallback_reason,
            "load_ms": s.load_ms,
        })
    }
    pub async fn warm(&self, k: Kind) -> Result<()> {
        if self.status(k)["status"] == "ready" {
            return Ok(());
        }
        self.request(k, json!({"op":"load"}), &[]).await?;
        let (meta, n) = match k {
            Kind::Stt => (json!({}), 16000),
            Kind::Vad => return Ok(()), // a warm-up frame would advance the live recurrent state
            Kind::Turn => (json!({}), 0),
            Kind::Accent => (json!({"text":"Привет."}), 0),
            Kind::Tts => (json!({"model_text":"<ru>Прив+ет.</ru>"}), 0),
            Kind::E5 => (json!({"op":"query","text":"тест"}), 0),
        };
        self.request(k, meta, &vec![0; n]).await?;
        Ok(())
    }
    pub fn wanted(&self, k: Kind, settings: &Value) -> bool {
        match k {
            Kind::Tts | Kind::Accent => settings["voice_tts_enabled"] == true,
            Kind::Vad => std::env::var("VOICE_VAD_PROVIDER").as_deref() != Ok("energy"),
            _ => true,
        }
    }
    pub fn preparation(&self, settings: &Value) -> Value {
        let states: Vec<_> = VOICE
            .into_iter()
            .filter(|&k| self.wanted(k, settings))
            .map(|k| self.status(k))
            .collect();
        let done = states.iter().filter(|v| v["status"] == "ready").count();
        let suspended = states.iter().any(|v| v["status"] == "suspended");
        let phase = if suspended {
            "unloaded"
        } else if done == states.len() {
            "ready"
        } else if states.iter().any(|v| v["status"] == "busy") {
            "loading"
        } else {
            "unloaded"
        };
        json!({"phase":phase,"mode":settings["voice_preparation_mode"],"current":null,"completed":done,"total":states.len(),"suspended":suspended,"error":null})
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
