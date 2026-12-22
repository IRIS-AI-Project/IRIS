//! Positions the transparent desktop host and, in the 3D profile, the Unity window.
use crate::DesktopState;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Condvar, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindowBuilder,
};

#[path = "desktop_avatar_physics.rs"]
mod physics;
#[cfg(windows)]
#[path = "desktop_avatar_surfaces.rs"]
mod surfaces;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}
impl Rect {
    fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.width && y < self.y + self.height
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Layout {
    pub monitor: String,
    pub x_ratio: f64,
    pub y_ratio: f64,
    pub height_dip: f64,
}
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Monitor {
    pub id: String,
    pub name: String,
    pub area: Rect,
    pub bounds: Rect,
    pub scale: f64,
    pub primary: bool,
}

#[derive(Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    pub visible: bool,
    pub always_on_top: bool,
    pub locked: bool,
    pub desktop_mode: String,
    pub layouts: HashMap<String, Layout>,
    pub monitor: String,
    pub x: f64,
    pub y: f64,
    pub height: f64,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            visible: true,
            always_on_top: true,
            locked: false,
            desktop_mode: if cfg!(feature = "unity-avatar") { "waist" } else { "full_body" }.into(),
            layouts: HashMap::new(),
            monitor: "primary".into(),
            x: 80.,
            y: 80.,
            height: 720.,
        }
    }
}

#[derive(Clone, Serialize, PartialEq)]
pub struct Geometry {
    pub desktop_mode: String,
    pub monitor: Monitor,
    pub rect: Rect,
    pub layout: Layout,
    pub transforming: bool,
    pub commit: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub physics: Option<PhysicsView>,
}

#[derive(Clone, Copy, Serialize, PartialEq)]
pub struct PhysicsView {
    pub pose: physics::Pose,
    pub facing_left: bool,
    pub ground_offset: f64,
    pub angle: f64,
    pub viewport: Rect,
    pub scale: f64,
}
#[derive(Clone)]
struct Gesture {
    kind: String,
    cursor: (f64, f64),
    rect: Rect,
}
#[derive(Default)]
struct Inner {
    config: Config,
    geometry: Option<Geometry>,
    regions: Vec<Rect>,
    gesture: Option<Gesture>,
    window: Option<usize>,
    active: bool,
    click_through: Option<bool>,
    hovered: Option<bool>,
    last_cursor: Option<(f64, f64)>,
    topology: Vec<Monitor>,
    last_topology_check: Option<Instant>,
    last_foreground: Option<usize>,
    physics: Option<physics::Body>,
    floors: Vec<physics::Surface>,
    window_edges: Vec<physics::Surface>,
    tracked_bounds: Option<(usize, Rect)>,
    screen_bounds: Vec<Rect>,
    work_areas: Vec<Rect>,
    motion_origin: Option<Instant>,
    last_step: Option<Instant>,
    last_edge_scan: Option<Instant>,
    conversation_active: bool,
}
#[derive(Default)]
pub struct DesktopAvatarState {
    inner: Mutex<Inner>,
    polling: AtomicBool,
    wake_polling: Condvar,
}

#[cfg(windows)]
fn monitor_identity(device: &str) -> (String, String) {
    use windows::{
        core::PCWSTR,
        Win32::{
            Graphics::Gdi::{EnumDisplayDevicesW, DISPLAY_DEVICEW},
            UI::WindowsAndMessaging::EDD_GET_DEVICE_INTERFACE_NAME,
        },
    };
    let wide: Vec<u16> = device.encode_utf16().chain(Some(0)).collect();
    let mut display = DISPLAY_DEVICEW::default();
    display.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
    if unsafe {
        EnumDisplayDevicesW(
            PCWSTR(wide.as_ptr()),
            0,
            &mut display,
            EDD_GET_DEVICE_INTERFACE_NAME,
        )
    }
    .as_bool()
    {
        let read = |chars: &[u16]| {
            String::from_utf16_lossy(
                &chars[..chars.iter().position(|&c| c == 0).unwrap_or(chars.len())],
            )
        };
        let id = read(&display.DeviceID);
        let label = read(&display.DeviceString);
        if !id.is_empty() {
            return (
                id,
                if label.is_empty() {
                    device.into()
                } else {
                    label
                },
            );
        }
    }
    (device.into(), device.into())
}
#[cfg(not(windows))]
fn monitor_identity(device: &str) -> (String, String) {
    (device.into(), device.into())
}

pub fn monitors(app: &AppHandle) -> Result<Vec<Monitor>, String> {
    let primary = app
        .primary_monitor()
        .map_err(|e| e.to_string())?
        .map(|m| m.position().to_owned());
    Ok(app
        .available_monitors()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|m| {
            let a = m.work_area();
            let name = m
                .name()
                .cloned()
                .unwrap_or_else(|| format!("{}:{}", a.position.x, a.position.y));
            let (id, name) = monitor_identity(&name);
            Monitor {
                id,
                name,
                scale: m.scale_factor(),
                primary: primary.as_ref() == Some(m.position()),
                bounds: Rect {
                    x: m.position().x as f64,
                    y: m.position().y as f64,
                    width: m.size().width as f64,
                    height: m.size().height as f64,
                },
                area: Rect {
                    x: a.position.x as f64,
                    y: a.position.y as f64,
                    width: a.size.width as f64,
                    height: a.size.height as f64,
                },
            }
        })
        .collect())
}

fn ratio(value: f64, available: f64) -> f64 {
    if available > 0. {
        (value / available).clamp(0., 1.)
    } else {
        0.
    }
}
// Pixel dimensions match the 96×144 source drawn at 2× and the 74-row waist crop.
const SPRITE_WIDTH: f64 = 192.;
const SPRITE_FULL_HEIGHT: f64 = 288.;
const SPRITE_WAIST_HEIGHT: f64 = 148.;

fn uses_physics(config: &Config) -> bool {
    cfg!(windows) && !cfg!(feature = "unity-avatar") && config.desktop_mode == "full_body"
}

#[cfg(windows)]
fn set_physics_topology(inner: &mut Inner) {
    inner.screen_bounds = inner.topology.iter().map(|m| m.bounds).collect();
    inner.work_areas = inner.topology.iter().map(|m| m.area).collect();
    inner.floors = surfaces::floors(&inner.topology);
    inner.window_edges.clear();
    inner.tracked_bounds = None;
    inner.last_edge_scan = None;
}

#[cfg(windows)]
fn physics_geometry(inner: &mut Inner, scale: f64) -> bool {
    let (Some(body), Some(mut g)) = (&mut inner.physics, inner.geometry.clone()) else {
        return false;
    };
    let Some(first) = inner.topology.first() else {
        return false;
    };
    let (left, top, right, bottom) = inner.topology.iter().fold(
        (first.bounds.x, first.bounds.y, first.bounds.x, first.bounds.y),
        |(l, t, r, b), m| (l.min(m.bounds.x), t.min(m.bounds.y),
            r.max(m.bounds.x + m.bounds.width), b.max(m.bounds.y + m.bounds.height)),
    );
    let viewport = Rect { x: left, y: top, width: right - left, height: bottom - top };
    let (x, y) = body.foot();
    let center = body.center();
    if let Some(m) = inner.topology.iter().find(|m| m.bounds.contains(center.0, center.1)) {
        g.monitor = m.clone();
    } else if let Some(m) = inner.topology.iter().find(|m| m.primary) {
        g.monitor = m.clone();
    } else {
        g.monitor = first.clone();
    }
    g.rect.x = x - g.rect.width / 2.;
    g.rect.y = y - g.rect.height;
    g.transforming = body.pose == physics::Pose::Held;
    g.commit = body.needs_commit && !body.moving();
    if g.commit {
        let area = g.monitor.area;
        g.layout = Layout {
            monitor: g.monitor.id.clone(),
            x_ratio: ratio(g.rect.x - area.x, area.width - g.rect.width),
            y_ratio: ratio(g.rect.y - area.y, area.height - g.rect.height),
            height_dip: g.rect.height / g.monitor.scale,
        };
        inner.config.layouts.insert(g.desktop_mode.clone(), g.layout.clone());
        body.needs_commit = false;
    }
    g.physics = Some(PhysicsView { pose: body.pose, facing_left: body.facing_left, ground_offset: body.ground_offset(), angle: body.angle, viewport, scale });
    let changed = inner.geometry.as_ref() != Some(&g);
    inner.geometry = Some(g);
    changed
}

fn aspect(mode: &str) -> f64 {
    if !cfg!(feature = "unity-avatar") {
        return SPRITE_WIDTH / if mode == "full_body" { SPRITE_FULL_HEIGHT } else { SPRITE_WAIST_HEIGHT };
    }
    if mode == "full_body" {
        0.58
    } else {
        0.88
    }
}

pub fn resolve(config: &Config, monitors: &[Monitor]) -> Option<Geometry> {
    let saved = config.layouts.get(&config.desktop_mode);
    let requested = saved.map(|s| s.monitor.as_str()).unwrap_or(&config.monitor);
    let monitor = monitors
        .iter()
        .find(|m| m.id == requested)
        .or_else(|| monitors.iter().find(|m| m.primary))
        .or_else(|| monitors.first())?
        .clone();
    let a = monitor.area;
    let default_height = if !cfg!(feature = "unity-avatar") {
        SPRITE_WIDTH / aspect(&config.desktop_mode) / monitor.scale
    } else if config.desktop_mode == "full_body" {
        a.height * 0.7 / monitor.scale
    } else {
        config.height / monitor.scale
    };
    let mut layout = saved.cloned().unwrap_or_else(|| Layout {
        monitor: monitor.id.clone(),
        x_ratio: ratio(
            config.x - a.x,
            a.width - default_height * monitor.scale * aspect(&config.desktop_mode),
        ),
        y_ratio: 1.,
        height_dip: default_height,
    });
    layout.monitor = monitor.id.clone();
    if cfg!(feature = "unity-avatar") {
        layout.height_dip = layout.height_dip.clamp(160., (a.height / monitor.scale).max(160.));
    }
    let height = if cfg!(feature = "unity-avatar") {
        (layout.height_dip * monitor.scale).min(a.height)
    } else {
        (default_height * monitor.scale).min(a.height)
    };
    let width = (height * aspect(&config.desktop_mode)).min(a.width);
    let mut rect = Rect {
        x: a.x + layout.x_ratio.clamp(0., 1.) * (a.width - width),
        y: a.y
            + if config.desktop_mode == "waist" {
                a.height - height
            } else {
                layout.y_ratio.clamp(0., 1.) * (a.height - height)
            },
        width,
        height,
    };
    if !cfg!(feature = "unity-avatar") {
        rect.x = rect.x.round();
        rect.y = rect.y.round();
    }
    Some(Geometry {
        desktop_mode: config.desktop_mode.clone(),
        monitor,
        rect,
        layout,
        transforming: false,
        commit: false,
        physics: None,
    })
}

pub fn create_host(app: &AppHandle) -> Result<(), String> {
    if app.get_webview_window("desktop_avatar").is_none() {
        let data_dir = crate::webview_data_dir(&app.state::<DesktopState>().root);
        let bootstrap = format!("window.__NEUROASIST_DESKTOP_CONFIG__ = {}; window.__IRIS_VIEW__ = 'desktop-avatar'; document.addEventListener('DOMContentLoaded', () => document.body.classList.add('desktop-avatar-body'));",
            serde_json::to_string(&app.state::<DesktopState>().runtime()).map_err(|e| e.to_string())?);
        let builder = WebviewWindowBuilder::new(app, "desktop_avatar", WebviewUrl::App("index.html".into()))
            .data_directory(data_dir);
        let host = builder
            .title("Iris")
            .decorations(false)
            .transparent(true)
            .background_color(tauri::window::Color(0, 0, 0, 0))
            .shadow(false)
            .skip_taskbar(true)
            .resizable(false)
            .zoom_hotkeys_enabled(false)
            .visible(false)
            .focused(false)
            .always_on_top(true)
            .initialization_script(&bootstrap)
            .build()
            .map_err(|e| e.to_string())?;
        host.set_ignore_cursor_events(true).map_err(|e| e.to_string())?;
        crate::text_editor::watch_editor_source(&host)?;
    }
    let state = app.state::<DesktopAvatarState>();
    let reactivated = {
        let mut inner = state.inner.lock().unwrap();
        let was_active = inner.active;
        inner.active = true;
        !was_active
    };
    state.wake_polling.notify_one();
    if reactivated && !cfg!(feature = "unity-avatar") {
        let _ = app.emit_to("desktop_avatar", "desktop-avatar-reactivated", ());
    }
    if !state.polling.swap(true, Ordering::SeqCst) {
        let app = app.clone();
        thread::spawn(move || {
            #[cfg(windows)]
            let mut watch = surfaces::WindowWatch::default();
            loop {
                let state = app.state::<DesktopAvatarState>();
                if app.get_webview_window("desktop_avatar").is_none() {
                    state.polling.store(false, Ordering::SeqCst);
                    break;
                }
                {
                    let mut inner = state.inner.lock().unwrap();
                    while !inner.active || !inner.config.visible {
                        #[cfg(windows)]
                        watch.track(None);
                        inner = state.wake_polling.wait(inner).unwrap();
                    }
                }
                let started = Instant::now();
                tick(&app);
                let (delay, tracked_window) = {
                    let inner = state.inner.lock().unwrap();
                    let body = inner.physics.as_ref();
                    if body.is_some_and(physics::Body::moving) {
                        (14, None)
                    } else if inner.gesture.is_some() {
                        (16, None)
                    } else {
                        (50, body.and_then(physics::Body::tracked_window))
                    }
                };
                let remaining = Duration::from_millis(delay).saturating_sub(started.elapsed());
                #[cfg(windows)]
                {
                    watch.track(tracked_window);
                    watch.wait(remaining);
                }
                #[cfg(not(windows))]
                thread::sleep(remaining);
            }
        });
    }
    Ok(())
}

pub fn visible_geometry(app: &AppHandle) -> Option<Geometry> {
    let state = app.state::<DesktopAvatarState>();
    let inner = state.inner.lock().ok()?;
    if inner.active && inner.config.visible && (!cfg!(feature = "unity-avatar") || inner.window.is_some()) {
        inner.geometry.clone()
    } else {
        None
    }
}

pub fn detach(app: &AppHandle) {
    let state = app.state::<DesktopAvatarState>();
    {
        let mut inner = state.inner.lock().unwrap();
        inner.active = false;
        inner.window = None;
        inner.gesture = None;
        inner.physics = None;
        inner.regions.clear();
        inner.click_through = None;
        inner.hovered = None;
        inner.last_cursor = None;
        inner.last_foreground = None;
    }
    if let Some(host) = app.get_webview_window("desktop_avatar") {
        let _ = host.emit("text-editor-close-requested", ());
        let _ = host.emit("desktop-avatar-render-visible", false);
        let _ = host.hide();
    }
}

pub fn attach(app: &AppHandle, window: usize) -> Result<(), String> {
    crate::attach_native_avatar_window(app, window, "desktop_avatar")?;
    app.state::<DesktopAvatarState>()
        .inner
        .lock()
        .unwrap()
        .window = Some(window);
    apply(app)
}

#[cfg(windows)]
fn maintain_native_z_order(
    host: windows::Win32::Foundation::HWND,
    avatar: windows::Win32::Foundation::HWND,
    always_on_top: bool,
    foreground_changed: bool,
) -> Result<bool, String> {
    use windows::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        if !IsWindow(Some(host)).as_bool() || !IsWindow(Some(avatar)).as_bool() {
            return Ok(false);
        }
        // Tauri's is_always_on_top() reads cached window flags. Windows can
        // demote an owned popup and its owner without updating that cache.
        let is_topmost =
            |window| GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
        let repair = is_topmost(host) != always_on_top || is_topmost(avatar) != always_on_top;
        if !repair && !(always_on_top && foreground_changed) {
            return Ok(false);
        }
        // Restore the owner first, then Unity above it. Reassert on app
        // switches too: another topmost app can cover a still-topmost avatar.
        // Never activate, move, resize, or show either window here.
        for window in [host, avatar] {
            SetWindowPos(
                window,
                Some(if always_on_top {
                    HWND_TOPMOST
                } else {
                    HWND_NOTOPMOST
                }),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER,
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(true)
    }
}

#[cfg(windows)]
fn maintain_z_order(app: &AppHandle) {
    use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::GetForegroundWindow};
    let foreground = unsafe { GetForegroundWindow() }.0 as usize;
    let state = app.state::<DesktopAvatarState>();
    let (window, always_on_top, foreground_changed) = {
        let inner = state.inner.lock().unwrap();
        if !inner.active || !inner.config.visible {
            return;
        }
        let Some(window) = inner.window else { return };
        (
            window,
            inner.config.always_on_top,
            inner.last_foreground != Some(foreground),
        )
    };
    let Some(host) = app.get_webview_window("desktop_avatar") else {
        return;
    };
    let Ok(host) = host.hwnd() else { return };
    // Release the controller mutex before cross-thread native window calls.
    if maintain_native_z_order(
        host,
        HWND(window as *mut _),
        always_on_top,
        foreground_changed,
    )
    .is_ok()
    {
        state.inner.lock().unwrap().last_foreground = Some(foreground);
    }
}

fn apply(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<DesktopAvatarState>();
    // Native Tauri operations can wait for the UI thread. Never hold the
    // controller mutex while dispatching: an IPC handler may need that mutex.
    let (config, geometry, window, active) = {
        let inner = state.inner.lock().unwrap();
        (
            inner.config.clone(),
            inner.geometry.clone(),
            inner.window,
            inner.active,
        )
    };
    if !active {
        return Ok(());
    }
    let Some(g) = geometry.as_ref() else {
        return Ok(());
    };
    let Some(host) = app.get_webview_window("desktop_avatar") else {
        return Ok(());
    };
    let a = g.physics.map_or(g.monitor.area, |p| p.viewport);
    // Host coordinates are physical; React receives only monitor-local DIPs.
    if host.outer_position().ok() != Some(PhysicalPosition::new(a.x as i32, a.y as i32)) {
        host.set_position(PhysicalPosition::new(a.x as i32, a.y as i32))
            .map_err(|e| e.to_string())?;
    }
    if host.inner_size().ok() != Some(PhysicalSize::new(a.width as u32, a.height as u32)) {
        host.set_size(PhysicalSize::new(a.width as u32, a.height as u32))
            .map_err(|e| e.to_string())?;
    }
    if host.is_always_on_top().ok() != Some(config.always_on_top) {
        host.set_always_on_top(config.always_on_top)
            .map_err(|e| e.to_string())?;
    }
    let show = config.visible && (!cfg!(feature = "unity-avatar") || window.is_some());
    if host.is_visible().ok() != Some(show) {
        let _ = host.emit("desktop-avatar-render-visible", show);
        // Keep the native window and WebView2 visibility lifecycle aligned.
        if show {
            let _ = host.show();
        } else {
            let _ = host.emit("text-editor-close-requested", ());
            let _ = host.hide();
        }
    }
    #[cfg(windows)]
    if let Some(window) = window {
        use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};
        let r = g.rect;
        unsafe {
            SetWindowPos(
                HWND(window as *mut _),
                Some(if config.always_on_top {
                    HWND_TOPMOST
                } else {
                    HWND_NOTOPMOST
                }),
                r.x.round() as i32,
                r.y.round() as i32,
                r.width.round() as i32,
                r.height.round() as i32,
                SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE,
            )
            .map_err(|e| e.to_string())?;
            let _ = ShowWindowAsync(
                HWND(window as *mut _),
                if show { SW_SHOWNA } else { SW_HIDE },
            );
        }
    }
    let mut rendered = g.clone();
    if let (Some(physics), Ok(scale)) = (&mut rendered.physics, host.scale_factor()) {
        physics.scale = scale;
    }
    app.emit_to("desktop_avatar", "desktop-avatar-geometry", rendered)
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn tick(app: &AppHandle) {
    #[cfg(windows)]
    {
        use windows::Win32::{
            Foundation::POINT,
            UI::{
                Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON},
                WindowsAndMessaging::GetCursorPos,
            },
        };
        let state = app.state::<DesktopAvatarState>();
        // Monitor enumeration may dispatch to the event loop too.
        let now = Instant::now();
        let (active, check_topology, physics_enabled, check_edges, tracked_window, tracked_bounds, topology) = {
            let inner = state.inner.lock().unwrap();
            let tracked_window = inner.physics.as_ref().and_then(physics::Body::tracked_window);
            let search_edges = inner.physics.as_ref().map_or(true, physics::Body::moving);
            let scan_delay = (tracked_window.is_none() && search_edges).then_some(68);
            (
                inner.active && inner.config.visible,
                inner.last_topology_check.map_or(true, |last| last.elapsed() > Duration::from_millis(750))
                    && inner.gesture.is_none(),
                uses_physics(&inner.config),
                scan_delay.is_some_and(|delay| inner.last_edge_scan.map_or(true,
                    |last| last.elapsed() >= Duration::from_millis(delay))),
                tracked_window,
                inner.tracked_bounds.filter(|(id, _)| Some(*id) == tracked_window).map(|(_, rect)| rect),
                inner.topology.clone(),
            )
        };
        if !active {
            return;
        }
        crate::text_editor::poll_avatar_source(app);
        // Z-order maintenance must run even when geometry and cursor stay still.
        maintain_z_order(app);
        let mut point = POINT::default();
        if unsafe { GetCursorPos(&mut point) }.is_err() {
            return;
        }
        // Display enumeration can dispatch to the UI thread. Use the cached
        // topology during gestures instead of doing this for every frame.
        let displays = if check_topology {
            monitors(app).ok()
        } else {
            None
        };
        let host = physics_enabled.then(|| app.get_webview_window("desktop_avatar")).flatten();
        let scale = host.as_ref().and_then(|host| host.scale_factor().ok()).unwrap_or(1.);
        let overlay = host.as_ref().and_then(|host| host.hwnd().ok());
        let monitors = displays.as_deref().filter(|next| !next.is_empty()).unwrap_or(&topology);
        let full_scan = check_edges || monitors != topology;
        let edges = overlay.filter(|_| full_scan).map(|hwnd| surfaces::window_edges(monitors, hwnd));
        let tracked_hwnd = tracked_window.map(|id| windows::Win32::Foundation::HWND(id as *mut _));
        let tracker = overlay.zip(tracked_hwnd).map(|(overlay, hwnd)| {
            surfaces::moved_window_edges(overlay, hwnd, if full_scan { None } else { tracked_bounds })
        });
        let mut inner = state.inner.lock().unwrap();
        if !inner.active || !inner.config.visible {
            return;
        }
        let pressed = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } < 0;
        let mut changed = false;
        let old_viewport = inner.geometry.as_ref().and_then(|g| g.physics.map(|p| p.viewport));
        if check_topology {
            inner.last_topology_check = Some(now);
            if let Some(displays) = displays {
                if !displays.is_empty() && inner.topology != displays {
                    inner.topology = displays;
                    set_physics_topology(&mut inner);
                    if !uses_physics(&inner.config) {
                        inner.geometry = resolve(&inner.config, &inner.topology);
                    }
                    changed = true;
                }
            }
        }
        if uses_physics(&inner.config) && inner.geometry.is_some() {
            if let Some(edges) = edges {
                inner.window_edges = edges;
                inner.last_edge_scan = Some(now);
            }
            if let Some((id, update)) = tracked_window.zip(tracker) {
                match update {
                    surfaces::WindowEdgesUpdate::Unchanged => {}
                    surfaces::WindowEdgesUpdate::Unavailable => {
                        inner.tracked_bounds = None;
                        inner.window_edges.retain(|s| s.id != physics::SurfaceId::Window(id));
                    }
                    surfaces::WindowEdgesUpdate::Changed { bounds, edge } => {
                        inner.tracked_bounds = Some((id, bounds));
                        inner.window_edges.retain(|s| s.id != physics::SurfaceId::Window(id));
                        inner.window_edges.push(edge);
                    }
                }
            }
            let elapsed = inner.last_step.replace(now).map_or(0., |last| now.saturating_duration_since(last).as_secs_f64());
            let time = now.saturating_duration_since(*inner.motion_origin.get_or_insert(now)).as_secs_f64();
            let Inner { physics, geometry, floors, window_edges, screen_bounds, work_areas, .. } = &mut *inner;
            let rect = geometry.as_ref().unwrap().rect;
            let margin = rect.width * 0.40;
            let supports: Vec<_> = floors.iter().chain(window_edges.iter()).copied().collect();
            let body = physics.get_or_insert_with(|| physics::Body::new(
                (rect.x + rect.width / 2., rect.y + rect.height), rect.width, rect.height, &supports,
            ));
            body.recover(screen_bounds, work_areas, margin);
            if body.pose == physics::Pose::Held {
                body.hand(time, elapsed, (point.x as f64, point.y as f64), pressed, &supports);
            } else {
                body.step(time, elapsed, screen_bounds, &supports, margin);
            }
            if tracked_window.is_some() && body.tracked_window() != tracked_window {
                inner.window_edges.clear();
                inner.tracked_bounds = None;
                inner.last_edge_scan = None;
            }
            changed |= physics_geometry(&mut inner, scale);
        }
        let gesture_displays = inner.topology.clone();
        if let (Some(gesture), Some(mut g)) = (inner.gesture.clone(), inner.geometry.clone()) {
            let dx = point.x as f64 - gesture.cursor.0;
            let dy = point.y as f64 - gesture.cursor.1;
            if gesture.kind == "resize" {
                let a = aspect(&g.desktop_mode);
                let desired =
                    (gesture.rect.height + (dx * a - dy) / (a * a + 1.)) / g.monitor.scale;
                g.layout.height_dip = desired.clamp(160., g.monitor.area.height / g.monitor.scale);
                // Keep the bottom centre still during proportional resizing.
                let h = g.layout.height_dip * g.monitor.scale;
                let w = h * aspect(&g.desktop_mode);
                g.layout.x_ratio = ratio(
                    gesture.rect.x + gesture.rect.width / 2. - w / 2. - g.monitor.area.x,
                    g.monitor.area.width - w,
                );
                g.layout.y_ratio = ratio(
                    gesture.rect.y + gesture.rect.height - h - g.monitor.area.y,
                    g.monitor.area.height - h,
                );
            } else {
                let x = gesture.rect.x + dx;
                let y = gesture.rect.y + dy;
                if !cfg!(feature = "unity-avatar") || g.desktop_mode == "full_body" {
                    if let Some(next) = gesture_displays
                        .iter()
                        .find(|m| m.area.contains(point.x as f64, point.y as f64))
                    {
                        g.monitor = next.clone();
                    }
                }
                let h = if cfg!(feature = "unity-avatar") {
                    (g.layout.height_dip * g.monitor.scale).min(g.monitor.area.height)
                } else {
                    g.rect.height
                };
                let w = h * aspect(&g.desktop_mode);
                g.layout.x_ratio = ratio(x - g.monitor.area.x, g.monitor.area.width - w);
                g.layout.y_ratio = if g.desktop_mode == "waist" {
                    1.
                } else {
                    ratio(y - g.monitor.area.y, g.monitor.area.height - h)
                };
            }
            g.layout.monitor = g.monitor.id.clone();
            inner
                .config
                .layouts
                .insert(g.desktop_mode.clone(), g.layout);
            if let Some(mut next) = resolve(&inner.config, &[g.monitor]) {
                next.transforming = pressed;
                next.commit = !pressed;
                if inner.geometry.as_ref() != Some(&next) {
                    inner.geometry = Some(next);
                    changed = true;
                }
            }
            if !pressed {
                inner.gesture = None;
            }
        }
        let mut hover_event = None;
        let mut cursor_event = None;
        let mut click_through_event = None;
        if let Some(g) = inner.geometry.as_ref() {
            let (viewport, scale) = g.physics.map_or((g.monitor.area, g.monitor.scale), |p| (p.viewport, p.scale));
            let x = (point.x as f64 - viewport.x) / scale;
            let y = (point.y as f64 - viewport.y) / scale;
            let cursor = (point.x as f64, point.y as f64);
            let over_avatar = inner.physics.as_ref().map_or_else(
                || g.rect.contains(cursor.0, cursor.1), |body| body.hit(cursor),
            );
            let held = g.physics.is_some_and(|p| p.pose == physics::Pose::Held);
            let interactive = held || inner.gesture.is_some()
                || g.physics.is_some() && !inner.config.locked && over_avatar
                || inner.regions.iter().any(|r| r.contains(x, y));
            let hovered = interactive || over_avatar;
            if inner.hovered != Some(hovered) {
                inner.hovered = Some(hovered);
                hover_event = Some(hovered);
            }
            if hovered || inner.gesture.is_some() {
                let moved = inner
                    .last_cursor
                    .map_or(true, |(lx, ly)| (x - lx).abs() >= 4. || (y - ly).abs() >= 4.);
                if moved {
                    inner.last_cursor = Some((x, y));
                    cursor_event = Some((x, y));
                }
            } else {
                inner.last_cursor = None;
            }
            // This is independent from the geometry lock: hover/buttons must still work.
            if inner.click_through != Some(!interactive) {
                inner.click_through = Some(!interactive);
                click_through_event = Some(!interactive);
            }
        }
        let frame = inner.geometry.as_ref().filter(|g| {
            changed && old_viewport.is_some() && g.physics.map(|p| p.viewport) == old_viewport
        }).cloned();
        drop(inner);
        if let Some(hovered) = hover_event {
            let _ = app.emit_to("desktop_avatar", "desktop-avatar-hover", hovered);
        }
        if let Some((cx, cy)) = cursor_event {
            let _ = app.emit_to(
                "desktop_avatar",
                "desktop-avatar-cursor",
                serde_json::json!({ "x": cx, "y": cy }),
            );
        }
        if let (Some(ignore), Some(host)) = (
            click_through_event,
            app.get_webview_window("desktop_avatar"),
        ) {
            if host.set_ignore_cursor_events(ignore).is_err() {
                state.inner.lock().unwrap().click_through = None;
            }
        }
        if let Some(frame) = frame {
            let _ = app.emit_to("desktop_avatar", "desktop-avatar-geometry", frame);
        } else if changed {
            let _ = apply(app);
        }
    }
}

#[tauri::command]
pub fn get_desktop_avatar_monitors(app: AppHandle) -> Result<Vec<Monitor>, String> {
    monitors(&app)
}

#[tauri::command]
pub async fn configure_desktop_avatar(
    app: AppHandle,
    config: Config,
) -> Result<Option<Geometry>, String> {
    let visible = config.visible;
    if !matches!(config.desktop_mode.as_str(), "waist" | "full_body") {
        return Err("Unknown desktop avatar mode".into());
    }
    for layout in config.layouts.values() {
        if !layout.height_dip.is_finite()
            || !layout.x_ratio.is_finite()
            || !layout.y_ratio.is_finite()
        {
            return Err("Invalid avatar geometry".into());
        }
    }
    let displays = monitors(&app)?;
    {
        let state = app.state::<DesktopAvatarState>();
        let mut inner = state.inner.lock().unwrap();
        let keep_motion = uses_physics(&config) && inner.physics.is_some()
            && config.desktop_mode == inner.config.desktop_mode
            && config.visible == inner.config.visible
            && config.layouts.get(&config.desktop_mode) == inner.config.layouts.get(&config.desktop_mode);
        inner.gesture = None;
        inner.config = config;
        if !keep_motion {
            inner.geometry = resolve(&inner.config, &displays);
            inner.physics = None;
            inner.last_step = None;
        }
        inner.topology = displays;
        inner.last_topology_check = Some(Instant::now());
        #[cfg(windows)]
        if uses_physics(&inner.config) && visible {
            set_physics_topology(&mut inner);
            if let Some(g) = inner.geometry.as_ref() {
                let rect = g.rect;
                let scale = g.physics.map_or(g.monitor.scale, |p| p.scale);
                let layout = g.layout.clone();
                let mode = g.desktop_mode.clone();
                if inner.physics.is_none() {
                    inner.physics = Some(physics::Body::new(
                        (rect.x + rect.width / 2., rect.y + rect.height), rect.width, rect.height, &inner.floors,
                    ));
                }
                inner.config.layouts.entry(mode).or_insert(layout);
                physics_geometry(&mut inner, scale);
            }
        }
    }
    let avatar = app.state::<DesktopAvatarState>();
    avatar.wake_polling.notify_one();
    let desktop = app.state::<DesktopState>();
    let active = avatar.inner.lock().unwrap().active;
    if active {
        let changed = {
            let mut current = desktop
                .avatar_visible
                .lock()
                .map_err(|_| "avatar visibility mutex poisoned")?;
            let changed = *current != visible;
            *current = visible;
            changed
        };
        if changed {
            desktop.emit_avatar_status(&app);
        }
    }
    apply(&app)?;
    let mut geometry = app.state::<DesktopAvatarState>().inner.lock().unwrap().geometry.clone();
    if let (Some(physics), Some(scale)) = (
        geometry.as_mut().and_then(|g| g.physics.as_mut()),
        app.get_webview_window("desktop_avatar").and_then(|host| host.scale_factor().ok()),
    ) {
        physics.scale = scale;
    }
    if !cfg!(feature = "unity-avatar") {
        let _ = app.emit_to("desktop_avatar", "desktop-avatar-render-visible", active && visible && geometry.is_some());
    }
    Ok(geometry)
}

#[tauri::command]
pub fn set_desktop_avatar_regions(app: AppHandle, regions: Vec<Rect>) -> Result<(), String> {
    if regions.len() > 24
        || regions
            .iter()
            .any(|r| ![r.x, r.y, r.width, r.height].iter().all(|v| v.is_finite()))
    {
        return Err("Invalid interactive regions".into());
    }
    app.state::<DesktopAvatarState>()
        .inner
        .lock()
        .unwrap()
        .regions = regions;
    Ok(())
}

#[tauri::command]
pub fn begin_desktop_avatar_transform(
    app: AppHandle,
    kind: String,
    grip: Option<(f64, f64)>,
    grip_angle: Option<f64>,
    facing_left: Option<bool>,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};
        let mut p = POINT::default();
        unsafe { GetCursorPos(&mut p) }.map_err(|e| e.to_string())?;
        let state = app.state::<DesktopAvatarState>();
        let mut inner = state.inner.lock().unwrap();
        if inner.config.locked {
            return Err("Avatar placement is locked".into());
        }
        if kind != "move" && !(kind == "resize" && cfg!(feature = "unity-avatar")) {
            return Err("Unknown transform".into());
        }
        let now = Instant::now();
        let time = now.saturating_duration_since(*inner.motion_origin.get_or_insert(now)).as_secs_f64();
        let cursor = (p.x as f64, p.y as f64);
        if let Some(body) = &mut inner.physics {
            let grip = grip.filter(|(x, y)| x.is_finite() && y.is_finite() && x.hypot(*y) <= 400.)
                .unwrap_or_else(|| body.grab_offset(cursor));
            if let Some(angle) = grip_angle.filter(|a| a.abs() <= std::f64::consts::PI) {
                body.angle = angle;
            }
            body.grab(time, cursor, grip, facing_left);
            inner.last_edge_scan = None;
        } else if let Some(g) = &inner.geometry {
            inner.gesture = Some(Gesture {
                kind,
                cursor: (p.x as f64, p.y as f64),
                rect: g.rect,
            });
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (app, kind, grip, grip_angle, facing_left);
        Err("Desktop avatar is supported on Windows".into())
    }
}

#[tauri::command]
pub fn desktop_avatar_rest(app: AppHandle, action: String) {
    let state = app.state::<DesktopAvatarState>();
    let mut inner = state.inner.lock().unwrap();
    if !inner.active || !inner.config.visible {
        return;
    }
    let idle = !inner.conversation_active && inner.hovered != Some(true);
    let pose = match action.as_str() {
        "stand" => physics::Pose::Standing,
        "sit" if idle => physics::Pose::Sitting,
        "lie" if idle => physics::Pose::Lying,
        _ => return,
    };
    if let Some(body) = &mut inner.physics {
        body.rest(pose);
    }
}

#[tauri::command]
pub fn desktop_avatar_command(app: AppHandle, command: serde_json::Value) -> Result<(), String> {
    app.emit_to("main", "desktop-avatar-command", command)
        .map_err(|e| e.to_string())
}
#[tauri::command]
pub fn desktop_avatar_snapshot(app: AppHandle, snapshot: serde_json::Value) -> Result<(), String> {
    let busy = ["loading", "document_busy", "microphone_active", "microphone_starting"]
        .iter().any(|key| snapshot.get(*key).and_then(serde_json::Value::as_bool) == Some(true))
        || matches!(snapshot.get("voice_state").and_then(serde_json::Value::as_str),
            Some("recording" | "transcribing" | "speaking" | "thinking" | "stopping"));
    app.state::<DesktopAvatarState>().inner.lock().unwrap().conversation_active = busy;
    app.emit_to("desktop_avatar", "desktop-avatar-conversation", snapshot)
        .map_err(|e| e.to_string())
}
#[tauri::command]
pub fn open_main_from_avatar(app: AppHandle) {
    crate::show_or_create_main_window(&app);
    let _ = app.emit_to("main", "desktop-avatar-open-chat", ());
}

pub fn destroy_host(app: &AppHandle) {
    if let Some(host) = app.get_webview_window("desktop_avatar") {
        let _ = host.destroy();
    }
    if let Ok(mut inner) = app.state::<DesktopAvatarState>().inner.lock() {
        inner.active = false;
        inner.window = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_overlay_is_movable_and_explicit_saved_lock_is_preserved() {
        assert!(!Config::default().locked);

        let saved: Config = serde_json::from_value(serde_json::json!({ "locked": true })).unwrap();
        assert!(saved.locked);
    }

    #[cfg(windows)]
    mod z_order {
        use super::*;
        use windows::{
            core::w,
            Win32::{
                Foundation::{HWND, RECT},
                UI::WindowsAndMessaging::*,
            },
        };

        struct TestWindow(HWND);
        impl TestWindow {
            fn new(owner: Option<HWND>) -> Self {
                Self(unsafe {
                    CreateWindowExW(
                        WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                        w!("STATIC"),
                        w!("Iris z-order regression"),
                        WS_POPUP,
                        -32000,
                        -32000,
                        64,
                        64,
                        owner,
                        None,
                        None,
                        None,
                    )
                    .unwrap()
                })
            }
            fn topmost(&self) -> bool {
                unsafe { GetWindowLongPtrW(self.0, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 }
            }
            fn bounds(&self) -> (i32, i32, i32, i32) {
                let mut rect = RECT::default();
                unsafe { GetWindowRect(self.0, &mut rect).unwrap() };
                (rect.left, rect.top, rect.right, rect.bottom)
            }
        }
        impl Drop for TestWindow {
            fn drop(&mut self) {
                unsafe {
                    let _ = DestroyWindow(self.0);
                }
            }
        }

        #[test]
        fn repairs_native_demotion_without_geometry_visibility_or_focus_changes() {
            let host = TestWindow::new(None);
            let avatar = TestWindow::new(Some(host.0));
            let foreground = unsafe { GetForegroundWindow() };
            let bounds = (host.bounds(), avatar.bounds());
            assert!(maintain_native_z_order(host.0, avatar.0, true, false).unwrap());
            unsafe {
                SetWindowPos(
                    avatar.0,
                    Some(HWND_NOTOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                )
                .unwrap();
            }
            assert!(!avatar.topmost());
            assert!(maintain_native_z_order(host.0, avatar.0, true, false).unwrap());
            assert!(host.topmost() && avatar.topmost());
            assert!(!maintain_native_z_order(host.0, avatar.0, true, false).unwrap());
            assert_eq!((host.bounds(), avatar.bounds()), bounds);
            assert_eq!(unsafe { GetForegroundWindow() }, foreground);
            assert!(!unsafe { IsWindowVisible(host.0) }.as_bool());
            assert!(!unsafe { IsWindowVisible(avatar.0) }.as_bool());
        }

        #[test]
        fn app_switch_restores_order_above_another_topmost_window() {
            let host = TestWindow::new(None);
            let avatar = TestWindow::new(Some(host.0));
            let other = TestWindow::new(None);
            maintain_native_z_order(host.0, avatar.0, true, false).unwrap();
            unsafe {
                SetWindowPos(
                    other.0,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                )
                .unwrap();
            }
            assert!(host.topmost() && avatar.topmost());
            assert!(maintain_native_z_order(host.0, avatar.0, true, true).unwrap());
            // EnumWindows follows native Z-order, including these hidden fixtures.
            let mut next = unsafe { GetWindow(avatar.0, GW_HWNDNEXT) }.ok();
            while next.is_some_and(|window| window != other.0) {
                next = unsafe { GetWindow(next.unwrap(), GW_HWNDNEXT) }.ok();
            }
            assert_eq!(next, Some(other.0));
        }

        #[test]
        fn disabled_preference_demotes_both_windows_and_does_not_raise_on_app_switch() {
            let host = TestWindow::new(None);
            let avatar = TestWindow::new(Some(host.0));
            maintain_native_z_order(host.0, avatar.0, true, false).unwrap();
            assert!(maintain_native_z_order(host.0, avatar.0, false, false).unwrap());
            assert!(!host.topmost() && !avatar.topmost());
            assert!(!maintain_native_z_order(host.0, avatar.0, false, true).unwrap());
        }
    }

    fn display() -> Monitor {
        Monitor {
            id: "left".into(),
            name: "Left".into(),
            bounds: Rect { x: -1920., y: 0., width: 1920., height: 1080. },
            area: Rect {
                x: -1920.,
                y: 0.,
                width: 1920.,
                height: 1040.,
            },
            scale: 1.5,
            primary: true,
        }
    }
    #[test]
    fn waist_always_uses_work_area_bottom() {
        let mut c = Config::default();
        c.desktop_mode = "waist".into();
        c.layouts.insert("waist".into(), Layout {
            monitor: "left".into(),
            x_ratio: 0.25,
            y_ratio: 0.2,
            height_dip: 400.,
        });
        let g = resolve(&c, &[display()]).unwrap();
        assert_eq!(g.rect.y + g.rect.height, 1040.);
        assert!(g.rect.x >= -1920.);
    }
    #[test]
    fn mode_layouts_are_independent_and_dpi_is_applied_once() {
        let mut c = Config::default();
        c.desktop_mode = "full_body".into();
        c.layouts.insert(
            "full_body".into(),
            Layout {
                monitor: "left".into(),
                x_ratio: 0.25,
                y_ratio: 0.3,
                height_dip: 400.,
            },
        );
        let g = resolve(&c, &[display()]).unwrap();
        if cfg!(feature = "unity-avatar") {
            assert_eq!(g.rect.height, 600.);
            assert_eq!(g.rect.y, 132.);
        } else {
            assert_eq!(g.rect.width, SPRITE_WIDTH);
            assert_eq!(g.rect.height, SPRITE_FULL_HEIGHT);
            assert_eq!(g.rect.y, 226.);
            c.desktop_mode = "waist".into();
            let chest = resolve(&c, &[display()]).unwrap();
            assert_eq!(chest.rect.width, SPRITE_WIDTH);
            assert_eq!(chest.rect.height, SPRITE_WAIST_HEIGHT);
        }
        assert_eq!(g.layout.height_dip, 400.);
    }
    #[test]
    fn missing_monitor_falls_back_and_large_avatar_fits() {
        let mut c = Config::default();
        c.layouts.insert(
            "waist".into(),
            Layout {
                monitor: "unplugged".into(),
                x_ratio: 1.,
                y_ratio: 0.,
                height_dip: 2000.,
            },
        );
        let g = resolve(&c, &[display()]).unwrap();
        assert_eq!(g.layout.monitor, "left");
        assert!(g.rect.height <= 1040.);
        assert!(g.rect.x + g.rect.width <= 0.);
    }

}
