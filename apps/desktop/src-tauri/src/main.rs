#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{
    collections::HashSet,
    env,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Mutex,
    },
    thread,
    time::{Duration, Instant},
};

use keyring::Entry;
use serde::{Deserialize, Serialize};
use tauri::{
    menu::{MenuBuilder, MenuItemBuilder, SubmenuBuilder},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent,
};
mod shortcut_preferences;
use shortcut_preferences::{get_shortcut_preferences, set_shortcut_preferences, set_shortcut_recording, ShortcutPreferences};

mod core_events;
mod window_preferences;
mod desktop_avatar;
mod game_mode;
mod reminder_window;
mod text_editor;
use text_editor::{capture_editor_selection, close_text_editor, open_text_editor, replace_editor_selection, sync_text_editor, take_text_editor_updates};
use desktop_avatar::{DesktopAvatarState, get_desktop_avatar_monitors, configure_desktop_avatar,
    set_desktop_avatar_regions, begin_desktop_avatar_transform, desktop_avatar_rest, desktop_avatar_command,
    desktop_avatar_snapshot, open_main_from_avatar};
use window_preferences::{
    get_window_preferences, reset_reference_window, set_reference_window_locked, WindowPreferences,
};

#[cfg(windows)]
use windows::core::BOOL;
#[cfg(windows)]
use windows::Win32::{
    Foundation::{HWND, LPARAM, POINT},
    Graphics::Dwm::DwmExtendFrameIntoClientArea,
    Graphics::Gdi::ClientToScreen,
    UI::Controls::MARGINS,
    UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetParent, GetWindowLongPtrW, GetWindowThreadProcessId,
        SetLayeredWindowAttributes, SetParent, SetWindowLongPtrW, SetWindowPos, ShowWindow,
        ShowWindowAsync,
        GWLP_HWNDPARENT, GWL_EXSTYLE, GWL_STYLE, HWND_TOP, LWA_ALPHA, SWP_ASYNCWINDOWPOS,
        SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOWNA,
        WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
    },
};

const CORE_STARTUP_ATTEMPTS: u16 = 120;
const CORE_FAST_POLL_COUNT: u16 = 40;
const CORE_STARTUP_FAST_DELAY: Duration = Duration::from_millis(50);
const CORE_STARTUP_DELAY: Duration = Duration::from_millis(150);
// The Python sidecar allows five seconds for Uvicorn connections and lifespan
// hooks to finish. Keep the shell alive slightly longer so it does not kill a
// healthy graceful shutdown while the backend is still flushing state.
const CORE_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(7);
const CORE_SHUTDOWN_POLL_INTERVAL: Duration = Duration::from_millis(40);
const CLOSING_SCREEN_MIN_DURATION: Duration = Duration::from_millis(160);
const CORE_SHUTDOWN_RETRY_INTERVAL: Duration = Duration::from_millis(200);
// A cold Unity start loads Mono, D3D and the VRM scene before it creates the
// player HWND. On the target machine this takes about fourteen seconds; five
// seconds caused the desktop shell to kill a healthy player before it could
// attach to the chat host.
#[cfg(windows)]
const UNITY_WINDOW_DISCOVERY_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(windows)]
const UNITY_WINDOW_POLL_INTERVAL: Duration = Duration::from_millis(50);
#[cfg(windows)]
const UNITY_WARMUP_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(windows)]
const UNITY_WARMUP_SIZE: i32 = 64;
const KEYRING_SERVICE: &str = "NeuroAsist";
const DEEPSEEK_KEYRING_ACCOUNT: &str = "deepseek_api_key";
const CODING_KEYRING_ACCOUNT: &str = "coding_api_key";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum AvatarPlacement {
    DesktopOverlay,
    InApp,
}

impl Default for AvatarPlacement {
    fn default() -> Self {
        Self::DesktopOverlay
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum AvatarLifecyclePhase {
    Disabled,
    NotConfigured,
    Starting,
    Warming,
    Ready,
    Failed,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AvatarInAppBounds {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    revision: u64,
}

#[derive(Clone)]
struct AvatarInAppVisibility {
    visible: bool,
    revision: u64,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct AvatarHostStatus {
    placement: AvatarPlacement,
    running: bool,
    embedded: bool,
    visible: bool,
    ready: bool,
    phase: AvatarLifecyclePhase,
    error: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DesktopRuntime {
    api_base_url: String,
    api_token: String,
    ws_events_url: String,
    safe_mode: bool,
    unity_avatar: bool,
    core_status: String,
    core_error: Option<String>,
}

struct DesktopState {
    root: PathBuf,
    safe_mode: AtomicBool,
    runtime: Mutex<DesktopRuntime>,
    core: Mutex<Option<CoreProcess>>,
    avatar: Mutex<Option<AvatarProcess>>,
    // Serializes every transition that creates or kills Unity. Without this,
    // two settings updates can both observe `None` and start two players.
    avatar_lifecycle: Mutex<()>,
    avatar_suspended_for_game: AtomicBool,
    in_app_avatar_bounds: Mutex<Option<AvatarInAppBounds>>,
    // `None` means the React chat host has not reported yet.  Keeping this
    // separate from the desktop-overlay preference avoids a late startup
    // replacing a real `false` request with the persisted default.
    in_app_avatar_visible: Mutex<Option<AvatarInAppVisibility>>,
    // Bounds and visibility travel over separate asynchronous IPC calls. The
    // shared revision makes late messages from an old chat host harmless.
    in_app_avatar_revision: Mutex<u64>,
    in_app_avatar_update: Mutex<()>,
    avatar_visible: Mutex<bool>,
    avatar_phase: Mutex<AvatarLifecyclePhase>,
    avatar_error: Mutex<Option<String>>,
    crash_restarts: Mutex<u8>,
    core_generation: AtomicU64,
    closing_requested: AtomicBool,
    maintenance: Mutex<()>,
    ui_draft: Mutex<Option<serde_json::Value>>,
    hide_in_progress: AtomicBool,
    bloom_process: Mutex<Option<Child>>,
}

enum CoreProcess {
    Native(Child),
}

struct AvatarProcess {
    child: Child,
    placement: AvatarPlacement,
    // Published only after the renderer is ready and attached to its host.
    embedded_window: Option<usize>,
}

impl DesktopState {
    fn new() -> Self {
        let root = desktop_launch_root(&env::current_exe().expect("desktop executable path unavailable"), cfg!(debug_assertions));
        let port = available_loopback_port();
        let token = random_token();
        let api_base_url = format!("http://127.0.0.1:{port}");
        Self {
            root,
            safe_mode: AtomicBool::new(env::args().any(|arg| arg == "--safe-mode")),
            runtime: Mutex::new(DesktopRuntime {
                ws_events_url: format!("ws://127.0.0.1:{port}/ws/events?token={token}"),
                api_base_url,
                api_token: token,
                safe_mode: env::args().any(|arg| arg == "--safe-mode"),
                unity_avatar: cfg!(feature = "unity-avatar"),
                core_status: "starting".into(),
                core_error: None,
            }),
            core: Mutex::new(None),
            avatar: Mutex::new(None),
            avatar_lifecycle: Mutex::new(()),
            avatar_suspended_for_game: AtomicBool::new(false),
            in_app_avatar_bounds: Mutex::new(None),
            in_app_avatar_visible: Mutex::new(None),
            in_app_avatar_revision: Mutex::new(0),
            in_app_avatar_update: Mutex::new(()),
            avatar_visible: Mutex::new(true),
            avatar_phase: Mutex::new(if env::args().any(|arg| arg == "--safe-mode") {
                AvatarLifecyclePhase::Disabled
            } else {
                AvatarLifecyclePhase::Starting
            }),
            avatar_error: Mutex::new(None),
            crash_restarts: Mutex::new(0),
            core_generation: AtomicU64::new(0),
            closing_requested: AtomicBool::new(false),
            maintenance: Mutex::new(()),
            ui_draft: Mutex::new(None),
            hide_in_progress: AtomicBool::new(false),
            bloom_process: Mutex::new(None),
        }
    }

    fn runtime(&self) -> DesktopRuntime {
        self.runtime.lock().expect("runtime mutex poisoned").clone()
    }

    fn is_closing(&self) -> bool {
        self.closing_requested.load(Ordering::SeqCst)
    }

    fn game_mode_core_generation(&self) -> u64 {
        self.core_generation.load(Ordering::SeqCst)
    }

    fn set_avatar_lifecycle(
        &self,
        app: &AppHandle,
        phase: AvatarLifecyclePhase,
        error: Option<String>,
    ) {
        if let Ok(mut current) = self.avatar_phase.lock() {
            *current = phase;
        }
        if let Ok(mut current) = self.avatar_error.lock() {
            *current = error;
        }
        if let Ok(status) = self.avatar_host_status() {
            let _ = app.emit("desktop-avatar-status", status);
        }
    }

    fn emit_avatar_status(&self, app: &AppHandle) {
        if let Ok(status) = self.avatar_host_status() {
            let _ = app.emit("desktop-avatar-status", status);
        }
    }

    fn set_core_status(&self, app: &AppHandle, value: &str) {
        self.runtime
            .lock()
            .expect("runtime mutex poisoned")
            .core_status = value.into();
        let _ = app.emit("desktop-core-status", value);
    }

    fn start_core(&self, app: &AppHandle) -> Result<(), String> {
        if let Ok(mut runtime) = self.runtime.lock() { runtime.core_error = None; }
        let result = self.try_start_core(app);
        if let Err(error) = &result {
            if !self.closing_requested.load(Ordering::SeqCst) {
                self.stop_core();
                if let Ok(mut runtime) = self.runtime.lock() {
                    record_core_failure(&mut runtime, error);
                }
                self.set_core_status(app, "failed");
            }
        }
        result
    }

    fn try_start_core(&self, app: &AppHandle) -> Result<(), String> {
        if self.closing_requested.load(Ordering::SeqCst) { return Err("Iris is closing".into()); }
        let use_python = env::var("NEUROASIST_BACKEND").is_ok_and(|v| v.eq_ignore_ascii_case("python"))
            || env::var_os("NEUROASIST_CORE_EXECUTABLE").is_some();
        let resolved_rust_core = if use_python {
            None
        } else {
            resolve_rust_core_executable(&self.root, app)
        };
        if self
            .core
            .lock()
            .map_err(|_| "core mutex poisoned")?
            .is_some()
        {
            return Ok(());
        }
        self.set_core_status(app, "starting");
        let generation = self.core_generation.fetch_add(1, Ordering::SeqCst) + 1;
        let runtime = self.runtime();
        let data_root = desktop_data_root(&self.root);
        std::fs::create_dir_all(&data_root)
            .map_err(|error| format!("Could not create Iris data directory: {error}"))?;
        let port = runtime.api_base_url.rsplit(':').next().unwrap_or("8000");
        let api_key = read_api_key()?;
        let coding_api_key = read_coding_api_key()?;
        let search_api_keys = [
            read_credential("brave_api_key", "Brave")?,
            read_credential("tavily_api_key", "Tavily")?,
            read_credential("serper_api_key", "Serper")?,
        ];
        let safe_mode = self.safe_mode.load(Ordering::SeqCst);
        let game_profile = app.state::<game_mode::GameMode>().profile();
        let avatar_enabled = !safe_mode
            && !self.avatar_suspended_for_game.load(Ordering::SeqCst)
            && (!cfg!(feature = "unity-avatar") || self.avatar_executable(app).is_some());
        let process = if let Some(rust_exe) = resolved_rust_core {
            let mut command = Command::new(&rust_exe);
            configure_core_command(
                &mut command,
                &self.root,
                &data_root,
                port,
                &runtime.api_token,
                safe_mode,
                avatar_enabled,
            );
            configure_rust_core_env(&mut command, &rust_exe, &self.root);
            command.env(
                "NEUROASIST_INITIAL_GAME_PROFILE",
                game_profile.map_or("", game_mode::Profile::as_str),
            );
            let mut child = command
                .spawn()
                .map_err(|error| format!("Could not start Iris Rust Core: {error}"))?;
            assign_child_to_job(child.id());
            write_core_credentials(&mut child, api_key.as_deref(), coding_api_key.as_deref(), &search_api_keys)?;
            CoreProcess::Native(child)
        } else if cfg!(debug_assertions) || env::var_os("NEUROASIST_CORE_EXECUTABLE").is_some() || use_python {
            let mut command = core_command(&self.root)?;
            configure_core_command(
                &mut command,
                &self.root,
                &data_root,
                port,
                &runtime.api_token,
                safe_mode,
                avatar_enabled,
            );
            command.env(
                "NEUROASIST_INITIAL_GAME_PROFILE",
                game_profile.map_or("", game_mode::Profile::as_str),
            );
            let mut child = command
                .spawn()
                .map_err(|error| format!("Could not start Neuro Core: {error}"))?;
            assign_child_to_job(child.id());
            write_core_credentials(&mut child, api_key.as_deref(), coding_api_key.as_deref(), &search_api_keys)?;
            CoreProcess::Native(child)
        } else {
            let executable = app
                .path()
                .resource_dir()
                .map_err(|error| format!("Could not resolve Iris resources: {error}"))?
                .join("core")
                .join("neuroasist-core.exe");
            if !executable.exists() {
                return Err(format!(
                    "Bundled Neuro Core is missing: {}",
                    executable.display()
                ));
            }
            let mut command = Command::new(&executable);
            configure_core_command(
                &mut command,
                &self.root,
                &data_root,
                port,
                &runtime.api_token,
                safe_mode,
                avatar_enabled,
            );
            command.env(
                "NEUROASIST_INITIAL_GAME_PROFILE",
                game_profile.map_or("", game_mode::Profile::as_str),
            );
            if let Some(resource_root) = executable.parent() {
                command.current_dir(resource_root);
            }
            let mut child = command
                .spawn()
                .map_err(|error| format!("Could not start bundled Neuro Core: {error}"))?;
            assign_child_to_job(child.id());
            write_core_credentials(&mut child, api_key.as_deref(), coding_api_key.as_deref(), &search_api_keys)?;
            CoreProcess::Native(child)
        };
        *self.core.lock().map_err(|_| "core mutex poisoned")? = Some(process);

        for attempt in 0..CORE_STARTUP_ATTEMPTS {
            if self.closing_requested.load(Ordering::SeqCst) {
                return Err("Iris is closing".into());
            }
            if core_health_is_ready(&runtime) {
                self.set_core_status(app, "ready");
                self.watch_core(app.clone(), generation);
                return Ok(());
            }
            if self.core_exited()? {
                self.set_core_status(app, "failed");
                return Err("Neuro Core exited before its health check completed".into());
            }
            let delay = if attempt < CORE_FAST_POLL_COUNT {
                CORE_STARTUP_FAST_DELAY
            } else {
                CORE_STARTUP_DELAY
            };
            thread::sleep(delay);
        }
        self.stop_core();
        self.set_core_status(app, "failed");
        Err("Neuro Core did not become healthy within 15 seconds".into())
    }

    fn watch_core(&self, app: AppHandle, generation: u64) {
        thread::spawn(move || loop {
            thread::sleep(Duration::from_secs(1));
            let state = app.state::<DesktopState>();
            let Ok(guard) = state.maintenance.lock() else { break; };
            if !state.core_watch_is_current(generation) {
                break;
            }
            let exited = match state.core_exited() {
                Ok(value) => value,
                Err(_) => true,
            };
            if !exited {
                continue;
            }
            state.set_core_status(&app, "crashed");
            let restart = {
                let mut attempts = state.crash_restarts.lock().expect("restart mutex poisoned");
                if *attempts >= 1 {
                    false
                } else {
                    *attempts += 1;
                    true
                }
            };
            if restart {
                drop(guard);
                thread::sleep(Duration::from_secs(1));
                let Ok(_guard) = state.maintenance.lock() else { break; };
                if !state.core_watch_is_current(generation) { break; }
                let _ = state.start_core(&app);
            }
            break;
        });
    }

    fn core_exited(&self) -> Result<bool, String> {
        let mut core = self.core.lock().map_err(|_| "core mutex poisoned")?;
        let Some(child) = core.as_mut() else {
            return Ok(true);
        };
        let CoreProcess::Native(child) = child;
        if child
            .try_wait()
            .map_err(|error| error.to_string())?
            .is_some()
        {
            *core = None;
            return Ok(true);
        }
        Ok(false)
    }

    fn core_watch_is_current(&self, generation: u64) -> bool {
        !self.closing_requested.load(Ordering::SeqCst)
            && self.core_generation.load(Ordering::SeqCst) == generation
            && self.runtime().core_status != "closing"
    }

    fn restart_core(&self, app: &AppHandle) -> Result<DesktopRuntime, String> {
        let _maintenance = self.maintenance.lock().map_err(|_| "maintenance mutex poisoned")?;
        self.stop_core();
        *self
            .crash_restarts
            .lock()
            .map_err(|_| "restart mutex poisoned")? = 0;
        self.start_core(app)?;
        Ok(self.runtime())
    }

    fn stop_core(&self) {
        self.core_generation.fetch_add(1, Ordering::SeqCst);
        let Some(CoreProcess::Native(mut child)) =
            self.core.lock().ok().and_then(|mut core| core.take())
        else {
            return;
        };
        let runtime = self.runtime();
        let deadline = Instant::now() + CORE_SHUTDOWN_TIMEOUT;
        let mut retry_at = Instant::now();
        let mut acknowledged = false;
        while Instant::now() < deadline {
            if child.try_wait().ok().flatten().is_some() {
                return;
            }
            // During startup the sidecar may still be opening its database
            // and have no listener. Try again as soon as it can accept shutdown.
            if !acknowledged && Instant::now() >= retry_at {
                acknowledged = core_shutdown_request(&runtime).is_ok();
                retry_at = Instant::now() + CORE_SHUTDOWN_RETRY_INTERVAL;
            }
            thread::sleep(CORE_SHUTDOWN_POLL_INTERVAL);
        }
        let _ = child.kill();
        let _ = child.wait();
    }

    fn avatar_executable(&self, app: &AppHandle) -> Option<PathBuf> {
        if !cfg!(feature = "unity-avatar") {
            return None;
        }
        if let Some(path) = env::var_os("NEUROASIST_AVATAR_EXECUTABLE") {
            let path = PathBuf::from(path);
            return path.exists().then_some(path);
        }
        let development = self
            .root
            .join("apps")
            .join("avatar-unity")
            .join("Builds")
            .join("NeuroAsistAvatar")
            .join("NeuroAsistAvatar.exe");
        if cfg!(debug_assertions) && development.exists() {
            return Some(development);
        }
        app.path()
            .resource_dir()
            .ok()
            .map(|path| path.join("avatar").join("NeuroAsistAvatar.exe"))
            .filter(|path| path.exists())
    }

    fn start_avatar(&self, app: &AppHandle, placement: AvatarPlacement) -> Result<bool, String> {
        let _lifecycle = self
            .avatar_lifecycle
            .lock()
            .map_err(|_| "avatar lifecycle mutex poisoned")?;
        self.start_avatar_locked(app, placement)
    }

    fn start_avatar_locked(
        &self,
        app: &AppHandle,
        placement: AvatarPlacement,
    ) -> Result<bool, String> {
        if self.safe_mode.load(Ordering::SeqCst)
            || self.avatar_suspended_for_game.load(Ordering::SeqCst)
        {
            self.stop_bloom_host();
            desktop_avatar::destroy_host(app);
            self.set_avatar_lifecycle(app, AvatarLifecyclePhase::Disabled, None);
            return Ok(false);
        }
        let engine = avatar_engine_from_settings(&desktop_data_root(&self.root));
        if engine == "bloom" {
            desktop_avatar::destroy_host(app);
            self.start_bloom_host(app)?;
            self.set_avatar_lifecycle(app, AvatarLifecyclePhase::Ready, None);
            return Ok(true);
        }
        self.stop_bloom_host();
        if engine == "2d" || !cfg!(feature = "unity-avatar") {
            let visible = avatar_overlay_visible_from_settings(&desktop_data_root(&self.root));
            if placement == AvatarPlacement::DesktopOverlay && visible {
                desktop_avatar::create_host(app)?;
            } else {
                desktop_avatar::destroy_host(app);
            }
            self.set_avatar_lifecycle(app, AvatarLifecyclePhase::Ready, None);
            return Ok(true);
        }
        if self
            .avatar
            .lock()
            .map_err(|_| "avatar mutex poisoned")?
            .is_some()
        {
            return Ok(false);
        }
        let Some(path) = self.avatar_executable(app) else {
            self.set_avatar_lifecycle(app, AvatarLifecyclePhase::NotConfigured, None);
            return Ok(false);
        };
        self.set_avatar_lifecycle(app, AvatarLifecyclePhase::Starting, None);
        let runtime = self.runtime();
        // A killed player can remain in the backend status response for a
        // fraction of a second. Read the current client IDs before the
        // spawn so only this launch's new WebSocket can complete warmup.
        let clients_before_launch = avatar_backend_client_ids(&runtime);
        let mut command = Command::new(path);
        command
            .current_dir(&self.root)
            .env("NEUROASIST_BACKEND_URL", &runtime.api_base_url)
            .env("NEUROASIST_BACKEND_TOKEN", &runtime.api_token)
            .env("NEUROASIST_DESKTOP_PID", std::process::id().to_string())
            .env("NEUROASIST_AVATAR_QUALITY", avatar_quality_from_settings(&desktop_data_root(&self.root), placement))
            .env(
                "NEUROASIST_AVATAR_HOST",
                if placement == AvatarPlacement::InApp {
                    "embedded"
                } else {
                    "desktop_managed"
                },
            );
        if placement == AvatarPlacement::DesktopOverlay {
            desktop_avatar::create_host(app)?;
        }
        {
            // DWM coverage alpha requires Unity's BitBlt D3D11 swapchain.
            // Flip-model surfaces do not preserve this window transparency.
            //
            // Do not use Unity's `-parentHWND ... delayed` option here. With
            // this player and the Tauri WebView parent it never creates the
            // Unity render HWND, so the shell correctly times out and kills
            // the player. Start tiny, find its normal top-level render window,
            // then convert it to an Iris-owned transparent popup ourselves.
            #[cfg(windows)]
            {
                command.args([
                    "-force-d3d11",
                    "-force-d3d11-bitblt-model",
                    "-screen-fullscreen",
                    "0",
                    "-screen-width",
                    "64",
                    "-screen-height",
                    "64",
                ]);
            }
            #[cfg(not(windows))]
            {
                return Err("The in-app avatar is currently supported on Windows only".into());
            }
        }
        let child = command
            .spawn()
            .map_err(|error| format!("Could not start avatar process: {error}"))?;
        let process_id = child.id();
        *self.avatar.lock().map_err(|_| "avatar mutex poisoned")? = Some(AvatarProcess {
            child,
            placement,
            embedded_window: None,
        });
        // The popup stays hidden until both the React chat anchor and the
        // requested visibility are known. This also preserves requests that
        // arrived while Unity was still starting, rather than overwriting
        // them with the persisted desktop-overlay preference.
        let persisted_visible = if placement == AvatarPlacement::InApp {
            avatar_in_app_visible_from_settings(&desktop_data_root(&self.root))
        } else {
            avatar_overlay_visible_from_settings(&desktop_data_root(&self.root))
        };
        let initial_visible = if placement == AvatarPlacement::InApp {
            self.in_app_avatar_visible
                .lock()
                .map_err(|_| "in-app avatar visibility mutex poisoned")?
                .as_ref()
                .map(|request| request.visible)
                .unwrap_or(persisted_visible)
        } else {
            persisted_visible
        };
        *self
            .avatar_visible
            .lock()
            .map_err(|_| "avatar visibility mutex poisoned")? = initial_visible;
        #[cfg(windows)]
        self.attach_avatar_in_background(app.clone(), process_id, clients_before_launch);
        self.emit_avatar_status(app);
        Ok(true)
    }

    #[cfg(windows)]
    fn attach_avatar_in_background(
        &self,
        app: AppHandle,
        process_id: u32,
        clients_before_launch: HashSet<String>,
    ) {
        thread::spawn(move || {
            let started_at = Instant::now();
            let discovered = discover_avatar_window(process_id, started_at);
            let state = app.state::<DesktopState>();
            match discovered {
                Ok(window) => {
                    {
                        let Ok(_lifecycle) = state.avatar_lifecycle.lock() else {
                            return;
                        };
                        let is_current = state.avatar.lock().ok().is_some_and(|avatar| {
                            avatar.as_ref().is_some_and(|process| process.child.id() == process_id)
                        });
                        if !is_current {
                            return;
                        }
                        state.set_avatar_lifecycle(&app, AvatarLifecyclePhase::Warming, None);
                    }
                    if let Err(error) = prepare_avatar_warmup_window(window) {
                        state.fail_avatar_process(&app, process_id, error);
                        return;
                    }

                    let mut failure = None;
                    let mut renderer_ready = false;
                    while started_at.elapsed() < UNITY_WARMUP_TIMEOUT {
                        let process_exited = {
                            let Ok(mut avatar) = state.avatar.lock() else {
                                return;
                            };
                            let Some(process) = avatar.as_mut() else {
                                return;
                            };
                            if process.child.id() != process_id {
                                return;
                            }
                            process.child.try_wait().ok().flatten().is_some()
                        };
                        if process_exited {
                            failure = Some("Unity avatar exited during warmup".to_string());
                            break;
                        }
                        if avatar_backend_has_new_ready_client(
                            &state.runtime(),
                            &clients_before_launch,
                        ) {
                            renderer_ready = true;
                            break;
                        }
                        thread::sleep(Duration::from_millis(150));
                    }

                    if !renderer_ready {
                        state.fail_avatar_process(
                            &app,
                            process_id,
                            failure.unwrap_or_else(|| {
                                "Unity avatar did not become ready within 30 seconds".to_string()
                            }),
                        );
                        return;
                    }

                    let Ok(_lifecycle) = state.avatar_lifecycle.lock() else {
                        return;
                    };
                    let placement = {
                        let Ok(avatar) = state.avatar.lock() else {
                            return;
                        };
                        let Some(process) = avatar.as_ref() else {
                            return;
                        };
                        if process.child.id() != process_id {
                            return;
                        }
                        process.placement
                    };
                    let attached = if placement == AvatarPlacement::DesktopOverlay {
                        desktop_avatar::attach(&app, window)
                    } else {
                        attach_embedded_avatar_window(&app, window)
                    };
                    if let Err(error) = attached {
                        drop(_lifecycle);
                        state.fail_avatar_process(&app, process_id, error);
                        return;
                    }
                    let Ok(_update) = state.in_app_avatar_update.lock() else {
                        return;
                    };
                    if let Ok(mut avatar) = state.avatar.lock() {
                        if let Some(process) = avatar.as_mut() {
                            process.embedded_window = Some(window);
                        }
                    }
                    state.set_avatar_lifecycle(&app, AvatarLifecyclePhase::Ready, None);
                    if placement == AvatarPlacement::InApp {
                        // Requests received during warmup only update the desired
                        // state. Sleeping before the first frames can stall readiness.
                        if matches!(state.apply_in_app_avatar_host(&app), Ok(false)) {
                            let _ = avatar_sleep_request(&state.runtime(), true);
                        }
                    }
                    state.watch_avatar_process(app.clone(), process_id);
                }
                Err(error) => {
                    state.fail_avatar_process(&app, process_id, error);
                }
            }
        });
    }

    fn fail_avatar_process(&self, app: &AppHandle, process_id: u32, error: String) {
        let Ok(_lifecycle) = self.avatar_lifecycle.lock() else {
            return;
        };
        let failed = self.avatar.lock().ok().and_then(|mut avatar| {
            if avatar
                .as_ref()
                .is_some_and(|process| process.child.id() == process_id)
            {
                avatar.take()
            } else {
                None
            }
        });
        if let Some(mut process) = failed {
            let _ = process.child.kill();
            let _ = process.child.wait();
            if process.placement == AvatarPlacement::DesktopOverlay { desktop_avatar::detach(app); }
            self.set_avatar_lifecycle(app, AvatarLifecyclePhase::Failed, Some(error));
        }
    }

    fn watch_avatar_process(&self, app: AppHandle, process_id: u32) {
        thread::spawn(move || loop {
            thread::sleep(Duration::from_millis(500));
            let state = app.state::<DesktopState>();
            let exited = {
                let Ok(mut avatar) = state.avatar.lock() else {
                    return;
                };
                let Some(process) = avatar.as_mut() else {
                    return;
                };
                if process.child.id() != process_id {
                    return;
                }
                process.child.try_wait().ok().flatten().is_some()
            };
            if exited {
                state.fail_avatar_process(&app, process_id, "Unity avatar process stopped".into());
                return;
            }
        });
    }

    fn stop_avatar(&self) {
        let Ok(_lifecycle) = self.avatar_lifecycle.lock() else {
            return;
        };
        self.stop_avatar_locked();
    }

    fn stop_avatar_locked(&self) {
        let child = self.avatar.lock().ok().and_then(|mut avatar| avatar.take());
        if let Some(mut avatar) = child {
            let _ = avatar.child.kill();
            let _ = avatar.child.wait();
        }
    }

    fn set_game_mode_avatar_suspended(
        &self,
        app: &AppHandle,
        suspended: bool,
    ) -> Result<(), String> {
        let _lifecycle = self
            .avatar_lifecycle
            .lock()
            .map_err(|_| "avatar lifecycle mutex poisoned")?;
        self.avatar_suspended_for_game
            .store(suspended, Ordering::SeqCst);
        if suspended {
            self.stop_avatar_locked();
            desktop_avatar::detach(app);
            self.set_avatar_lifecycle(app, AvatarLifecyclePhase::Disabled, None);
        } else if !self.is_closing() {
            let app = app.clone();
            let placement = avatar_placement_from_settings(&desktop_data_root(&self.root));
            thread::spawn(move || start_avatar_with_retries(app, placement));
        }
        Ok(())
    }

    fn avatar_host_status(&self) -> Result<AvatarHostStatus, String> {
        let avatar = self.avatar.lock().map_err(|_| "avatar mutex poisoned")?;
        let visible = *self
            .avatar_visible
            .lock()
            .map_err(|_| "avatar visibility mutex poisoned")?;
        let phase = *self
            .avatar_phase
            .lock()
            .map_err(|_| "avatar phase mutex poisoned")?;
        let error = self
            .avatar_error
            .lock()
            .map_err(|_| "avatar error mutex poisoned")?
            .clone();
        let placement = avatar
            .as_ref()
            .map(|process| process.placement)
            .unwrap_or_else(|| avatar_placement_from_settings(&desktop_data_root(&self.root)));
        Ok(AvatarHostStatus {
            placement,
            running: avatar.is_some() || (!cfg!(feature = "unity-avatar") && phase == AvatarLifecyclePhase::Ready),
            embedded: avatar
                .as_ref()
                .is_some_and(|process| process.placement == AvatarPlacement::InApp && process.embedded_window.is_some()),
            visible,
            ready: phase == AvatarLifecyclePhase::Ready,
            phase,
            error,
        })
    }

    fn configure_avatar_placement(
        &self,
        app: &AppHandle,
        placement: AvatarPlacement,
    ) -> Result<AvatarHostStatus, String> {
        let _lifecycle = self
            .avatar_lifecycle
            .lock()
            .map_err(|_| "avatar lifecycle mutex poisoned")?;
        let current = self
            .avatar
            .lock()
            .map_err(|_| "avatar mutex poisoned")?
            .as_ref()
            .map(|process| process.placement);
        if !cfg!(feature = "unity-avatar") {
            if placement == AvatarPlacement::InApp {
                desktop_avatar::detach(app);
            }
            let _ = self.start_avatar_locked(app, placement)?;
        } else if current != Some(placement) {
            self.stop_avatar_locked();
            desktop_avatar::detach(app);
            let _ = self.start_avatar_locked(app, placement)?;
        }
        self.avatar_host_status()
    }

    fn restart_avatar(&self, app: &AppHandle) -> Result<AvatarHostStatus, String> {
        let _lifecycle = self
            .avatar_lifecycle
            .lock()
            .map_err(|_| "avatar lifecycle mutex poisoned")?;
        let placement = avatar_placement_from_settings(&desktop_data_root(&self.root));
        self.stop_avatar_locked();
        desktop_avatar::detach(app);
        let _ = self.start_avatar_locked(app, placement)?;
        self.avatar_host_status()
    }

    fn set_avatar_in_app_bounds(
        &self,
        app: &AppHandle,
        bounds: AvatarInAppBounds,
    ) -> Result<(), String> {
        let _update = self
            .in_app_avatar_update
            .lock()
            .map_err(|_| "in-app avatar update mutex poisoned")?;
        if bounds.width < 1 || bounds.height < 1 {
            return Err("Avatar bounds must be positive".into());
        }
        if !self.accept_in_app_avatar_revision(bounds.revision)? {
            return Ok(());
        }
        *self
            .in_app_avatar_bounds
            .lock()
            .map_err(|_| "avatar bounds mutex poisoned")? = Some(bounds.clone());
        self.apply_in_app_avatar_host(app).map(|_| ())
    }

    /// An owned popup does not reliably follow a Tauri/WebView owner while
    /// Windows is dragging it. Move it natively from the latest DOM rectangle
    /// instead of waiting for React to re-render after a navigation change.
    fn move_in_app_avatar_with_parent(&self, app: &AppHandle) -> Result<(), String> {
        let is_visible = self
            .in_app_avatar_visible
            .lock()
            .map_err(|_| "in-app avatar visibility mutex poisoned")?
            .as_ref()
            .map(|request| request.visible)
            .unwrap_or(false);
        if !is_visible {
            return Ok(());
        }
        let Ok(_update) = self.in_app_avatar_update.try_lock() else {
            return Ok(());
        };
        let bounds = self
            .in_app_avatar_bounds
            .lock()
            .map_err(|_| "avatar bounds mutex poisoned")?
            .clone();
        let embedded_window = self
            .avatar
            .lock()
            .map_err(|_| "avatar mutex poisoned")?
            .as_ref()
            .filter(|process| process.placement == AvatarPlacement::InApp)
            .and_then(|process| process.embedded_window);
        #[cfg(windows)]
        if let (Some(bounds), Some(window)) = (bounds.as_ref(), embedded_window) {
            move_embedded_avatar_window(app, window, bounds)?;
        }
        Ok(())
    }

    fn apply_in_app_avatar_host(&self, app: &AppHandle) -> Result<bool, String> {
        let embedded_window = self
            .avatar
            .lock()
            .map_err(|_| "avatar mutex poisoned")?
            .as_ref()
            .filter(|process| process.placement == AvatarPlacement::InApp)
            .and_then(|process| process.embedded_window);
        let Some(window) = embedded_window else {
            return Ok(false);
        };
        let bounds = self
            .in_app_avatar_bounds
            .lock()
            .map_err(|_| "avatar bounds mutex poisoned")?
            .clone();
        let fallback_visible = *self
            .avatar_visible
            .lock()
            .map_err(|_| "avatar visibility mutex poisoned")?;
        let visibility = self
            .in_app_avatar_visible
            .lock()
            .map_err(|_| "in-app avatar visibility mutex poisoned")?
            .clone();
        let requested_visible = visibility
            .as_ref()
            .map(|request| request.visible)
            .unwrap_or(fallback_visible);
        // A visible request is valid only together with a geometry request of
        // the same revision (or a newer one). This prevents a popup from
        // briefly reappearing in an old chat rectangle while IPC catches up.
        let has_current_bounds = matches!(
            (&bounds, &visibility),
            (Some(bounds), Some(visibility)) if bounds.revision >= visibility.revision
        ) || (bounds.is_some() && visibility.is_none());
        let should_show = requested_visible && has_current_bounds;
        #[cfg(windows)]
        {
            if let Some(bounds) = bounds.as_ref().filter(|_| should_show) {
                resize_embedded_avatar_window(app, window, bounds)?;
            }
            set_embedded_avatar_visibility(window, should_show);
        }
        Ok(should_show)
    }

    fn accept_in_app_avatar_revision(&self, revision: u64) -> Result<bool, String> {
        if revision == 0 {
            return Err("Avatar host revision must be positive".into());
        }
        let mut latest = self
            .in_app_avatar_revision
            .lock()
            .map_err(|_| "in-app avatar revision mutex poisoned")?;
        if revision < *latest {
            return Ok(false);
        }
        *latest = revision;
        Ok(true)
    }

    fn set_avatar_in_app_visible(
        &self,
        app: &AppHandle,
        visible: bool,
        revision: u64,
    ) -> Result<(), String> {
        // Serialize the sleep command with attachment and placement changes so
        // a late in-app hide cannot put a newly launched overlay to sleep.
        let _lifecycle = self
            .avatar_lifecycle
            .lock()
            .map_err(|_| "avatar lifecycle mutex poisoned")?;
        let _update = self
            .in_app_avatar_update
            .lock()
            .map_err(|_| "in-app avatar update mutex poisoned")?;
        if !self.accept_in_app_avatar_revision(revision)? {
            return Ok(());
        }
        let previous_visible = self
            .in_app_avatar_visible
            .lock()
            .map_err(|_| "in-app avatar visibility mutex poisoned")?
            .as_ref()
            .map(|request| request.visible);
        *self
            .in_app_avatar_visible
            .lock()
            .map_err(|_| "in-app avatar visibility mutex poisoned")? =
            Some(AvatarInAppVisibility { visible, revision });
        let in_app_attached = self
            .avatar
            .lock()
            .map_err(|_| "avatar mutex poisoned")?
            .as_ref()
            .filter(|process| process.placement == AvatarPlacement::InApp)
            .map(|process| process.embedded_window.is_some());
        if let Some(attached) = in_app_attached {
            *self
                .avatar_visible
                .lock()
                .map_err(|_| "avatar visibility mutex poisoned")? = visible;
            if attached {
                self.apply_in_app_avatar_host(app)?;
                if previous_visible != Some(visible) {
                    let _ = avatar_sleep_request(&self.runtime(), !visible);
                }
            }
        }
        Ok(())
    }

    fn toggle_avatar(&self, app: &AppHandle) -> Result<bool, String> {
        let _lifecycle = self
            .avatar_lifecycle
            .lock()
            .map_err(|_| "avatar lifecycle mutex poisoned")?;
        let configured_placement = avatar_placement_from_settings(&desktop_data_root(&self.root));
        if configured_placement == AvatarPlacement::InApp {
            let next = !avatar_in_app_visible_from_settings(&desktop_data_root(&self.root));
            avatar_in_app_visibility_request(&self.runtime(), next)?;
            let _ = app.emit("desktop-avatar-visibility", next);
            return Ok(next);
        }
        if !cfg!(feature = "unity-avatar") {
            if self.safe_mode.load(Ordering::SeqCst) {
                return Ok(false);
            }
            let next = !avatar_overlay_visible_from_settings(&desktop_data_root(&self.root));
            avatar_overlay_visibility_request(&self.runtime(), next)?;
            return Ok(next);
        }
        let placement = self
            .avatar
            .lock()
            .map_err(|_| "avatar mutex poisoned")?
            .as_ref()
            .map(|process| process.placement);
        let running = placement.is_some();
        if running {
            if placement == Some(AvatarPlacement::InApp) {
                // The embedded player is only allowed to be visible while its
                // React chat host exists.  The tray shortcut changes the
                // persisted preference and lets React mount or unmount that
                // host; showing the native child directly here could place it
                // over Settings or another non-chat screen.
                let next = !avatar_in_app_visible_from_settings(&desktop_data_root(&self.root));
                avatar_in_app_visibility_request(&self.runtime(), next)?;
                let _ = app.emit("desktop-avatar-visibility", next);
                return Ok(next);
            }
            let next = {
                let mut visible = self
                    .avatar_visible
                    .lock()
                    .map_err(|_| "avatar visibility mutex poisoned")?;
                *visible = !*visible;
                *visible
            };
            avatar_overlay_visibility_request(&self.runtime(), next)?;
            self.emit_avatar_status(app);
            Ok(next)
        } else {
            self.start_avatar_locked(app, configured_placement)
        }
    }

    fn enable_safe_mode(&self) {
        self.safe_mode.store(true, Ordering::SeqCst);
        if let Ok(mut runtime) = self.runtime.lock() { runtime.safe_mode = true; }
    }

    fn start_bloom_host(&self, app: &AppHandle) -> Result<(), String> {
        if let Ok(mut guard) = self.bloom_process.lock() {
            if let Some(child) = guard.as_mut() {
                if matches!(child.try_wait(), Ok(None)) {
                    return Ok(());
                }
                *guard = None;
            }
        }
        let Some(exe) = resolve_bloom_executable(&self.root, app) else {
            return Err("IrisTiny.exe not found for Bloom avatar mode".into());
        };
        let mut cmd = Command::new(&exe);
        cmd.arg("--avatar-host");
        if let Some(dir) = exe.parent() {
            cmd.current_dir(dir);
        }
        let child = cmd
            .spawn()
            .map_err(|e| format!("Could not launch Bloom (IrisTiny): {e}"))?;
        assign_child_to_job(child.id());
        if let Ok(mut guard) = self.bloom_process.lock() {
            *guard = Some(child);
        }
        Ok(())
    }

    fn stop_bloom_host(&self) {
        if let Ok(mut guard) = self.bloom_process.lock() {
            if let Some(mut child) = guard.take() {
                #[cfg(windows)]
                unsafe {
                    use windows::core::w;
                    use windows::Win32::Foundation::{LPARAM, WPARAM};
                    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_APP};
                    if let Ok(hwnd) = FindWindowW(w!("IrisTiny.Avatar"), None) {
                        if !hwnd.0.is_null() {
                            let _ = PostMessageW(Some(hwnd), WM_APP + 51, WPARAM(0), LPARAM(0));
                            std::thread::sleep(Duration::from_millis(120));
                        }
                    }
                }
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    fn shutdown(&self) {
        self.closing_requested.store(true, Ordering::SeqCst);
        // Finish stopped-core maintenance before exiting; do not orphan a restore worker.
        let _maintenance = self.maintenance.lock().ok();
        if let Ok(mut runtime) = self.runtime.lock() {
            if runtime.core_status == "closing" { return; }
            runtime.core_status = "closing".into();
        }
        self.stop_bloom_host();
        self.stop_avatar();
        self.stop_core();
    }
}

fn start_avatar_with_retries(app: AppHandle, placement: AvatarPlacement) {
    let state = app.state::<DesktopState>();
    if avatar_placement_from_settings(&desktop_data_root(&state.root)) != placement {
        return;
    }
    for attempt in 0..5 {
        let outcome = {
            let Ok(_guard) = state.maintenance.lock() else { break; };
            if state.closing_requested.load(Ordering::SeqCst) { break; }
            state.start_avatar(&app, placement)
        };
        match outcome {
            Ok(true) | Ok(false) => break,
            Err(error) => {
                eprintln!(
                    "Could not start avatar (attempt {}/5): {}",
                    attempt + 1,
                    error
                );
                state.set_avatar_lifecycle(&app, AvatarLifecyclePhase::Failed, Some(error.clone()));
                if attempt < 4 {
                    thread::sleep(Duration::from_secs(1));
                }
            }
        }
    }
}

#[tauri::command]
async fn restart_core(app: AppHandle) -> Result<DesktopRuntime, String> {
    tauri::async_runtime::spawn_blocking(move || app.state::<DesktopState>().restart_core(&app))
        .await
        .map_err(|error| error.to_string())?
}

fn run_maintenance(app: &AppHandle, option: &str, value: &str, stop: bool) -> Result<serde_json::Value, String> {
    let state = app.state::<DesktopState>();
    let _guard = state.maintenance.lock().map_err(|_| "maintenance mutex poisoned")?;
    let data_root = desktop_data_root(&state.root);
    if stop {
        state.set_core_status(app, "starting");
        state.stop_avatar();
        state.stop_core();
    }
    let operation = (|| {
        let mut command = if env::var("NEUROASIST_BACKEND").is_ok_and(|v| v.eq_ignore_ascii_case("python"))
            || env::var_os("NEUROASIST_CORE_EXECUTABLE").is_some()
        {
            let mut command = core_command(&state.root)?;
            command.current_dir(&state.root);
            command
        } else if let Some(rust_exe) = resolve_rust_core_executable(&state.root, app) {
            let mut command = Command::new(rust_exe);
            command.current_dir(&state.root);
            command
        } else if cfg!(debug_assertions) {
            let mut command = core_command(&state.root)?;
            command.current_dir(&state.root);
            command
        } else {
            let resources = app.path().resource_dir().map_err(|e| e.to_string())?;
            let mut command = Command::new(resources.join("core/neuroasist-core.exe"));
            command.current_dir(resources);
            command
        };
        command.args([option, value]).env("NEUROASIST_APP_DATA_DIR", &data_root)
            .env("PYTHONUTF8", "1").env("PYTHONIOENCODING", "utf-8")
            .env_remove("NEUROASIST_CREDENTIALS_STDIN").stdin(Stdio::null());
        #[cfg(windows)] {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let output = command.output().map_err(|e| e.to_string())?;
        let result: serde_json::Value = serde_json::from_slice(&output.stdout)
            .map_err(|_| "Не удалось выполнить обслуживание. Данные сохранены; проверьте журнал Iris.".to_string())?;
        if !output.status.success() {
            return Err(result.get("error").and_then(|v| v.as_str()).unwrap_or("Ошибка обслуживания").to_string());
        }
        Ok(result)
    })();
    if stop {
        state.start_core(app)?;
        let cloned = app.clone();
        let placement = avatar_placement_from_settings(&data_root);
        thread::spawn(move || start_avatar_with_retries(cloned, placement));
    }
    operation
}

#[tauri::command]
async fn choose_coding_project(app: AppHandle) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || rfd::FileDialog::new().set_title(maintenance_copy(&app, "Выберите проект для Coding Agent", "Choose a Coding Agent project")).pick_folder()
        .map(|path| path.to_string_lossy().into_owned())).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn choose_model_directory(app: AppHandle) -> Result<Option<serde_json::Value>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(path) = rfd::FileDialog::new().set_title(maintenance_copy(&app, "Выберите папку для моделей Iris", "Choose a folder for Iris models")).pick_folder() else { return Ok(None); };
        run_maintenance(&app, "--maintenance-model-directory", &path.to_string_lossy(), true).map(Some)
    }).await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn import_backup(app: AppHandle) -> Result<Option<serde_json::Value>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(path) = rfd::FileDialog::new().set_title(maintenance_copy(&app, "Импорт резервной копии Iris", "Import an Iris backup")).add_filter("Iris ZIP", &["zip"]).pick_file() else { return Ok(None); };
        run_maintenance(&app, "--maintenance-import", &path.to_string_lossy(), false).map(Some)
    }).await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn restore_backup(app: AppHandle, name: String) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || run_maintenance(&app, "--maintenance-restore", &name, true))
        .await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn remove_managed_model(app: AppHandle, model_id: String) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || run_maintenance(&app, "--maintenance-remove-model", &model_id, true))
        .await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn export_backup(app: AppHandle, name: String) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if !name.starts_with("neuroasist-") || !name.ends_with(".zip") || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.') {
            return Err("Некорректное имя копии".into());
        }
        let source = desktop_data_root(&app.state::<DesktopState>().root).join("backups").join(&name);
        let Some(destination) = rfd::FileDialog::new().set_title(maintenance_copy(&app, "Экспорт резервной копии", "Export an Iris backup")).set_file_name(&name).add_filter("Iris ZIP", &["zip"]).save_file() else { return Ok(false); };
        if destination != source { std::fs::copy(source, destination).map_err(|e| e.to_string())?; }
        Ok(true)
    }).await.map_err(|e| e.to_string())?
}

#[tauri::command]
fn confirm_main_hide(app: AppHandle, draft: Option<serde_json::Value>) {
    let state = app.state::<DesktopState>();
    if let Ok(mut slot) = state.ui_draft.lock() {
        *slot = draft.clone();
    }
    if let Some(payload) = draft {
        let runtime = state.runtime();
        let body = payload.to_string();
        thread::spawn(move || {
            let _ = core_request_body(&runtime, "PUT", "/ui/state", &body);
        });
    }
    finish_destroy_main_window(&app);
}

#[tauri::command]
fn take_ui_draft(app: AppHandle) -> Option<serde_json::Value> {
    app.state::<DesktopState>()
        .ui_draft
        .lock()
        .ok()
        .and_then(|mut slot| slot.take())
}

#[tauri::command]
async fn configure_avatar_engine(app: AppHandle, engine: String) -> Result<AvatarHostStatus, String> {
    if !matches!(engine.as_str(), "2d" | "3d" | "bloom") {
        return Err("Unsupported avatar engine".into());
    }
    let state = app.state::<DesktopState>();
    let runtime = state.runtime();
    let body = format!(r#"{{"avatar_engine":"{engine}"}}"#);
    let _ = core_request_body(&runtime, "PATCH", "/settings/runtime", &body);
    let placement = avatar_placement_from_settings(&desktop_data_root(&state.root));
    if engine == "bloom" {
        state.stop_avatar();
        desktop_avatar::destroy_host(&app);
        state.start_bloom_host(&app)?;
        state.set_avatar_lifecycle(&app, AvatarLifecyclePhase::Ready, None);
    } else if engine == "2d" {
        state.stop_bloom_host();
        state.stop_avatar();
        let visible = avatar_overlay_visible_from_settings(&desktop_data_root(&state.root));
        if placement == AvatarPlacement::DesktopOverlay && visible {
            desktop_avatar::create_host(&app)?;
        } else {
            desktop_avatar::destroy_host(&app);
        }
        state.set_avatar_lifecycle(&app, AvatarLifecyclePhase::Ready, None);
    } else {
        state.stop_bloom_host();
        desktop_avatar::destroy_host(&app);
        let _ = state.start_avatar(&app, placement)?;
    }
    state.avatar_host_status()
}

fn finish_destroy_main_window(app: &AppHandle) {
    let state = app.state::<DesktopState>();
    if state.is_closing() {
        return;
    }
    state.hide_in_progress.store(false, Ordering::SeqCst);
    // Detach embedded Unity avatar if attached to main window before destroying it.
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.destroy();
    }
    // Close secondary WebView2 windows that aren't needed in tray mode so WebView2 releases RAM.
    if let Some(qa) = app.get_webview_window("qa_studio") {
        let _ = qa.destroy();
    }
    if let Some(ed) = app.get_webview_window("text_editor") {
        let _ = ed.destroy();
    }
    let engine = avatar_engine_from_settings(&desktop_data_root(&state.root));
    if engine != "2d" || !avatar_overlay_visible_from_settings(&desktop_data_root(&state.root)) {
        desktop_avatar::destroy_host(app);
    }
}

fn request_hide_main_to_tray(app: &AppHandle) {
    let state = app.state::<DesktopState>();
    if state.is_closing() {
        return;
    }
    if state.hide_in_progress.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.emit("desktop-prepare-hide", ());
    }
    let handle = app.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(400));
        if handle.state::<DesktopState>().hide_in_progress.load(Ordering::SeqCst) {
            let _ = handle.run_on_main_thread({
                let inner = handle.clone();
                move || finish_destroy_main_window(&inner)
            });
        }
    });
}

#[tauri::command]
fn start_graceful_shutdown(app: AppHandle) {
    thread::spawn(move || {
        let started = Instant::now();
        app.state::<DesktopState>().shutdown();
        // Keep the closing screen visible even when the core stops immediately.
        thread::sleep(CLOSING_SCREEN_MIN_DURATION.saturating_sub(started.elapsed()));
        app.exit(0);
    });
}

#[tauri::command]
fn quit_app(app: AppHandle) {
    thread::spawn(move || {
        app.state::<DesktopState>().shutdown();
        app.exit(0);
    });
}

/// The web UI owns the saved preference; the native shell mirrors it so the
/// system tray remains in the same language as the application interface.
#[tauri::command]
fn set_interface_locale(app: AppHandle, locale: String) -> Result<(), String> {
    if !matches!(locale.as_str(), "ru" | "en") {
        return Err("Unsupported interface locale".into());
    }
    let menu = build_tray_menu(&app, &locale).map_err(|error| error.to_string())?;
    let tray = app
        .tray_by_id("companion")
        .ok_or("Could not find Iris tray icon")?;
    tray.set_menu(Some(menu))
        .map_err(|error| error.to_string())?;
    tray.set_tooltip(Some(tray_tooltip(&locale)))
        .map_err(|error| error.to_string())?;
    Ok(())
}

#[tauri::command]
async fn toggle_avatar(app: AppHandle) -> Result<bool, String> {
    app.state::<DesktopState>().toggle_avatar(&app)
}

#[tauri::command]
async fn configure_avatar_placement(
    app: AppHandle,
    placement: AvatarPlacement,
) -> Result<AvatarHostStatus, String> {
    app.state::<DesktopState>()
        .configure_avatar_placement(&app, placement)
}

#[tauri::command]
fn get_avatar_host_status(app: AppHandle) -> Result<AvatarHostStatus, String> {
    app.state::<DesktopState>().avatar_host_status()
}

#[tauri::command]
async fn restart_avatar(app: AppHandle) -> Result<AvatarHostStatus, String> {
    app.state::<DesktopState>().restart_avatar(&app)
}

#[tauri::command]
async fn set_avatar_in_app_bounds(app: AppHandle, bounds: AvatarInAppBounds) -> Result<(), String> {
    app.state::<DesktopState>()
        .set_avatar_in_app_bounds(&app, bounds)
}

#[tauri::command]
async fn set_avatar_in_app_visible(app: AppHandle, visible: bool, revision: u64) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<DesktopState>()
            .set_avatar_in_app_visible(&app, visible, revision)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
fn is_avatar_ready(app: AppHandle) -> bool {
    app.state::<DesktopState>()
        .avatar_phase
        .lock()
        .map(|phase| *phase == AvatarLifecyclePhase::Ready)
        .unwrap_or(false)
}

#[tauri::command]
fn desktop_runtime(app: AppHandle) -> DesktopRuntime {
    app.state::<DesktopState>().runtime()
}

#[tauri::command]
async fn voice_unload_models(app: AppHandle) -> Result<serde_json::Value, String> {
    let runtime = app.state::<DesktopState>().runtime();
    tauri::async_runtime::spawn_blocking(move || {
        core_request_json(&runtime, "POST", "/voice/unload")
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn voice_restore_models(app: AppHandle) -> Result<serde_json::Value, String> {
    let runtime = app.state::<DesktopState>().runtime();
    tauri::async_runtime::spawn_blocking(move || {
        core_request_json(&runtime, "POST", "/voice/preparation/start")
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
fn save_api_key(api_key: String, app: AppHandle) -> Result<DesktopRuntime, String> {
    save_credential(DEEPSEEK_KEYRING_ACCOUNT, "DeepSeek", api_key, app)
}

#[tauri::command]
fn open_api_key_portal(provider: String) -> Result<(), String> {
    let url = match provider.as_str() {
        "deepseek" => "https://platform.deepseek.com/api_keys",
        "tavily" => "https://app.tavily.com/home",
        _ => return Err("Unsupported API key provider".into()),
    };
    open_browser_url(url)
}

fn model_information_url(model_id: &str, kind: &str) -> Result<String, String> {
    let key = match kind {
        "source" => "source_url",
        "terms" => "terms_url",
        _ => return Err("Unsupported model information kind".into()),
    };
    let catalog: Vec<serde_json::Value> = serde_json::from_str(include_str!("../../../backend/app/model_manager/catalog.json"))
        .map_err(|error| error.to_string())?;
    let url = catalog.iter().find(|item| item["id"].as_str() == Some(model_id))
        .and_then(|item| item[key].as_str())
        .ok_or("Unknown model information link")?;
    if !url.starts_with("https://huggingface.co/") {
        return Err("Unsupported model information host".into());
    }
    Ok(url.to_string())
}

#[tauri::command]
fn open_model_information(model_id: String, kind: String) -> Result<(), String> {
    open_browser_url(&model_information_url(&model_id, &kind)?)
}

fn open_browser_url(url: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows::{core::PCWSTR, Win32::UI::Shell::ShellExecuteW};
        let wide_url: Vec<u16> = url.encode_utf16().chain(Some(0)).collect();
        let result = unsafe {
            ShellExecuteW(None, windows::core::w!("open"), PCWSTR(wide_url.as_ptr()),
                PCWSTR::null(), PCWSTR::null(), windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL)
        };
        if result.0 as isize > 32 { Ok(()) } else { Err("Could not open browser".into()) }
    }
    #[cfg(not(windows))]
    {
        let _ = url;
        Err("Opening browser links requires Windows".into())
    }
}

#[tauri::command]
fn save_coding_api_key(api_key: String, app: AppHandle) -> Result<DesktopRuntime, String> {
    save_credential(CODING_KEYRING_ACCOUNT, "Coding", api_key, app)
}

#[tauri::command]
fn remove_api_key(app: AppHandle) -> Result<DesktopRuntime, String> {
    remove_credential(DEEPSEEK_KEYRING_ACCOUNT, "DeepSeek", app)
}

#[tauri::command]
fn remove_coding_api_key(app: AppHandle) -> Result<DesktopRuntime, String> {
    remove_credential(CODING_KEYRING_ACCOUNT, "Coding", app)
}

fn search_keyring_account(provider: &str) -> Result<&'static str, String> {
    match provider {
        "brave" => Ok("brave_api_key"),
        "tavily" => Ok("tavily_api_key"),
        "serper" => Ok("serper_api_key"),
        _ => Err("Unsupported search provider".to_owned()),
    }
}

#[cfg(test)]
mod search_credential_tests {
    use super::*;

    #[test]
    fn search_keys_have_separate_accounts_and_reject_arbitrary_names() {
        let accounts: HashSet<_> = ["brave", "tavily", "serper"]
            .iter().map(|p| search_keyring_account(p).unwrap()).collect();
        assert_eq!(accounts.len(), 3);
        assert!(!accounts.contains(DEEPSEEK_KEYRING_ACCOUNT));
        assert!(!accounts.contains(CODING_KEYRING_ACCOUNT));
        assert!(search_keyring_account("free").is_err());
        assert!(search_keyring_account("deepseek_api_key").is_err());
    }

    #[test]
    fn pipe_credentials_keep_optional_search_keys_independent() {
        let payload = serde_json::to_value(CoreCredentials {
            deepseek_api_key: None, coding_api_key: None,
            brave_api_key: Some("fixture-brave"), tavily_api_key: None, serper_api_key: Some("fixture-serper"),
        }).unwrap();
        assert_eq!(payload["brave_api_key"], "fixture-brave");
        assert_eq!(payload["serper_api_key"], "fixture-serper");
        assert!(payload["tavily_api_key"].is_null());
        assert!(payload["deepseek_api_key"].is_null());
    }
}

#[tauri::command]
fn save_search_api_key(provider: String, api_key: String, app: AppHandle) -> Result<DesktopRuntime, String> {
    save_credential(search_keyring_account(&provider)?, &provider, api_key, app)
}

#[tauri::command]
fn remove_search_api_key(provider: String, app: AppHandle) -> Result<DesktopRuntime, String> {
    remove_credential(search_keyring_account(&provider)?, &provider, app)
}

fn save_credential(
    account: &str,
    label: &str,
    api_key: String,
    app: AppHandle,
) -> Result<DesktopRuntime, String> {
    let api_key = api_key.trim();
    if api_key.is_empty() {
        return Err(format!("{label} API key cannot be empty"));
    }
    keyring_entry(account)?
        .set_password(api_key)
        .map_err(|error| {
            format!("Could not save {label} API key in Windows Credential Manager: {error}")
        })?;
    if read_credential(account, label)?.as_deref() != Some(api_key) {
        return Err(format!(
            "Windows Credential Manager did not persist the {label} API key"
        ));
    }
    app.state::<DesktopState>().restart_core(&app)
}

fn remove_credential(account: &str, label: &str, app: AppHandle) -> Result<DesktopRuntime, String> {
    let entry = keyring_entry(account)?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => {}
        Err(error) => {
            return Err(format!(
                "Could not remove {label} API key from Windows Credential Manager: {error}"
            ))
        }
    }
    app.state::<DesktopState>().restart_core(&app)
}

#[tauri::command]
async fn open_qa_studio(app: AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("qa_studio") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        let _ = app.emit("qa-studio-state", true);
        return Ok(());
    }
    let runtime = app.state::<DesktopState>().runtime();
    let bootstrap = format!(
        "window.__NEUROASIST_DESKTOP_CONFIG__ = {}; window.__IRIS_VIEW__ = 'qa-studio';",
        serde_json::to_string(&runtime).map_err(|e| e.to_string())?
    );
    WebviewWindowBuilder::new(&app, "qa_studio", WebviewUrl::App("index.html".into()))
        .title("Лаборатория тестирования аватара — QA Studio")
        .data_directory(webview_data_dir(&app.state::<DesktopState>().root))
        .icon(tauri::include_image!("./icons/128x128.png"))
        .map_err(|e| e.to_string())?
        .decorations(true)
        .inner_size(760.0, 880.0)
        .min_inner_size(520.0, 600.0)
        .initialization_script(&bootstrap)
        .build()
        .map_err(|e| e.to_string())?;
    let _ = app.emit("qa-studio-state", true);
    Ok(())
}

#[tauri::command]
async fn close_qa_studio(app: AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("qa_studio") {
        let _ = window.close();
    }
    let _ = app.emit("qa-studio-state", false);
    Ok(())
}

#[tauri::command]
async fn is_qa_studio_open(app: AppHandle) -> bool {
    app.get_webview_window("qa_studio").is_some()
}

fn main() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            show_or_create_main_window(app)
        }))
        .on_window_event(|window, event| {
            if matches!(window.label(), "text_editor" | "desktop_avatar") {
                text_editor::window_event(window, event);
                return;
            }
            if window.label() == "qa_studio" {
                if matches!(event, WindowEvent::Destroyed) {
                    let _ = window.app_handle().emit("qa-studio-state", false);
                }
                return;
            }
            if window.label() != "main" {
                return;
            }
            if matches!(
                event,
                WindowEvent::Moved(_) | WindowEvent::ScaleFactorChanged { .. }
            ) {
                if let Some(main) = window.app_handle().get_webview_window("main") {
                    window_preferences::refresh_for_monitor(&main);
                }
            }
            match event {
                WindowEvent::Focused(false) => {
                    if let Some(preferences) = window.app_handle().try_state::<ShortcutPreferences>() {
                        preferences.restore_after_focus_loss(window.app_handle());
                    }
                }
                WindowEvent::CloseRequested { api, .. } => {
                    api.prevent_close();
                    if window.app_handle().state::<DesktopState>().is_closing() {
                        return;
                    }
                    request_hide_main_to_tray(window.app_handle());
                }
                WindowEvent::Moved(_) => {
                    // Keep the transparent Unity popup in its chat slot while
                    // Iris is being dragged. This uses only a native position
                    // update (no resize or Z-order change), so it does not
                    // compete with Windows' drag loop.
                    let app = window.app_handle();
                    let _ = app
                        .state::<DesktopState>()
                        .move_in_app_avatar_with_parent(app);
                }
                WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                    // The owned Unity popup moves together with Iris. Calling
                    // SetWindowPos for every native `Moved` event fights the
                    // Windows drag loop and makes the whole window stutter.
                    // On resize/DPI changes React supplies one coalesced,
                    // fresh physical chat-slot rectangle instead.
                    let _ = window.emit("desktop-avatar-layout-invalidated", ());
                }
                _ => {}
            }
        })
        .setup(|app| {
            let state = DesktopState::new();
            app.manage(state);
            app.manage(DesktopAvatarState::default());
            app.manage(game_mode::GameMode::default());
            app.manage(text_editor::EditorState::default());
            app.manage(WindowPreferences::load(
                app.path().app_config_dir()?.join("window-preferences.json"),
            ));
            let shutdown_handle = app.handle().clone();
            ctrlc::set_handler(move || {
                // In development Ctrl+C reaches both Cargo/Tauri and the
                // Python core. Exit the desktop shell deliberately so Cargo
                // observes code 0 instead of STATUS_CONTROL_C_EXIT.
                shutdown_handle.state::<DesktopState>().shutdown();
                shutdown_handle.exit(0);
            })
            .map_err(std::io::Error::other)?;
            let state = app.state::<DesktopState>();
            // Window attachment stays in the background. Startup and later
            // maintenance share ownership of child-process creation.
            let start_children = game_mode::prepare_start(app.handle());
            create_main_window(&app.handle(), state.runtime())?;
            setup_tray(app)?;
            start_children(app.handle().clone(), |app| {
                let window_app = app.clone();
                let _ = app.run_on_main_thread(move || {
                    if let Some(window) = window_app.get_webview_window("main") {
                        let _ = window.show();
                    }
                });
                let avatar_handle = app.clone();
                thread::spawn(move || {
                    let state = avatar_handle.state::<DesktopState>();
                    let placement = avatar_placement_from_settings(&desktop_data_root(&state.root));
                    start_avatar_with_retries(avatar_handle, placement);
                });
                let core_handle = app.clone();
                thread::spawn(move || {
                    let state = core_handle.state::<DesktopState>();
                    let Ok(_guard) = state.maintenance.lock() else { return; };
                    let _ = state.start_core(&core_handle);
                });
                core_events::spawn(app.clone());
            });
            #[cfg(desktop)]
            app.handle().plugin(tauri_plugin_global_shortcut::Builder::new().build())?;
            app.manage(ShortcutPreferences::load(app.path().app_config_dir()?.join("shortcuts.json")));
            app.state::<ShortcutPreferences>().start(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            game_mode::get_game_mode_status,
            game_mode::set_manual_model_unload,
            game_mode::list_game_mode_apps,
            game_mode::choose_game_mode_app,
            get_shortcut_preferences,
            reminder_window::show_reminder_window,
            set_shortcut_preferences,
            set_shortcut_recording,
            get_window_preferences,
            set_reference_window_locked,
            reset_reference_window,
            desktop_runtime,
            confirm_main_hide,
            take_ui_draft,
            configure_avatar_engine,
            voice_unload_models,
            voice_restore_models,
            restart_core,
            choose_coding_project,
            choose_model_directory,
            import_backup,
            export_backup,
            restore_backup,
            remove_managed_model,
            start_graceful_shutdown,
            quit_app,
            set_interface_locale,
            toggle_avatar,
            configure_avatar_placement,
            get_avatar_host_status,
            restart_avatar,
            set_avatar_in_app_bounds,
            set_avatar_in_app_visible,
            is_avatar_ready,
            save_api_key,
            open_api_key_portal,
            open_model_information,
            save_coding_api_key,
            remove_api_key,
            remove_coding_api_key,
            save_search_api_key,
            remove_search_api_key,
            open_qa_studio,
            close_qa_studio,
            is_qa_studio_open,
            get_desktop_avatar_monitors, configure_desktop_avatar, set_desktop_avatar_regions,
            begin_desktop_avatar_transform, desktop_avatar_rest, desktop_avatar_command, desktop_avatar_snapshot,
            open_text_editor, take_text_editor_updates, capture_editor_selection, replace_editor_selection, close_text_editor, sync_text_editor,
            open_main_from_avatar
        ])
        .build(tauri::generate_context!())
        .expect("error while building Iris desktop shell");

    app.run(|app, event| match event {
        RunEvent::ExitRequested { api, code, .. } => {
            if code.is_none() && !app.state::<DesktopState>().is_closing() {
                api.prevent_exit();
                return;
            }
            app.state::<DesktopState>().shutdown();
        }
        RunEvent::Exit => {
            app.state::<DesktopState>().shutdown();
        }
        _ => {}
    });
}

fn create_main_window(app: &AppHandle, runtime: DesktopRuntime) -> tauri::Result<()> {
    let bootstrap = format!(
        "window.__NEUROASIST_DESKTOP_CONFIG__ = {};",
        serde_json::to_string(&runtime).expect("desktop config serializes")
    );
    let locked = app.state::<WindowPreferences>().locked();
    let (reference, minimum) = match app.primary_monitor()? {
        Some(monitor) => window_preferences::fitted_dimensions(
            monitor.work_area().size.width as f64 / monitor.scale_factor(),
            monitor.work_area().size.height as f64 / monitor.scale_factor(),
        ),
        None => window_preferences::fitted_dimensions(
            window_preferences::REFERENCE_WIDTH + 16.0,
            window_preferences::REFERENCE_HEIGHT + 16.0,
        ),
    };
    let data_dir = webview_data_dir(&app.state::<DesktopState>().root);
    let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("Iris")
        .data_directory(data_dir)
        .icon(tauri::include_image!("./icons/128x128.png"))?
        .decorations(false)
        .inner_size(reference.width, reference.height)
        .min_inner_size(minimum.width, minimum.height)
        .resizable(!locked)
        .maximizable(!locked)
        .center()
        .visible(false)
        .initialization_script(&bootstrap)
        .build()?;
    window_preferences::apply(&window, locked, true).map_err(std::io::Error::other)?;
    text_editor::watch_editor_source(&window).map_err(std::io::Error::other)?;
    Ok(())
}

fn setup_tray(app: &tauri::App) -> tauri::Result<()> {
    let state = app.state::<DesktopState>();
    let locale = interface_locale_from_settings(&desktop_data_root(&state.root));
    let menu = build_tray_menu(app, &locale)?;
    TrayIconBuilder::with_id("companion")
        .icon(tauri::include_image!("./icons/32x32.png"))
        .tooltip(tray_tooltip(&locale))
        .menu(&menu)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => show_or_create_main_window(app),
            "voice-toggle" => {
                let handle = app.clone();
                thread::spawn(move || {
                    let rt = handle.state::<DesktopState>().runtime();
                    let active = core_request_json(&rt, "GET", "/voice/state")
                        .ok()
                        .and_then(|v| v["active"].as_bool())
                        .unwrap_or(false);
                    let path = if active { "/voice/stop" } else { "/voice/start" };
                    let _ = core_request(&rt, "POST", path);
                });
            }
            "voice-mute" => {
                let handle = app.clone();
                thread::spawn(move || {
                    let rt = handle.state::<DesktopState>().runtime();
                    let muted = core_request_json(&rt, "GET", "/voice/state")
                        .ok()
                        .and_then(|v| v["muted"].as_bool())
                        .unwrap_or(false);
                    let body = format!(r#"{{"muted":{}}}"#, !muted);
                    let _ = core_request_body(&rt, "POST", "/voice/mute", &body);
                });
            }
            "avatar" => {
                let handle=app.clone();
                thread::spawn(move || {let _=handle.state::<DesktopState>().toggle_avatar(&handle);});
            }
            "models-unload-tts" => {
                set_tray_model_unload(app, Some(game_mode::Profile::Tts))
            }
            "models-unload-voice" => {
                set_tray_model_unload(app, Some(game_mode::Profile::Voice))
            }
            "models-unload-all" => {
                set_tray_model_unload(app, Some(game_mode::Profile::All))
            }
            "models-restore" => set_tray_model_unload(app, None),
            "safe-mode" => restart_in_safe_mode(app),
            "quit" => {
                let shutdown_handle = app.clone();
                thread::spawn(move || {
                    shutdown_handle.state::<DesktopState>().shutdown();
                    shutdown_handle.exit(0);
                });
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                show_or_create_main_window(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

fn set_tray_model_unload(app: &AppHandle, profile: Option<game_mode::Profile>) {
    if let Err(error) = game_mode::set_manual_model_unload(app.clone(), profile) {
        eprintln!("Could not change model unloading from the tray: {error}");
    }
}

pub(crate) fn show_or_create_main_window(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(window) = handle.get_webview_window("main") {
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
        } else {
            let runtime = handle.state::<DesktopState>().runtime();
            if create_main_window(&handle, runtime).is_ok() {
                if let Some(window) = handle.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            }
        }
    });
}

fn show_main_window(app: &AppHandle) {
    show_or_create_main_window(app);
}

fn restart_in_safe_mode(app: &AppHandle) {
    // Keep the shell and its single-instance ownership. Restart only managed
    // children; spawning another shell before releasing the mutex loses it.
    show_main_window(app);
    let handle = app.clone();
    thread::spawn(move || {
        let state = handle.state::<DesktopState>();
        let Ok(_guard) = state.maintenance.lock() else { return; };
        if state.runtime().core_status == "closing" { return; }
        state.enable_safe_mode();
        let locale = interface_locale_from_settings(&desktop_data_root(&state.root));
        let _ = set_interface_locale(handle.clone(), locale);
        state.stop_avatar();
        desktop_avatar::detach(&handle);
        state.set_avatar_lifecycle(&handle, AvatarLifecyclePhase::Disabled, None);
        state.stop_core();
        let _ = state.start_core(&handle);
    });
}

fn record_core_failure(runtime: &mut DesktopRuntime, error: &str) {
    if runtime.core_status != "closing" {
        runtime.core_status = "failed".into();
        runtime.core_error = Some(error.to_owned());
    }
}

fn available_loopback_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .expect("could not reserve a loopback port")
        .local_addr()
        .expect("loopback listener has an address")
        .port()
}

fn random_token() -> String {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).expect("OS random source unavailable");
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn keyring_entry(account: &str) -> Result<Entry, String> {
    Entry::new(KEYRING_SERVICE, account)
        .map_err(|error| format!("Windows Credential Manager is unavailable: {error}"))
}

fn desktop_launch_root(executable: &PathBuf, development: bool) -> PathBuf {
    if development {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3)
            .expect("desktop source must be nested below the repository root").to_path_buf()
    } else {
        executable.parent().expect("desktop executable must have a parent directory").to_path_buf()
    }
}

fn desktop_data_root(root: &PathBuf) -> PathBuf {
    env::var_os("NEUROASIST_APP_DATA_DIR").map(PathBuf::from).unwrap_or_else(|| env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|path| path.join("NeuroAsist"))
        .unwrap_or_else(|| root.join("data")))
}

pub(crate) fn webview_data_dir(root: &PathBuf) -> PathBuf {
    if let Some(dir) = env::var_os("WEBVIEW2_USER_DATA_FOLDER").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    desktop_data_root(root).join("webview2")
}

fn avatar_engine_from_settings(data_root: &PathBuf) -> String {
    std::fs::read_to_string(data_root.join("settings.json"))
        .ok()
        .and_then(|json| {
            serde_json::from_str::<serde_json::Value>(&json)
                .ok()
                .and_then(|p| p.get("settings")?.get("avatar_engine")?.as_str().map(str::to_owned))
        })
        .filter(|e| matches!(e.as_str(), "2d" | "3d" | "bloom"))
        .unwrap_or_else(|| if cfg!(feature = "unity-avatar") { "3d".into() } else { "2d".into() })
}

fn resolve_rust_core_executable(root: &PathBuf, app: &AppHandle) -> Option<PathBuf> {
    if let Some(p) = env::var_os("NEUROASIST_RUST_CORE_EXECUTABLE").filter(|v| !v.is_empty()) {
        let path = PathBuf::from(p);
        if path.exists() {
            return Some(path);
        }
    }
    if let Ok(res) = app.path().resource_dir() {
        let bundled = res.join("core").join("iris-core.exe");
        if bundled.exists() {
            return Some(bundled);
        }
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(parent) = exe.parent() {
            let sibling = parent.join("iris-core.exe");
            if sibling.exists() {
                return Some(sibling);
            }
        }
    }
    let dev = root.join("apps").join("iris-core").join("target").join("release").join("iris-core.exe");
    if dev.exists() {
        return Some(dev);
    }
    None
}

fn resolve_bloom_executable(root: &PathBuf, app: &AppHandle) -> Option<PathBuf> {
    if let Some(p) = env::var_os("IRIS_TINY_EXECUTABLE").filter(|v| !v.is_empty()) {
        let path = PathBuf::from(p);
        if path.exists() {
            return Some(path);
        }
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(parent) = exe.parent() {
            let sibling = parent.join("IrisTiny.exe");
            if sibling.exists() {
                return Some(sibling);
            }
        }
    }
    if let Ok(res) = app.path().resource_dir() {
        let bundled = res.join("IrisTiny.exe");
        if bundled.exists() {
            return Some(bundled);
        }
    }
    let dev = root.join("experiments").join("iris-tiny").join("target").join("release").join("IrisTiny.exe");
    if dev.exists() {
        return Some(dev);
    }
    None
}

fn configure_rust_core_env(command: &mut Command, rust_exe: &PathBuf, root: &PathBuf) {
    if env::var_os("IRIS_MODEL_WORKER").is_none() {
        if let Some(parent) = rust_exe.parent() {
            let sibling = parent.join("iris-model.exe");
            if sibling.exists() {
                command.env("IRIS_MODEL_WORKER", sibling);
            }
        }
    }
    if env::var_os("ORT_DYLIB_PATH").is_none() {
        if let Some(parent) = rust_exe.parent() {
            let dll = parent.join("onnxruntime.dll");
            if dll.exists() {
                command.env("ORT_DYLIB_PATH", dll);
            }
        } else {
            let dll = root.join("artifacts").join("iris-model-runtime").join("onnxruntime.dll");
            if dll.exists() {
                command.env("ORT_DYLIB_PATH", dll);
            }
        }
    }
}

#[cfg(windows)]
fn assign_child_to_job(pid: u32) {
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
    if let Some(job) = job {
        unsafe {
            if let Ok(proc_h) = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid) {
                let _ = AssignProcessToJobObject(HANDLE(job.0 as *mut _), proc_h);
                let _ = CloseHandle(proc_h);
            }
        }
    }
}

#[cfg(not(windows))]
fn assign_child_to_job(_pid: u32) {}

fn core_request_body(runtime: &DesktopRuntime, method: &str, path: &str, body: &str) -> Result<(), String> {
    let address = runtime.api_base_url.trim_start_matches("http://");
    let mut stream = TcpStream::connect(address).map_err(|error| error.to_string())?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).map_err(|e| e.to_string())?;
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {address}\r\nX-NeuroAsist-Token: {}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        runtime.api_token,
        body.len()
    );
    stream.write_all(request.as_bytes()).map_err(|e| e.to_string())?;
    let mut response = String::new();
    stream.read_to_string(&mut response).map_err(|e| e.to_string())?;
    if response.starts_with("HTTP/1.1 2") {
        Ok(())
    } else {
        Err(response.lines().next().unwrap_or("No HTTP response").into())
    }
}

/// The backend owns this persisted preference. The shell reads it only before
/// React has connected, preventing a one-frame desktop-overlay flash when the
/// previous session used the in-app renderer.
fn avatar_placement_from_settings(data_root: &PathBuf) -> AvatarPlacement {
    let path = data_root.join("settings.json");
    std::fs::read_to_string(path)
        .map(|json| avatar_placement_from_json(&json))
        .unwrap_or_default()
}

fn avatar_placement_from_json(json: &str) -> AvatarPlacement {
    let value = serde_json::from_str::<serde_json::Value>(json)
        .ok()
        .and_then(|payload| {
            payload
                .get("settings")?
                .get("avatar_placement")?
                .as_str()
                .map(str::to_owned)
        });
    match value.as_deref() {
        Some("in_app") => AvatarPlacement::InApp,
        _ => AvatarPlacement::DesktopOverlay,
    }
}

fn avatar_quality_from_settings(data_root: &PathBuf, placement: AvatarPlacement) -> String {
    let json = std::fs::read_to_string(data_root.join("settings.json")).unwrap_or_default();
    avatar_quality_from_json(&json, placement).to_owned()
}

fn avatar_quality_from_json(json: &str, placement: AvatarPlacement) -> &'static str {
    let field = if placement == AvatarPlacement::InApp { "avatar_in_app_quality" } else { "avatar_desktop_quality" };
    let payload = serde_json::from_str::<serde_json::Value>(json).unwrap_or_default();
    match payload.get("settings").and_then(|s| s.get(field)).and_then(|v| v.as_str()) {
        Some("low") => "low",
        Some("medium") => "medium",
        Some("high") => "high",
        _ if placement == AvatarPlacement::InApp => "high",
        _ => "medium",
    }
}

fn avatar_overlay_visible_from_settings(data_root: &PathBuf) -> bool {
    std::fs::read_to_string(data_root.join("settings.json"))
        .map(|json| avatar_overlay_visible_from_json(&json))
        .unwrap_or(true)
}

fn avatar_overlay_visible_from_json(json: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(json)
        .ok()
        .and_then(|payload| {
            payload
                .get("settings")?
                .get("avatar_overlay_visible")?
                .as_bool()
        })
        .unwrap_or(true)
}

fn avatar_in_app_visible_from_settings(data_root: &PathBuf) -> bool {
    std::fs::read_to_string(data_root.join("settings.json"))
        .map(|json| avatar_in_app_visible_from_json(&json))
        .unwrap_or(true)
}

fn avatar_in_app_visible_from_json(json: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(json)
        .ok()
        .and_then(|payload| {
            payload
                .get("settings")?
                .get("avatar_in_app_visible")?
                .as_bool()
        })
        .unwrap_or(true)
}

#[cfg(windows)]
fn discover_avatar_window(process_id: u32, started_at: Instant) -> Result<usize, String> {
    loop {
        if let Some(window) = unity_window_for_process(process_id) {
            return Ok(window.0 as usize);
        }
        if started_at.elapsed() >= UNITY_WINDOW_DISCOVERY_TIMEOUT {
            return Err(
                "Unity avatar did not create an embeddable window within 30 seconds".into(),
            );
        }
        thread::sleep(UNITY_WINDOW_POLL_INTERVAL);
    }
}

#[cfg(windows)]
fn prepare_avatar_warmup_window(window: usize) -> Result<(), String> {
    let window = HWND(window as *mut core::ffi::c_void);
    unsafe {
        // Unity must remain renderable until it has presented real frames. Keep
        // the tiny window active off-screen instead of hiding it during Mono,
        // VRM and shader initialization.
        let extended = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
        SetWindowLongPtrW(
            window,
            GWL_EXSTYLE,
            (extended | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) as isize,
        );
        SetWindowPos(
            window,
            Some(HWND_TOP),
            -32_000,
            -32_000,
            UNITY_WARMUP_SIZE,
            UNITY_WARMUP_SIZE,
            SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        )
        .map_err(|error| format!("Could not prepare Unity warmup window: {error}"))?;
        let _ = ShowWindowAsync(window, SW_SHOWNA);
    }
    Ok(())
}

#[cfg(windows)]
fn attach_embedded_avatar_window(app: &AppHandle, window: usize) -> Result<(), String> {
    attach_native_avatar_window(app, window, "main")
}

#[cfg(windows)]
fn attach_native_avatar_window(app: &AppHandle, window: usize, owner: &str) -> Result<(), String> {
    let parent = app
        .get_webview_window(owner)
        .ok_or("Could not find Iris main window")?
        .hwnd()
        .map_err(|error| format!("Could not get Iris native window handle: {error}"))?;
    let window = HWND(window as *mut core::ffi::c_void);

    unsafe {
        // Readiness has already been acknowledged after real rendered frames;
        // hiding and converting the window can no longer stall cold startup.
        let _ = ShowWindow(window, SW_HIDE);

        // Direct3D child windows cannot reliably expose their coverage alpha
        // through DWM. Convert it to a popup before detaching it, following
        // Win32's child/popup transition rules.
        // Replace the complete overlapped-window style, not only WS_CHILD.
        // Keeping Unity's caption bits was the source of the white native
        // title bar above an otherwise embedded avatar.
        SetWindowLongPtrW(window, GWL_STYLE, WS_POPUP.0 as isize);
        if GetParent(window)
            .map(|current| !current.0.is_null())
            .unwrap_or(false)
        {
            SetParent(window, None).map_err(|error| {
                format!("Could not detach Unity avatar window from Iris: {error}")
            })?;
        }
        // Keep Unity as an owned popup: it has no Alt+Tab or taskbar presence.
        let extended = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
        let embedded_extended = extended
            | WS_EX_LAYERED.0
            | WS_EX_TRANSPARENT.0
            | WS_EX_TOOLWINDOW.0
            | WS_EX_NOACTIVATE.0;
        SetWindowLongPtrW(window, GWL_EXSTYLE, embedded_extended as isize);
        SetWindowLongPtrW(window, GWLP_HWNDPARENT, parent.0 as isize);
        // A colour key discards only exact background pixels, leaving the dark
        // matte in every anti-aliased hair pixel. DWM instead composes Unity's
        // premultiplied RGBA directly over the live WebView visualizer.
        SetLayeredWindowAttributes(window, Default::default(), 255, LWA_ALPHA)
            .map_err(|error| format!("Could not configure Unity avatar opacity: {error}"))?;
        DwmExtendFrameIntoClientArea(window, &MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        }).map_err(|error| format!("Could not enable Unity avatar alpha composition: {error}"))?;
        SetWindowPos(
            window,
            Some(HWND_TOP),
            -32_000,
            -32_000,
            UNITY_WARMUP_SIZE,
            UNITY_WARMUP_SIZE,
            SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        )
        .map_err(|error| format!("Could not initialize Unity avatar host bounds: {error}"))?;
        let _ = ShowWindow(window, SW_HIDE);
    }
    Ok(())
}

#[cfg(windows)]
fn resize_embedded_avatar_window(
    app: &AppHandle,
    window: usize,
    bounds: &AvatarInAppBounds,
) -> Result<(), String> {
    let parent = app
        .get_webview_window("main")
        .ok_or("Could not find Iris main window")?
        .hwnd()
        .map_err(|error| format!("Could not get Iris native window handle: {error}"))?;
    unsafe {
        // DOM rectangles start at the WebView client origin; owned popups use
        // physical screen coordinates.  ClientToScreen accounts for the title
        // bar, window movement, and Windows DPI scaling.
        let mut position = POINT {
            x: bounds.x,
            y: bounds.y,
        };
        ClientToScreen(parent, &mut position)
            .ok()
            .map_err(|error| format!("Could not map avatar host bounds to screen: {error}"))?;
        SetWindowPos(
            HWND(window as *mut core::ffi::c_void),
            None,
            position.x,
            position.y,
            bounds.width,
            bounds.height,
            SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOZORDER,
        )
        .map_err(|error| format!("Could not resize Unity avatar host: {error}"))?;
    }
    Ok(())
}

fn maintenance_copy(app: &AppHandle, ru: &'static str, en: &'static str) -> &'static str {
    if interface_locale_from_settings(&desktop_data_root(&app.state::<DesktopState>().root)) == "en" { en } else { ru }
}

fn interface_locale_from_settings(data_root: &PathBuf) -> String {
    std::fs::read_to_string(data_root.join("settings.json"))
        .ok()
        .and_then(|json| {
            serde_json::from_str::<serde_json::Value>(&json)
                .ok()
                .and_then(|payload| {
                    payload
                        .get("settings")?
                        .get("interface_locale")?
                        .as_str()
                        .map(str::to_owned)
                })
        })
        .filter(|locale| matches!(locale.as_str(), "ru" | "en"))
        .unwrap_or_else(|| "ru".to_owned())
}

fn tray_copy(locale: &str) -> (&'static str, &'static str, &'static str, &'static str) {
    match locale {
        "en" => (
            "Show Iris",
            "Show / hide avatar",
            "Restart in Safe Mode",
            "Quit",
        ),
        _ => (
            "Показать Iris",
            "Показать / скрыть аватар",
            "Перезапустить в безопасном режиме",
            "Выйти",
        ),
    }
}

fn tray_tooltip(locale: &str) -> &'static str {
    if locale == "en" {
        "Iris companion"
    } else {
        "Компаньон Iris"
    }
}

fn build_tray_menu<R: tauri::Runtime, M: Manager<R>>(
    manager: &M,
    locale: &str,
) -> tauri::Result<tauri::menu::Menu<R>> {
    let (show_label, avatar_label, safe_mode_label, quit_label) = tray_copy(locale);
    let show = MenuItemBuilder::with_id("show", show_label).build(manager)?;
    let (voice_toggle_label, voice_mute_label) = if locale == "en" {
        ("Start / stop voice", "Mute / unmute microphone")
    } else {
        ("Голосовой режим (вкл/выкл)", "Микрофон (выкл/вкл)")
    };
    let voice_toggle = MenuItemBuilder::with_id("voice-toggle", voice_toggle_label).build(manager)?;
    let voice_mute = MenuItemBuilder::with_id("voice-mute", voice_mute_label).build(manager)?;
    let avatar = MenuItemBuilder::with_id("avatar", avatar_label).build(manager)?;
    let (models_label, tts_label, voice_label, all_label, restore_label) = if locale == "en" {
        (
            "Model unloading",
            "TTS only",
            "Speech models (STT + TTS)",
            "All local models",
            "Restore models",
        )
    } else {
        (
            "Выгрузка моделей",
            "Только TTS",
            "Голосовые модели (STT + TTS)",
            "Все локальные модели",
            "Восстановить модели",
        )
    };
    let models = SubmenuBuilder::new(manager, models_label)
        .enabled(!manager.state::<DesktopState>().runtime().safe_mode)
        .text("models-unload-tts", tts_label)
        .text("models-unload-voice", voice_label)
        .text("models-unload-all", all_label)
        .separator()
        .text("models-restore", restore_label)
        .build()?;
    let safe_mode = MenuItemBuilder::with_id("safe-mode", safe_mode_label).build(manager)?;
    let quit = MenuItemBuilder::with_id("quit", quit_label).build(manager)?;
    MenuBuilder::new(manager)
        .items(&[&show, &voice_toggle, &voice_mute, &avatar, &models, &safe_mode, &quit])
        .build()
}

#[cfg(windows)]
fn move_embedded_avatar_window(
    app: &AppHandle,
    window: usize,
    bounds: &AvatarInAppBounds,
) -> Result<(), String> {
    let parent = app
        .get_webview_window("main")
        .ok_or("Could not find Iris main window")?
        .hwnd()
        .map_err(|error| format!("Could not get Iris native window handle: {error}"))?;
    unsafe {
        let mut position = POINT {
            x: bounds.x,
            y: bounds.y,
        };
        ClientToScreen(parent, &mut position)
            .ok()
            .map_err(|error| format!("Could not map avatar move to screen: {error}"))?;
        SetWindowPos(
            HWND(window as *mut core::ffi::c_void),
            None,
            position.x,
            position.y,
            0,
            0,
            SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
        )
        .map_err(|error| format!("Could not move Unity avatar host: {error}"))?;
    }
    Ok(())
}

#[cfg(windows)]
fn set_embedded_avatar_visibility(window: usize, visible: bool) {
    unsafe {
        let hwnd = HWND(window as *mut core::ffi::c_void);
        let _ = ShowWindowAsync(hwnd, if visible { SW_SHOWNA } else { SW_HIDE });
    }
}

#[cfg(windows)]
fn unity_window_for_process(process_id: u32) -> Option<HWND> {
    struct Search {
        process_id: u32,
        window: Option<HWND>,
    }
    unsafe extern "system" fn visit(window: HWND, lparam: LPARAM) -> BOOL {
        let search = &mut *(lparam.0 as *mut Search);
        let mut owner = 0_u32;
        GetWindowThreadProcessId(window, Some(&mut owner));
        if owner == search.process_id && is_unity_render_window(window) {
            search.window = Some(window);
            return BOOL(0);
        }
        BOOL(1)
    }

    let mut search = Search {
        process_id,
        window: None,
    };
    unsafe {
        // The player starts as a normal tiny top-level window. Its rendering
        // surface is always a UnityWndClass; helper and splash windows are
        // skipped by the class-name check.
        let _ = EnumWindows(Some(visit), LPARAM((&mut search as *mut Search) as isize));
    }
    search.window
}

#[cfg(windows)]
unsafe fn is_unity_render_window(window: HWND) -> bool {
    let mut class_name = [0_u16; 128];
    let length = GetClassNameW(window, &mut class_name);
    if length <= 0 {
        return false;
    }
    let class_name = String::from_utf16_lossy(&class_name[..length as usize]);
    class_name.contains("UnityWndClass")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_information_uses_only_catalogued_links() {
        let source = model_information_url("teratts-v2", "source").unwrap();
        assert!(source.starts_with("https://huggingface.co/TeraSpace/TeraTTSv2/tree/"));
        assert!(source.ends_with("f05ea799094571a3553904a555df3834fb0b963b"));
        assert_eq!(model_information_url("teratts-v2", "terms").unwrap(), "https://huggingface.co/TeraSpace/TeraTTSv2/blob/4c3bf2eb99c148cb657af10bd3bf717befb714c8/LICENSE");
        assert!(model_information_url("https://example.com/", "source").is_err());
        assert!(model_information_url("teratts-v2", "https://example.com/").is_err());
    }

    #[test]
    fn startup_failures_keep_diagnostics_and_closing_cannot_be_revived() {
        let state = DesktopState::new();
        for error in ["Could not create Iris data directory", "Windows Credential Manager is unavailable", "Bundled Neuro Core is missing", "Could not start Neuro Core"] {
            let mut runtime = state.runtime();
            record_core_failure(&mut runtime, error);
            assert_eq!(runtime.core_status, "failed");
            assert_eq!(runtime.core_error.as_deref(), Some(error));
        }
        let mut runtime = state.runtime();
        runtime.core_status = "closing".into();
        record_core_failure(&mut runtime, "late startup failure");
        assert_eq!(runtime.core_status, "closing");
        assert!(runtime.core_error.is_none());
    }

    #[test]
    fn safe_mode_keeps_shell_ownership_and_configures_only_managed_children() {
        let state = DesktopState::new();
        state.enable_safe_mode();
        assert!(state.safe_mode.load(Ordering::SeqCst));
        assert!(state.runtime().safe_mode);
        assert!(state.core.lock().unwrap().is_none());
        assert!(state.avatar.lock().unwrap().is_none());
        let mut command = Command::new("unused-test-core");
        configure_core_command(&mut command, &state.root, &PathBuf::from("qa-profile"), "12345", "qa-token", state.safe_mode.load(Ordering::SeqCst), false);
        let environment: std::collections::HashMap<_, _> = command.get_envs().map(|(key, value)| (key.to_string_lossy().into_owned(), value.map(|value| value.to_string_lossy().into_owned()))).collect();
        assert_eq!(environment["NEUROASIST_SAFE_MODE"].as_deref(), Some("1"));
        assert_eq!(environment["AVATAR_ENABLED"].as_deref(), Some("false"));
        assert_eq!(environment["NEUROASIST_APP_DATA_DIR"].as_deref(), Some("qa-profile"));
    }

    #[test]
    fn production_launch_root_follows_the_packaged_executable() {
        let executable = PathBuf::from("C:/Program Files/Iris/Iris.exe");
        assert_eq!(desktop_launch_root(&executable, false), executable.parent().unwrap());
        assert_ne!(desktop_launch_root(&executable, false), desktop_launch_root(&executable, true));
    }

    #[test]
    fn retired_watchers_cannot_restart_during_maintenance_or_exit() {
        let state = DesktopState::new();
        assert!(state.core_watch_is_current(0));
        state.core_generation.fetch_add(1, Ordering::SeqCst);
        assert!(!state.core_watch_is_current(0));
        assert!(state.core_watch_is_current(1));
        state.closing_requested.store(true, Ordering::SeqCst);
        assert!(!state.core_watch_is_current(1));
        state.closing_requested.store(false, Ordering::SeqCst);
        state.runtime.lock().unwrap().core_status = "closing".into();
        assert!(!state.core_watch_is_current(1));
    }

    #[cfg(windows)]
    #[test]
    fn keyring_uses_persistent_windows_credential_store() {
        assert!(matches!(
            keyring::default::default_credential_builder().persistence(),
            keyring::credential::CredentialPersistence::UntilDelete
        ));
    }

    #[test]
    fn avatar_quality_is_independent_per_placement_and_defaults_safely() {
        let json = r#"{"settings":{"avatar_in_app_quality":"low","avatar_desktop_quality":"high"}}"#;
        assert_eq!(avatar_quality_from_json(json, AvatarPlacement::InApp), "low");
        assert_eq!(avatar_quality_from_json(json, AvatarPlacement::DesktopOverlay), "high");
        for invalid in ["{}", "invalid", r#"{"settings":{"avatar_in_app_quality":null,"avatar_desktop_quality":"ultra"}}"#] {
            assert_eq!(avatar_quality_from_json(invalid, AvatarPlacement::InApp), "high");
            assert_eq!(avatar_quality_from_json(invalid, AvatarPlacement::DesktopOverlay), "medium");
        }
    }

    #[test]
    fn avatar_placement_json_accepts_only_the_embedded_value() {
        assert_eq!(
            avatar_placement_from_json(r#"{"settings":{"avatar_placement":"in_app"}}"#),
            AvatarPlacement::InApp,
        );
        assert_eq!(
            avatar_placement_from_json(r#"{"settings":{"avatar_placement":"desktop_overlay"}}"#),
            AvatarPlacement::DesktopOverlay,
        );
        assert_eq!(
            avatar_placement_from_json("not json"),
            AvatarPlacement::DesktopOverlay
        );
    }

    #[test]
    fn avatar_visibility_defaults_to_enabled_for_existing_settings() {
        assert!(!avatar_overlay_visible_from_json(
            r#"{"settings":{"avatar_overlay_visible":false}}"#
        ));
        assert!(avatar_overlay_visible_from_json(r#"{"settings":{}}"#));
        assert!(!avatar_in_app_visible_from_json(
            r#"{"settings":{"avatar_in_app_visible":false}}"#
        ));
        assert!(avatar_in_app_visible_from_json(r#"{"settings":{}}"#));
    }

    #[test]
    fn avatar_host_revisions_reject_stale_ipc() {
        let state = DesktopState::new();
        assert!(state.accept_in_app_avatar_revision(41).unwrap());
        assert!(state.accept_in_app_avatar_revision(41).unwrap());
        assert!(!state.accept_in_app_avatar_revision(40).unwrap());
        assert!(state.accept_in_app_avatar_revision(42).unwrap());
        assert!(state.accept_in_app_avatar_revision(0).is_err());
    }

    #[test]
    fn avatar_ready_defaults_to_false_at_startup() {
        let state = DesktopState::new();
        let status = state.avatar_host_status().unwrap();
        assert!(!status.ready);
        assert_ne!(status.phase, AvatarLifecyclePhase::Ready);
    }

    #[test]
    fn avatar_backend_requires_explicit_renderer_readiness() {
        let ignored = HashSet::new();
        assert!(!avatar_status_body_has_new_ready_client(
            r#"{"client_count":1,"ready_client_count":0,"clients":[{"client_id":"new","renderer_ready":false}]}"#,
            &ignored,
        ));
        assert!(avatar_status_body_has_new_ready_client(
            r#"{"client_count":1,"ready_client_count":1,"clients":[{"client_id":"new","renderer_ready":true}]}"#,
            &ignored,
        ));
        assert!(!avatar_status_body_has_new_ready_client(
            r#"{"client_count":1}"#,
            &ignored,
        ));
    }

    #[test]
    fn avatar_backend_ignores_ready_clients_from_an_older_process() {
        let ignored = HashSet::from(["stale".to_string()]);
        assert!(!avatar_status_body_has_new_ready_client(
            r#"{"ready_client_count":1,"clients":[{"client_id":"stale","renderer_ready":true}]}"#,
            &ignored,
        ));
        assert!(avatar_status_body_has_new_ready_client(
            r#"{"ready_client_count":2,"clients":[{"client_id":"stale","renderer_ready":true},{"client_id":"fresh","renderer_ready":true}]}"#,
            &ignored,
        ));
    }
}

fn read_api_key() -> Result<Option<String>, String> {
    read_credential(DEEPSEEK_KEYRING_ACCOUNT, "DeepSeek")
}

fn read_coding_api_key() -> Result<Option<String>, String> {
    read_credential(CODING_KEYRING_ACCOUNT, "Coding")
}

fn read_credential(account: &str, label: &str) -> Result<Option<String>, String> {
    match keyring_entry(account)?.get_password() {
        Ok(value) if !value.trim().is_empty() => Ok(Some(value)),
        Ok(_) | Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(format!(
            "Could not read {label} API key from Windows Credential Manager: {error}"
        )),
    }
}

#[derive(Serialize)]
struct CoreCredentials<'a> {
    deepseek_api_key: Option<&'a str>,
    coding_api_key: Option<&'a str>,
    brave_api_key: Option<&'a str>,
    tavily_api_key: Option<&'a str>,
    serper_api_key: Option<&'a str>,
}

fn write_core_credentials(
    child: &mut Child,
    deepseek_api_key: Option<&str>,
    coding_api_key: Option<&str>,
    search_api_keys: &[Option<String>; 3],
) -> Result<(), String> {
    let result = (|| {
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "Neuro Core credential pipe is unavailable".to_owned())?;
        serde_json::to_writer(
            &mut stdin,
            &CoreCredentials {
                deepseek_api_key,
                coding_api_key,
                brave_api_key: search_api_keys[0].as_deref(),
                tavily_api_key: search_api_keys[1].as_deref(),
                serper_api_key: search_api_keys[2].as_deref(),
            },
        )
        .map_err(|error| format!("Could not serialize Neuro Core credentials: {error}"))?;
        stdin
            .write_all(b"\n")
            .and_then(|_| stdin.flush())
            .map_err(|error| format!("Could not deliver Neuro Core credentials: {error}"))
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

fn core_command(root: &PathBuf) -> Result<Command, String> {
    if let Some(executable) = env::var_os("NEUROASIST_CORE_EXECUTABLE") {
        return Ok(Command::new(executable));
    }
    let python = root.join(".venv").join("Scripts").join("python.exe");
    let mut command = Command::new(if python.exists() {
        python
    } else {
        PathBuf::from("python")
    });
    command.args(["-m", "apps.backend.desktop_entry"]);
    Ok(command)
}

fn configure_core_command(
    command: &mut Command,
    root: &PathBuf,
    data_root: &PathBuf,
    port: &str,
    token: &str,
    safe_mode: bool,
    avatar_enabled: bool,
) {
    #[cfg(windows)] {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command
        .current_dir(root)
        .stdin(Stdio::piped())
        .env_remove("DEEPSEEK_API_KEY")
        .env_remove("CODING_API_KEY")
        .env("NEUROASIST_PORT", port)
        .env("NEUROASIST_DESKTOP_TOKEN", token)
        .env("NEUROASIST_CREDENTIALS_STDIN", "1")
        .env("NEUROASIST_APP_DATA_DIR", data_root)
        .env("PYTHONUTF8", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .env(
            "SQLITE_PATH",
            data_root.join("data").join("neuroasist.sqlite3"),
        )
        .env("VOICE_AUDIO_DIR", data_root.join("data").join("audio"))
        .env("LOG_TO_FILE", "true")
        .env("LOG_FILE_PATH", data_root.join("logs").join("app.log"))
        .env("NEUROASIST_SAFE_MODE", if safe_mode { "1" } else { "0" })
        .env(
            "AVATAR_ENABLED",
            if avatar_enabled { "true" } else { "false" },
        );
    if !cfg!(debug_assertions) {
        command.env("NEUROASIST_MANAGED_MODELS", "1");
    }
}

fn core_health_is_ready(runtime: &DesktopRuntime) -> bool {
    core_request(runtime, "GET", "/health").is_ok()
}

fn avatar_backend_status_body(runtime: &DesktopRuntime) -> Option<String> {
    let address = runtime.api_base_url.trim_start_matches("http://");
    let Ok(mut stream) = TcpStream::connect(address) else {
        return None;
    };
    if stream
        .set_read_timeout(Some(Duration::from_millis(600)))
        .is_err()
    {
        return None;
    }
    let request = format!(
        "GET /avatar/status HTTP/1.1\r\nHost: {address}\r\nX-NeuroAsist-Token: {}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
        runtime.api_token
    );
    if stream.write_all(request.as_bytes()).is_err() {
        return None;
    }
    let mut response = String::new();
    if stream.read_to_string(&mut response).is_err() {
        return None;
    }
    if !response.starts_with("HTTP/1.1 2") {
        return None;
    }
    response
        .find("\r\n\r\n")
        .map(|body_start| response[body_start + 4..].to_string())
}

fn avatar_backend_client_ids(runtime: &DesktopRuntime) -> HashSet<String> {
    avatar_backend_status_body(runtime)
        .map(|body| avatar_status_body_client_ids(&body))
        .unwrap_or_default()
}

fn avatar_backend_has_new_ready_client(
    runtime: &DesktopRuntime,
    ignored_client_ids: &HashSet<String>,
) -> bool {
    avatar_backend_status_body(runtime)
        .is_some_and(|body| avatar_status_body_has_new_ready_client(&body, ignored_client_ids))
}

fn avatar_status_body_ready_client_ids(body: &str) -> HashSet<String> {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|value| {
            value
                .get("clients")
                .and_then(|clients| clients.as_array())
                .cloned()
        })
        .unwrap_or_default()
        .into_iter()
        .filter(|client| {
            client
                .get("renderer_ready")
                .and_then(|ready| ready.as_bool())
                .unwrap_or(false)
        })
        .filter_map(|client| {
            client
                .get("client_id")
                .and_then(|client_id| client_id.as_str())
                .map(str::to_owned)
        })
        .collect()
}

fn avatar_status_body_client_ids(body: &str) -> HashSet<String> {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|value| {
            value
                .get("clients")
                .and_then(|clients| clients.as_array())
                .cloned()
        })
        .unwrap_or_default()
        .into_iter()
        .filter_map(|client| {
            client
                .get("client_id")
                .and_then(|client_id| client_id.as_str())
                .map(str::to_owned)
        })
        .collect()
}

fn avatar_status_body_has_new_ready_client(
    body: &str,
    ignored_client_ids: &HashSet<String>,
) -> bool {
    avatar_status_body_ready_client_ids(body)
        .iter()
        .any(|client_id| !ignored_client_ids.contains(client_id))
}

fn core_shutdown_request(runtime: &DesktopRuntime) -> Result<(), String> {
    core_request(runtime, "POST", "/internal/shutdown")
}

fn core_request(runtime: &DesktopRuntime, method: &str, path: &str) -> Result<(), String> {
    let address = runtime.api_base_url.trim_start_matches("http://");
    let mut stream = TcpStream::connect(address).map_err(|error| error.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(1)))
        .map_err(|error| error.to_string())?;
    let request = format!("{method} {path} HTTP/1.1\r\nHost: {address}\r\nX-NeuroAsist-Token: {}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n", runtime.api_token);
    stream
        .write_all(request.as_bytes())
        .map_err(|error| error.to_string())?;
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .map_err(|error| error.to_string())?;
    if response.starts_with("HTTP/1.1 2") {
        Ok(())
    } else {
        Err(response.lines().next().unwrap_or("No HTTP response").into())
    }
}

fn core_request_json(
    runtime: &DesktopRuntime,
    method: &str,
    path: &str,
) -> Result<serde_json::Value, String> {
    let address = runtime.api_base_url.trim_start_matches("http://");
    let mut stream = TcpStream::connect(address).map_err(|error| error.to_string())?;
    let timeout = Some(Duration::from_secs(30));
    stream
        .set_read_timeout(timeout)
        .map_err(|error| error.to_string())?;
    stream
        .set_write_timeout(timeout)
        .map_err(|error| error.to_string())?;
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {address}\r\nX-NeuroAsist-Token: {}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
        runtime.api_token
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|error| error.to_string())?;
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .map_err(|error| error.to_string())?;
    let (headers, body) = response
        .split_once("\r\n\r\n")
        .ok_or("Invalid voice model response")?;
    let status_line = headers.lines().next().unwrap_or("No HTTP response");
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| status_line.to_owned())?;
    if !(200..300).contains(&status) {
        let detail = serde_json::from_str::<serde_json::Value>(body)
            .ok()
            .and_then(|payload| {
                payload
                    .get("detail")
                    .or_else(|| payload.get("error"))
                    .map(|detail| {
                        detail
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| detail.to_string())
                    })
            });
        return Err(detail.unwrap_or_else(|| status_line.to_owned()));
    }
    serde_json::from_str(body).map_err(|error| format!("Invalid voice model response: {error}"))
}

fn avatar_overlay_visibility_request(
    runtime: &DesktopRuntime,
    visible: bool,
) -> Result<(), String> {
    let address = runtime.api_base_url.trim_start_matches("http://");
    let mut stream = TcpStream::connect(address).map_err(|error| error.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(1)))
        .map_err(|error| error.to_string())?;
    let body = format!(r#"{{"visible":{visible}}}"#);
    let request = format!("PUT /avatar/overlay HTTP/1.1\r\nHost: {address}\r\nX-NeuroAsist-Token: {}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", runtime.api_token, body.len());
    stream
        .write_all(request.as_bytes())
        .map_err(|error| error.to_string())?;
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .map_err(|error| error.to_string())?;
    if response.starts_with("HTTP/1.1 2") {
        Ok(())
    } else {
        Err(response.lines().next().unwrap_or("No HTTP response").into())
    }
}

fn avatar_in_app_visibility_request(runtime: &DesktopRuntime, visible: bool) -> Result<(), String> {
    let address = runtime.api_base_url.trim_start_matches("http://");
    let mut stream = TcpStream::connect(address).map_err(|error| error.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(1)))
        .map_err(|error| error.to_string())?;
    let body = format!(r#"{{"avatar_in_app_visible":{visible}}}"#);
    let request = format!("PATCH /settings/runtime HTTP/1.1\r\nHost: {address}\r\nX-NeuroAsist-Token: {}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", runtime.api_token, body.len());
    stream
        .write_all(request.as_bytes())
        .map_err(|error| error.to_string())?;
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .map_err(|error| error.to_string())?;
    if response.starts_with("HTTP/1.1 2") {
        Ok(())
    } else {
        Err(response.lines().next().unwrap_or("No HTTP response").into())
    }
}

fn avatar_sleep_request(runtime: &DesktopRuntime, sleep: bool) -> Result<(), String> {
    let address = runtime.api_base_url.trim_start_matches("http://");
    let mut stream = TcpStream::connect(address).map_err(|error| error.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_millis(500)))
        .map_err(|error| error.to_string())?;
    let body = format!(r#"{{"sleep":{sleep}}}"#);
    let request = format!("POST /avatar/sleep HTTP/1.1\r\nHost: {address}\r\nX-NeuroAsist-Token: {}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", runtime.api_token, body.len());
    stream
        .write_all(request.as_bytes())
        .map_err(|error| error.to_string())?;
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .map_err(|error| error.to_string())?;
    if response.starts_with("HTTP/1.1 2") {
        Ok(())
    } else {
        Err(response.lines().next().unwrap_or("No HTTP response").into())
    }
}
