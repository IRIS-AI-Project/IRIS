use std::{
    fs,
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    thread,
    time::{Duration, Instant, SystemTime},
};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use crate::{desktop_data_root, DesktopRuntime, DesktopState};

const SAMPLE_INTERVAL: Duration = Duration::from_secs(2);
const EXIT_GRACE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Profile {
    Tts,
    Voice,
    All,
}

impl Profile {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Tts => "tts",
            Self::Voice => "voice",
            Self::All => "all",
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Preferences {
    enabled: bool,
    profile: Option<Profile>,
    always: Vec<String>,
    exceptions: Vec<String>,
}

impl Preferences {
    fn normalize(&mut self) {
        for value in self.always.iter_mut().chain(&mut self.exceptions) {
            *value = process_key(value.trim());
        }
    }
}

fn process_key(exe: &str) -> String {
    exe.to_lowercase()
}

#[derive(Deserialize)]
struct SavedPreferences {
    schema_version: u32,
    #[serde(default)]
    settings: RuntimePreferences,
}

#[derive(Default, Deserialize)]
struct RuntimePreferences {
    #[serde(default)]
    game_mode: Preferences,
}

struct PreferencesFile {
    path: PathBuf,
    modified: Option<SystemTime>,
    value: Preferences,
}

impl PreferencesFile {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            modified: None,
            value: Preferences::default(),
        }
    }

    fn read(&mut self) -> &Preferences {
        match fs::metadata(&self.path).and_then(|metadata| metadata.modified()) {
            Ok(modified) if Some(modified) != self.modified => {
                if let Some(saved) = fs::read(&self.path)
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<SavedPreferences>(&bytes).ok())
                {
                    self.value = if saved.schema_version == 1 {
                        saved.settings.game_mode
                    } else {
                        Preferences::default()
                    };
                    self.value.normalize();
                    self.modified = Some(modified);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.value = Preferences::default();
                self.modified = None;
            }
            _ => {}
        }
        &self.value
    }
}

#[derive(Clone, Debug)]
struct Process {
    pid: u32,
    birth: u64,
    name: String,
    key: String,
    // Only automatic detection is tied to a particular game window.
    window: Option<usize>,
}

impl Process {
    fn new(pid: u32, birth: u64, name: String) -> Self {
        Self {
            pid,
            birth,
            key: process_key(&name),
            name,
            window: None,
        }
    }

    fn same_instance(&self, other: &Self) -> bool {
        (self.pid, self.birth, self.window) == (other.pid, other.birth, other.window)
    }
}

// Size alone cannot distinguish a game from a video, a slide show or F11.
// Prefer positive engine / install layout evidence. Unknown games can still
// be opted in explicitly, even when they never enter fullscreen.
fn looks_like_game(image: &str, window_class: &str) -> bool {
    let path = image.replace('/', "\\").to_lowercase();
    let name = path.rsplit('\\').next().unwrap_or_default();
    if matches!(
        name,
        "steam.exe"
            | "steamwebhelper.exe"
            | "epicgameslauncher.exe"
            | "epicwebhelper.exe"
            | "unrealeditor.exe"
            | "ue4editor.exe"
            | "unity.exe"
            | "gamebar.exe"
    ) {
        return false;
    }
    matches!(
        window_class,
        "UnityWndClass" | "UnrealWindow" | "Godot" | "Valve001"
    ) || path.contains("\\steamapps\\common\\")
        || path.contains("\\gog games\\")
        || (path.contains("\\xboxgames\\") && path.contains("\\content\\"))
        || (path.contains("\\binaries\\win64\\") && name.ends_with("-shipping.exe"))
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Target {
    profile: Profile,
    application: String,
}

#[derive(Default)]
struct Detector {
    previous_fullscreen: Option<Process>,
    tracked: Vec<Process>,
    last_target: Option<Target>,
    missing_since: Option<Instant>,
}

impl Detector {
    fn sample(
        &mut self,
        preferences: &Preferences,
        fullscreen: Option<Process>,
        forced: &[Process],
        alive: impl Fn(&Process) -> bool,
        now: Instant,
    ) -> Option<Target> {
        if !preferences.enabled {
            *self = Self::default();
            return None;
        }
        let excluded = |process: &Process| preferences.exceptions.contains(&process.key);
        let newly_excluded = self.tracked.iter().any(excluded)
            || self.last_target.as_ref().is_some_and(|target| {
                preferences
                    .exceptions
                    .contains(&process_key(&target.application))
            });
        self.tracked
            .retain(|process| !excluded(process) && alive(process));
        let fullscreen = fullscreen.filter(|process| !excluded(process));
        if let Some(process) = &fullscreen {
            if self
                .previous_fullscreen
                .as_ref()
                .is_some_and(|last| last.same_instance(process))
                && !self
                    .tracked
                    .iter()
                    .any(|tracked| tracked.same_instance(process))
            {
                self.tracked.push(process.clone());
            }
        }
        self.previous_fullscreen = fullscreen;
        let profile = preferences
            .profile
            .filter(|profile| *profile != Profile::Tts)
            .unwrap_or(Profile::Voice);
        if let Some(process) = forced
            .iter()
            .find(|process| !excluded(process))
            .or(self.tracked.first())
        {
            let target = Target {
                profile,
                application: process.name.clone(),
            };
            self.last_target = Some(target.clone());
            self.missing_since = None;
            return Some(target);
        }
        if !newly_excluded
            && self.last_target.is_some()
            && now.duration_since(*self.missing_since.get_or_insert(now)) < EXIT_GRACE
        {
            return self
                .last_target
                .clone()
                .map(|target| Target { profile, ..target });
        }
        self.last_target = None;
        None
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    #[default]
    Disabled,
    Waiting,
    Unloading,
    Active,
    Restoring,
    Error,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub(crate) struct GameModeStatus {
    phase: Phase,
    profile: Option<Profile>,
    manual_profile: Option<Profile>,
    application: Option<String>,
    error: Option<String>,
}

#[derive(Default)]
struct ManualRequest {
    profile: Option<Profile>,
    restore: bool,
}

#[derive(Default)]
pub(crate) struct GameMode {
    target: Mutex<Option<Profile>>,
    manual: Mutex<ManualRequest>,
    status: Mutex<GameModeStatus>,
    worker: OnceLock<thread::Thread>,
}

impl GameMode {
    pub(crate) fn profile(&self) -> Option<Profile> {
        *self.target.lock().ok()?
    }

    fn publish(&self, app: &AppHandle, status: GameModeStatus) {
        if let Ok(mut current) = self.status.lock() {
            if *current != status {
                *current = status.clone();
                let _ = app.emit("game-mode-status", status);
            }
        }
    }
}

#[tauri::command]
pub(crate) fn get_game_mode_status(app: AppHandle) -> GameModeStatus {
    app.state::<GameMode>()
        .status
        .lock()
        .map(|status| status.clone())
        .unwrap_or_default()
}

#[tauri::command]
pub(crate) fn set_manual_model_unload(
    app: AppHandle,
    profile: Option<Profile>,
) -> Result<(), String> {
    if profile.is_some() && app.state::<DesktopState>().runtime().safe_mode {
        return Err("Manual model unloading is unavailable in safe mode".into());
    }
    let game = app.state::<GameMode>();
    *game
        .manual
        .lock()
        .map_err(|_| "game mode manual profile mutex poisoned")? = ManualRequest {
        profile,
        restore: profile.is_none(),
    };
    if let Some(worker) = game.worker.get() {
        worker.unpark();
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn list_game_mode_apps(app: AppHandle) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || platform::open_applications(&managed_pids(&app)))
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) async fn choose_game_mode_app() -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        rfd::FileDialog::new()
            .add_filter("Windows executable", &["exe"])
            .pick_file()
            .as_deref()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .filter(|name| process_key(name).ends_with(".exe"))
            .map(str::to_owned)
    })
    .await
    .map_err(|error| error.to_string())
}

fn managed_pids(app: &AppHandle) -> Vec<u32> {
    let state = app.state::<DesktopState>();
    let mut pids = vec![std::process::id()];
    if let Ok(core) = state.core.lock() {
        if let Some(crate::CoreProcess::Native(child)) = &*core {
            pids.push(child.id());
        }
    }
    if let Ok(bloom) = state.bloom_process.lock() {
        if let Some(bloom) = &*bloom {
            pids.push(bloom.id());
        }
    }
    pids
}

#[derive(Deserialize)]
struct CoreStatus {
    settled: bool,
    error: Option<String>,
}

fn apply_profile(runtime: &DesktopRuntime, profile: Option<Profile>) -> Result<CoreStatus, String> {
    let address: SocketAddr = runtime
        .api_base_url
        .trim_start_matches("http://")
        .parse::<SocketAddr>()
        .map_err(|error| error.to_string())?;
    let timeout = Some(Duration::from_secs(10));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(1))
        .map_err(|error| error.to_string())?;
    stream
        .set_read_timeout(timeout)
        .map_err(|error| error.to_string())?;
    stream
        .set_write_timeout(timeout)
        .map_err(|error| error.to_string())?;
    let body = serde_json::json!({ "profile": profile }).to_string();
    write!(
        stream,
        "PUT /internal/game-mode HTTP/1.1\r\nHost: {address}\r\nX-NeuroAsist-Token: {}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        runtime.api_token, body.len(),
    ).map_err(|error| error.to_string())?;
    let mut response = String::new();
    stream
        .take(16384)
        .read_to_string(&mut response)
        .map_err(|error| error.to_string())?;
    let (headers, body) = response
        .split_once("\r\n\r\n")
        .ok_or("Invalid game-mode response")?;
    if !headers.starts_with("HTTP/1.1 200 ") {
        return Err(headers
            .lines()
            .next()
            .unwrap_or("Game-mode request failed")
            .into());
    }
    serde_json::from_str(body).map_err(|error| error.to_string())
}

pub(crate) fn prepare_start(app: &AppHandle) -> impl FnOnce(AppHandle, fn(&AppHandle)) {
    let state = app.state::<DesktopState>();
    let mut file = PreferencesFile::new(desktop_data_root(&state.root).join("settings.json"));
    // Capture focus before the Iris window is shown.
    let preferences = file.read();
    let initial_window = if preferences.enabled && !state.runtime().safe_mode {
        platform::foreground(&managed_pids(app))
            .filter(|(_, process)| !preferences.exceptions.contains(&process.key))
    } else {
        None
    };
    move |app, start_children| run(app, file, initial_window, start_children)
}

fn run(
    app: AppHandle,
    mut file: PreferencesFile,
    initial_window: Option<(usize, Process)>,
    start_children: fn(&AppHandle),
) {
    thread::spawn(move || {
        let state = app.state::<DesktopState>();
        let game = app.state::<GameMode>();
        let _ = game.worker.set(thread::current());
        let mut detector = Detector::default();
        let mut start_children = Some(start_children);
        let mut current_request: Option<(u64, Option<Profile>)> = None;
        let mut acknowledged = false;
        let mut restoring = false;
        let mut start_requested = false;
        let mut avatar_suspended = false;
        if let Some((_, process)) = &initial_window {
            detector.previous_fullscreen = Some(process.clone());
            thread::sleep(SAMPLE_INTERVAL);
        }
        while !state.is_closing() {
            let safe_mode = state.runtime().safe_mode;
            let preferences = file.read();
            let enabled = preferences.enabled && !safe_mode && cfg!(windows);
            let target = if enabled {
                let ignored = managed_pids(&app);
                let fullscreen = start_children
                    .as_ref()
                    .and(initial_window.as_ref())
                    .and_then(|(window, _)| platform::fullscreen(*window, &ignored))
                    .or_else(|| platform::foreground(&ignored).map(|(_, process)| process));
                let forced = platform::forced_processes(preferences, &ignored);
                detector.sample(
                    preferences,
                    fullscreen,
                    &forced,
                    |process| platform::still_playing(process, &ignored),
                    Instant::now(),
                )
            } else {
                detector = Detector::default();
                None
            };
            let manual_profile = {
                let mut manual = game
                    .manual
                    .lock()
                    .expect("game mode manual profile mutex poisoned");
                if safe_mode {
                    *manual = ManualRequest::default();
                }
                if std::mem::take(&mut manual.restore) && target.is_none() {
                    // Reconcile even if the last PUT was acknowledged. A manual
                    // unload from Settings is a separate hold inside Core.
                    start_requested = true;
                    acknowledged = false;
                    restoring = true;
                }
                manual.profile
            };
            let automatic_profile = target.as_ref().map(|target| target.profile);
            let profile = automatic_profile.max(manual_profile);
            let application = target.map(|target| target.application);
            if profile.is_some() || safe_mode {
                start_requested = false;
            }
            *game.target.lock().expect("game mode target mutex poisoned") = profile;

            let suspend_avatar = profile == Some(Profile::All);
            let avatar_result = if suspend_avatar != avatar_suspended {
                state.set_game_mode_avatar_suspended(&app, suspend_avatar)
            } else {
                Ok(())
            };
            if avatar_result.is_ok() {
                avatar_suspended = suspend_avatar;
            }
            if let Some(start_children) = start_children.take() {
                start_children(&app);
            }

            let runtime = state.runtime();
            let generation = state.game_mode_core_generation();
            if current_request != Some((generation, profile))
                && (enabled || current_request.is_some() || profile.is_some() || start_requested)
            {
                restoring = profile.is_none()
                    && (restoring
                        || current_request.is_some_and(|(_, previous)| previous.is_some()));
                current_request = Some((generation, profile));
                acknowledged = false;
            }
            let idle = if enabled {
                Phase::Waiting
            } else {
                Phase::Disabled
            };
            let transition = if profile.is_some() {
                Phase::Unloading
            } else {
                Phase::Restoring
            };
            let mut phase = if profile.is_some() {
                Phase::Active
            } else {
                idle.clone()
            };
            let mut error = avatar_result.err();
            if current_request.is_some() && !acknowledged {
                phase = if profile.is_none() && !restoring {
                    idle
                } else {
                    transition
                };
                if runtime.core_status == "ready" {
                    match apply_profile(&runtime, profile) {
                        Ok(status) if status.settled && status.error.is_none() => {
                            acknowledged = true;
                            restoring = false;
                            phase = if profile.is_some() {
                                Phase::Active
                            } else if enabled {
                                Phase::Waiting
                            } else {
                                Phase::Disabled
                            };
                        }
                        Ok(status) => error = error.or(status.error),
                        Err(message) => error = error.or(Some(message)),
                    }
                } else if matches!(runtime.core_status.as_str(), "failed" | "crashed") {
                    error = error.or(runtime.core_error.clone());
                }
            }
            if acknowledged && start_requested {
                match crate::core_request_json(&runtime, "POST", "/voice/preparation/start") {
                    Ok(_) => start_requested = false,
                    Err(message) => error = error.or(Some(message)),
                }
            }
            game.publish(
                &app,
                GameModeStatus {
                    phase: if error.is_some() { Phase::Error } else { phase },
                    profile,
                    manual_profile,
                    application,
                    error,
                },
            );
            let sleep_for = if !enabled && manual_profile.is_none() && current_request.is_none() {
                Duration::from_secs(5)
            } else {
                SAMPLE_INTERVAL
            };
            thread::park_timeout(sleep_for);
        }
    });
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::{collections::BTreeMap, mem::size_of};
    use windows::core::{BOOL, PWSTR};
    use windows::Win32::{
        Foundation::{CloseHandle, FILETIME, HANDLE, HWND, LPARAM, RECT, WAIT_TIMEOUT},
        Graphics::{
            Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS},
            Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONULL},
        },
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            RemoteDesktop::ProcessIdToSessionId,
            Threading::{
                GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject,
                PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            },
        },
        UI::WindowsAndMessaging::{
            EnumWindows, GetClassNameW, GetForegroundWindow, GetShellWindow, GetWindowLongPtrW,
            GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, GWL_EXSTYLE, GWL_STYLE,
            WS_CAPTION, WS_EX_TOOLWINDOW,
        },
    };

    struct OwnedHandle(HANDLE);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    fn session(pid: u32) -> Option<u32> {
        let mut id = 0;
        unsafe { ProcessIdToSessionId(pid, &mut id).ok()? };
        Some(id)
    }

    fn ignore(pid: u32, key: &str, managed: &[u32]) -> bool {
        managed.contains(&pid)
            || matches!(
                key,
                "explorer.exe"
                    | "shellexperiencehost.exe"
                    | "startmenuexperiencehost.exe"
                    | "searchhost.exe"
                    | "textinputhost.exe"
                    | "lockapp.exe"
                    | "applicationframehost.exe"
                    | "msedgewebview2.exe"
                    | "neuroasist-core.exe"
                    | "neuroasist-desktop.exe"
            )
    }

    fn process_handle(pid: u32) -> Option<OwnedHandle> {
        unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                false,
                pid,
            )
            .ok()
            .map(OwnedHandle)
        }
    }

    fn live_process_birth(handle: &OwnedHandle) -> Option<u64> {
        let (mut birth, mut exit, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        unsafe { GetProcessTimes(handle.0, &mut birth, &mut exit, &mut kernel, &mut user).ok()? };
        if unsafe { WaitForSingleObject(handle.0, 0) } != WAIT_TIMEOUT {
            return None;
        }
        Some((u64::from(birth.dwHighDateTime) << 32) | u64::from(birth.dwLowDateTime))
    }

    pub(super) fn still_playing(process: &Process, managed: &[u32]) -> bool {
        let Some(raw) = process.window else {
            return false;
        };
        let window = HWND(raw as _);
        // An exclusive game may minimize itself during Alt+Tab. Keep that
        // specific window, but release hidden, destroyed or reused handles.
        if unsafe { IsIconic(window).as_bool() } {
            return app_window(window)
                && window_process(window, managed, true).is_some_and(|p| p.same_instance(process));
        }
        fullscreen(raw, managed).is_some_and(|p| p.same_instance(process))
    }

    fn window_process(window: HWND, managed: &[u32], game_only: bool) -> Option<Process> {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
        if pid == 0 || managed.contains(&pid) {
            return None;
        }
        let handle = process_handle(pid)?;
        let birth = live_process_birth(&handle)?;
        let mut path = vec![0u16; 32768];
        let mut length = path.len() as u32;
        unsafe {
            QueryFullProcessImageNameW(
                handle.0,
                PROCESS_NAME_WIN32,
                PWSTR(path.as_mut_ptr()),
                &mut length,
            )
            .ok()?
        };
        let image = String::from_utf16_lossy(&path[..length as usize]);
        let name = image.rsplit('\\').next()?.to_owned();
        let mut process = Process::new(pid, birth, name);
        if game_only {
            let mut class = [0u16; 256];
            let len = unsafe { GetClassNameW(window, &mut class) };
            if !looks_like_game(&image, &String::from_utf16_lossy(&class[..len as usize])) {
                return None;
            }
            process.window = Some(window.0 as usize);
        }
        (!ignore(pid, &process.key, managed)).then_some(process)
    }

    fn app_window(window: HWND) -> bool {
        unsafe {
            !window.is_invalid()
                && window != GetShellWindow()
                && IsWindowVisible(window).as_bool()
                && GetWindowLongPtrW(window, GWL_EXSTYLE) & WS_EX_TOOLWINDOW.0 as isize == 0
        }
    }

    pub(super) fn fullscreen(raw: usize, managed: &[u32]) -> Option<Process> {
        let window = HWND(raw as _);
        if !app_window(window) {
            return None;
        }
        let mut bounds = RECT::default();
        let mut monitor = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            if IsIconic(window).as_bool()
                || IsZoomed(window).as_bool()
                || GetWindowLongPtrW(window, GWL_STYLE) & WS_CAPTION.0 as isize
                    == WS_CAPTION.0 as isize
            {
                return None;
            }
            let display = MonitorFromWindow(window, MONITOR_DEFAULTTONULL);
            if !GetMonitorInfoW(display, &mut monitor).as_bool() {
                return None;
            }
            DwmGetWindowAttribute(
                window,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&mut bounds as *mut RECT).cast(),
                size_of::<RECT>() as u32,
            )
            .ok()?;
        }
        let screen = monitor.rcMonitor;
        if [
            (bounds.left, screen.left),
            (bounds.right, screen.right),
            (bounds.top, screen.top),
            (bounds.bottom, screen.bottom),
        ]
        .iter()
        .all(|(edge, monitor_edge)| edge.abs_diff(*monitor_edge) <= 2)
        {
            window_process(window, managed, true)
        } else {
            None
        }
    }

    pub(super) fn foreground(managed: &[u32]) -> Option<(usize, Process)> {
        let window = unsafe { GetForegroundWindow() }.0 as usize;
        fullscreen(window, managed).map(|process| (window, process))
    }

    pub(super) fn forced_processes(preferences: &Preferences, managed: &[u32]) -> Vec<Process> {
        if preferences.always.is_empty() {
            return Vec::new();
        }
        let session_id = session(std::process::id());
        let Ok(raw) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
            return Vec::new();
        };
        let snapshot = OwnedHandle(raw);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut matching = Vec::new();
        let mut result = unsafe { Process32FirstW(snapshot.0, &mut entry) };
        while result.is_ok() {
            let pid = entry.th32ProcessID;
            let end = entry
                .szExeFile
                .iter()
                .position(|character| *character == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
            let key = process_key(&name);
            if preferences.always.contains(&key)
                && !preferences.exceptions.contains(&key)
                && !ignore(pid, &key, managed)
                && session_id.is_some()
                && session(pid) == session_id
            {
                if let Some(birth) =
                    process_handle(pid).and_then(|handle| live_process_birth(&handle))
                {
                    matching.push(Process::new(pid, birth, name));
                }
            }
            result = unsafe { Process32NextW(snapshot.0, &mut entry) };
        }
        matching.sort_by_key(|process| (process.birth, process.pid));
        matching
    }

    pub(super) fn open_applications(managed: &[u32]) -> Vec<String> {
        #[derive(Default)]
        struct Scan<'a> {
            managed: &'a [u32],
            names: BTreeMap<String, String>,
        }
        unsafe extern "system" fn visit(window: HWND, data: LPARAM) -> BOOL {
            let scan = unsafe { &mut *(data.0 as *mut Scan<'_>) };
            if app_window(window) {
                if let Some(process) = window_process(window, scan.managed, false) {
                    scan.names.insert(process.key, process.name);
                }
            }
            BOOL(1)
        }
        let mut scan = Scan {
            managed,
            ..Default::default()
        };
        let _ = unsafe { EnumWindows(Some(visit), LPARAM((&mut scan as *mut Scan<'_>) as isize)) };
        scan.names.into_values().collect()
    }
}

#[cfg(not(windows))]
mod platform {
    use super::*;
    pub(super) fn foreground(_: &[u32]) -> Option<(usize, Process)> {
        None
    }
    pub(super) fn fullscreen(_: usize, _: &[u32]) -> Option<Process> {
        None
    }
    pub(super) fn still_playing(_: &Process, _: &[u32]) -> bool {
        false
    }
    pub(super) fn forced_processes(_: &Preferences, _: &[u32]) -> Vec<Process> {
        Vec::new()
    }
    pub(super) fn open_applications(_: &[u32]) -> Vec<String> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fullscreen_requires_game_evidence() {
        for image in [
            r"C:\Browser\chrome.exe",
            r"C:\Apps\vlc.exe",
            r"D:\Games\presentation.exe",
            r"C:\Windows\System32\mstsc.exe",
            r"D:\Steam\steamapps\common\UE\UnrealEditor.exe",
        ] {
            assert!(!looks_like_game(image, "Chrome_WidgetWin_1"));
        }
        assert!(looks_like_game(
            r"D:\SteamApps\Common\Racing\drive.exe",
            "SDL_app"
        ));
        assert!(looks_like_game(r"C:\MyGame\client.exe", "UnityWndClass"));
        assert!(looks_like_game(
            r"D:\Foo\Binaries\Win64\Foo-Win64-Shipping.exe",
            ""
        ));
        assert!(looks_like_game(r"E:\XboxGames\Foo\Content\Foo.exe", ""));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "Requires a Windows desktop with DWM"]
    fn native_fullscreen_tracks_game_window_only_until_resize_or_close() {
        use windows::core::w;
        use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::*;

        unsafe extern "system" fn window_proc(
            window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM,
        ) -> LRESULT {
            unsafe { DefWindowProcW(window, message, wparam, lparam) }
        }

        // Completely transparent, non-activating windows exercise actual
        // Win32 class, monitor geometry and lifetime checks in one process.
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                lpszClassName: w!("UnityWndClass"),
                ..Default::default()
            };
            assert_ne!(RegisterClassW(&class), 0);
            let width = GetSystemMetrics(SM_CXSCREEN);
            let height = GetSystemMetrics(SM_CYSCREEN);
            let create = |name| {
                let hwnd = CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
                    name, w!(""), WS_POPUP, 0, 0, width, height,
                    None, None, None, None,
                ).unwrap();
                SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA).unwrap();
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                hwnd
            };
            let ordinary = create(w!("STATIC"));
            assert!(platform::fullscreen(ordinary.0 as usize, &[]).is_none());
            DestroyWindow(ordinary).unwrap();

            let game = create(class.lpszClassName);
            let playing = platform::fullscreen(game.0 as usize, &[]).expect("fullscreen game");
            assert!(platform::still_playing(&playing, &[]));
            let resize = |w, h| SetWindowPos(
                game, None, 0, 0, w, h, SWP_NOZORDER | SWP_NOACTIVATE,
            ).unwrap();
            resize(width / 2, height / 2);
            assert!(!platform::still_playing(&playing, &[]));
            resize(width, height);
            assert!(platform::still_playing(&playing, &[]));
            DestroyWindow(game).unwrap();
            assert!(!platform::still_playing(&playing, &[]));
            UnregisterClassW(class.lpszClassName, None).unwrap();
        }
    }

    #[test]
    fn closing_or_leaving_fullscreen_releases_a_still_running_process() {
        let now = Instant::now();
        let settings = Preferences {
            enabled: true,
            ..Default::default()
        };
        let mut detector = Detector::default();
        let mut process = Process::new(1, 1, "Game.exe".into());
        process.window = Some(22);
        let mut second = process.clone();
        second.window = Some(33);
        let alive = |_: &Process| true;
        detector.sample(&settings, Some(second), &[], alive, now);
        assert!(detector
            .sample(&settings, Some(process.clone()), &[], alive, now)
            .is_none());
        assert!(detector
            .sample(&settings, Some(process), &[], alive, now)
            .is_some());
        // The PID is still alive, but its original game window is gone.
        let remaining = |p: &Process| p.window == Some(33);
        assert!(detector
            .sample(&settings, None, &[], remaining, now)
            .is_some());
        assert!(detector
            .sample(&settings, None, &[], remaining, now + EXIT_GRACE)
            .is_none());
    }

    #[test]
    fn reads_the_profile_from_the_persisted_settings_envelope() {
        let saved: SavedPreferences = serde_json::from_str(
            r#"{"schema_version":1,"settings":{"game_mode":{"enabled":true,"profile":"all","always":["Windowed.exe"]}}}"#,
        ).unwrap();
        let mut preferences = saved.settings.game_mode;
        preferences.normalize();
        assert!(preferences.enabled);
        assert_eq!(preferences.profile, Some(Profile::All));
        assert_eq!(preferences.always, ["windowed.exe"]);
        let old: SavedPreferences =
            serde_json::from_str(r#"{"schema_version":1,"settings":{}}"#).unwrap();
        assert!(!old.settings.game_mode.enabled);
    }

    #[test]
    fn needs_two_observations_and_survives_alt_tab_multiple_games_and_a_short_restart() {
        let now = Instant::now();
        let mut detector = Detector::default();
        let settings = Preferences {
            enabled: true,
            profile: Some(Profile::All),
            ..Default::default()
        };
        let first = Process::new(1, 1, "First.exe".into());
        let second = Process::new(2, 2, "Second.exe".into());
        let alive = |_: &Process| true;
        assert!(detector
            .sample(&settings, Some(first.clone()), &[], alive, now)
            .is_none());
        assert_eq!(
            detector
                .sample(&settings, Some(first), &[], alive, now)
                .unwrap()
                .profile,
            Profile::All
        );
        assert!(detector.sample(&settings, None, &[], alive, now).is_some());
        detector.sample(&settings, Some(second.clone()), &[], alive, now);
        detector.sample(&settings, Some(second.clone()), &[], alive, now);
        assert_eq!(
            detector
                .sample(&settings, None, &[], |p| p.pid == 2, now)
                .unwrap()
                .application,
            "Second.exe"
        );
        assert!(detector
            .sample(&settings, None, &[], |_| false, now)
            .is_some());
        let restart = Process::new(2, 3, "Second.exe".into());
        assert!(detector
            .sample(
                &settings,
                Some(restart.clone()),
                &[],
                |_| false,
                now + Duration::from_secs(2)
            )
            .is_some());
        assert!(detector
            .sample(
                &settings,
                Some(restart),
                &[],
                alive,
                now + Duration::from_secs(4)
            )
            .is_some());
        assert!(detector
            .sample(
                &settings,
                None,
                &[],
                |_| false,
                now + Duration::from_secs(6)
            )
            .is_some());
        assert!(detector
            .sample(
                &settings,
                None,
                &[],
                |_| false,
                now + Duration::from_secs(11)
            )
            .is_none());
    }

    #[test]
    fn explicit_process_is_immediate_exclusions_win_and_disabling_bypasses_grace() {
        let now = Instant::now();
        let mut detector = Detector::default();
        let mut settings = Preferences {
            enabled: true,
            ..Default::default()
        };
        let process = Process::new(1, 1, "Windowed.exe".into());
        let forced = std::slice::from_ref(&process);
        assert_eq!(
            detector
                .sample(&settings, None, forced, |_| true, now)
                .unwrap()
                .profile,
            Profile::Voice
        );
        settings.exceptions.push("WINDOWED.EXE".into());
        settings.normalize();
        assert!(detector
            .sample(&settings, Some(process.clone()), forced, |_| true, now)
            .is_none());
        settings.exceptions.clear();
        assert!(detector
            .sample(&settings, None, forced, |_| true, now)
            .is_some());
        assert!(detector
            .sample(&Preferences::default(), None, &[], |_| true, now)
            .is_none());
    }
}
