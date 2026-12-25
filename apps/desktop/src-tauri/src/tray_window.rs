//! The main window and the independent avatar have different lifetimes.
use super::*;
use std::sync::atomic::Ordering::SeqCst;

#[derive(Default)]
pub(super) struct TrayWindow {
    // Even = idle. Odd = waiting for the composer or its deadline.
    generation: AtomicU64,
    pub hidden: AtomicBool,
    pub temporary_pixel: AtomicBool,
}

impl TrayWindow {
    fn begin(&self) -> Option<u64> {
        self.generation
            .fetch_update(SeqCst, SeqCst, |n| (n % 2 == 0).then(|| n.wrapping_add(1)))
            .ok()
            .map(|n| n.wrapping_add(1))
    }

    fn finish(&self, id: u64) -> bool {
        id % 2 == 1
            && self
                .generation
                .compare_exchange(id, id.wrapping_add(1), SeqCst, SeqCst)
                .is_ok()
    }

    pub fn reopen(&self) -> bool {
        let _ = self
            .generation
            .fetch_update(SeqCst, SeqCst, |n| (n % 2 == 1).then(|| n.wrapping_add(1)));
        self.hidden.store(false, SeqCst);
        self.temporary_pixel.swap(false, SeqCst)
    }
}

pub(super) fn request_hide_main_to_tray(app: &AppHandle) {
    let state = app.state::<DesktopState>();
    if state.is_closing() || state.tray_window.hidden.load(SeqCst) {
        return;
    }
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let Some(id) = state.tray_window.begin() else {
        return;
    };
    let _ = window.emit("desktop-prepare-hide", id);
    let handle = app.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(650));
        let inner = handle.clone();
        let _ = handle.run_on_main_thread(move || finish_hide(&inner, id, None, false));
    });
}

#[tauri::command]
pub(super) fn confirm_main_hide(
    window: tauri::Window,
    app: AppHandle,
    id: u64,
    draft: Option<serde_json::Value>,
    retain: bool,
) {
    if window.label() != "main" {
        return;
    }
    finish_hide(&app, id, draft, retain);
}

fn pixel_visible(settings: &str, disabled: bool) -> (bool, bool) {
    let Ok(payload) = serde_json::from_str::<serde_json::Value>(settings) else {
        return (!disabled, false);
    };
    let prefs = &payload["settings"];
    if disabled || matches!(prefs["avatar_engine"].as_str(), Some("bloom" | "none")) {
        return (false, false);
    }
    let embedded = prefs["avatar_placement"] == "in_app";
    let key = if embedded {
        "avatar_in_app_visible"
    } else {
        "avatar_overlay_visible"
    };
    let visible = prefs[key].as_bool().unwrap_or(true);
    (visible, visible && embedded)
}

// Called on the UI thread. A late acknowledgement or timeout cannot affect
// a later instance, even after a second close request.
fn finish_hide(app: &AppHandle, id: u64, draft: Option<serde_json::Value>, retain: bool) {
    let state = app.state::<DesktopState>();
    if state.is_closing() || !state.tray_window.finish(id) {
        return;
    }
    let Some(main) = app.get_webview_window("main") else {
        return;
    };
    let prefs = std::fs::read_to_string(desktop_data_root(&state.root).join("settings.json"))
        .unwrap_or_default();
    let (pixel, temporary) = pixel_visible(
        &prefs,
        state.safe_mode.load(SeqCst) || state.avatar_suspended_for_game.load(SeqCst),
    );
    // Pixel's conversation bridge lives in the main view. Bloom talks to Core
    // directly, so it can keep running with all WebViews released.
    if pixel || retain {
        if main.hide().is_err() {
            return;
        }
    } else {
        if let Ok(mut slot) = state.ui_draft.lock() {
            *slot = draft;
        }
        if main.destroy().is_err() {
            return;
        }
    }
    state.tray_window.hidden.store(true, SeqCst);
    state.tray_window.temporary_pixel.store(temporary, SeqCst);
    for label in ["qa_studio", "text_editor"] {
        if let Some(window) = app.get_webview_window(label) {
            let _ = window.destroy();
        }
    }
    if !pixel {
        desktop_avatar::destroy_host(app);
    } else if temporary || app.get_webview_window("desktop_avatar").is_none() {
        refresh_pixel(app);
    }
}

// WebviewWindowBuilder must not block a synchronous Windows IPC callback.
// The lifecycle lock is acquired on the worker, never on the UI thread.
pub(super) fn refresh_pixel(app: &AppHandle) {
    let handle = app.clone();
    thread::spawn(move || {
        let state = handle.state::<DesktopState>();
        let Ok(_lock) = state.avatar_lifecycle.lock() else {
            return;
        };
        let root = desktop_data_root(&state.root);
        if state.is_closing() || avatar_engine_from_settings(&root) != "2d" {
            return;
        }
        if let Err(error) =
            state.start_avatar_locked(&handle, avatar_placement_from_settings(&root))
        {
            state.set_avatar_lifecycle(&handle, AvatarLifecyclePhase::Failed, Some(error));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_current_hide_can_commit_once() {
        let tray = TrayWindow::default();
        let first = tray.begin().unwrap();
        assert_eq!(tray.begin(), None);
        tray.reopen();
        let second = tray.begin().unwrap();
        assert!(!tray.finish(first));
        assert!(tray.finish(second));
        assert!(!tray.finish(second));
        assert!(!tray.finish(0));
    }
    #[test]
    fn temporary_pixel_honours_the_active_placement() {
        let embedded =
            r#"{"settings":{"avatar_placement":"in_app","avatar_overlay_visible":false}}"#;
        assert_eq!(pixel_visible(embedded, false), (true, true));
        assert_eq!(pixel_visible(embedded, true), (false, false));
        for json in [
            r#"{"settings":{"avatar_engine":"bloom"}}"#,
            r#"{"settings":{"avatar_engine":"none"}}"#,
            r#"{"settings":{"avatar_placement":"in_app","avatar_in_app_visible":false}}"#,
            r#"{"settings":{"avatar_overlay_visible":false}}"#,
        ] {
            assert_eq!(pixel_visible(json, false), (false, false));
        }
        assert_eq!(pixel_visible("{}", false), (true, false));
    }
}
