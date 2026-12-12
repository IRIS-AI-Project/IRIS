//! Visible desktop support edges for the full-body 2D avatar.
use super::{
    physics::{Surface, SurfaceId},
    Monitor, Rect,
};
use std::{
    cell::Cell,
    mem::size_of,
    thread,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{HWND, RECT, WAIT_OBJECT_0},
    Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS},
    UI::{
        Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK},
        WindowsAndMessaging::*,
    },
};

thread_local! {
    static WATCHED_WINDOW: Cell<Option<usize>> = const { Cell::new(None) };
    static WINDOW_CHANGED: Cell<bool> = const { Cell::new(false) };
}

unsafe extern "system" fn window_changed(
    _: HWINEVENTHOOK,
    event: u32,
    window: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if matches!(
        event,
        EVENT_OBJECT_LOCATIONCHANGE | EVENT_OBJECT_HIDE | EVENT_OBJECT_DESTROY
    ) && object == OBJID_WINDOW.0
        && child == CHILDID_SELF as i32
        && WATCHED_WINDOW.get() == Some(window.0 as usize)
    {
        WINDOW_CHANGED.set(true);
    }
}

/// Runs on the existing avatar worker. An out-of-context WinEvent hook must
/// be installed, pumped and removed on the same thread.
#[derive(Default)]
pub struct WindowWatch {
    target: Option<usize>,
    hook: Option<HWINEVENTHOOK>,
}

impl WindowWatch {
    pub fn track(&mut self, target: Option<usize>) {
        if self.target == target {
            return;
        }
        if let Some(hook) = self.hook.take() {
            let _ = unsafe { UnhookWinEvent(hook) };
        }
        self.target = target;
        WATCHED_WINDOW.set(target);
        WINDOW_CHANGED.set(false);
        if let Some(id) = target {
            let thread_id = unsafe { GetWindowThreadProcessId(HWND(id as *mut _), None) };
            if thread_id != 0 {
                let hook = unsafe {
                    // The worker needs a message queue before the first event.
                    let _ = PeekMessageW(&mut MSG::default(), None, 0, 0, PM_NOREMOVE);
                    SetWinEventHook(
                        EVENT_OBJECT_DESTROY,
                        EVENT_OBJECT_LOCATIONCHANGE,
                        None,
                        Some(window_changed),
                        0,
                        thread_id,
                        WINEVENT_OUTOFCONTEXT,
                    )
                };
                self.hook = (!hook.is_invalid()).then_some(hook);
            }
        }
    }

    pub fn wait(&self, timeout: Duration) -> bool {
        if self.hook.is_none() {
            thread::sleep(timeout);
            return false;
        }
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let result = unsafe {
                MsgWaitForMultipleObjectsEx(
                    None,
                    remaining.as_millis().max(1) as u32,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                )
            };
            if result != WAIT_OBJECT_0 {
                // A failed wait falls back to the same deadline as a timeout.
                thread::sleep(deadline.saturating_duration_since(Instant::now()));
                return false;
            }
            unsafe {
                let mut message = MSG::default();
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            if WINDOW_CHANGED.replace(false) {
                return true;
            }
        }
    }
}

impl Drop for WindowWatch {
    fn drop(&mut self) {
        self.track(None);
    }
}

fn subtract(spans: &mut Vec<(f64, f64)>, left: f64, right: f64) {
    if right <= left {
        return;
    }
    let previous = std::mem::take(spans);
    for (a, b) in previous {
        if right <= a || left >= b {
            spans.push((a, b));
        } else {
            if a < left {
                spans.push((a, left));
            }
            if b > right {
                spans.push((right, b));
            }
        }
    }
}

pub fn floors(monitors: &[Monitor]) -> Vec<Surface> {
    let mut surfaces = Vec::new();
    for (id, m) in monitors.iter().enumerate() {
        let y = m.area.y + m.area.height;
        // A left or right taskbar must not leave a hole in the bottom boundary.
        let mut spans = vec![(m.bounds.x, m.bounds.x + m.bounds.width)];
        if y == m.bounds.y + m.bounds.height {
            for next in monitors {
                let b = next.bounds;
                if b.y <= y && y < b.y + b.height {
                    subtract(&mut spans, b.x, b.x + b.width);
                }
            }
        }
        surfaces.extend(spans.into_iter().map(|(left, right)| Surface {
            id: SurfaceId::Floor(id),
            left,
            right,
            y,
            origin_x: m.bounds.x,
            can_sit: y < m.bounds.y + m.bounds.height,
        }));
    }
    surfaces
}

pub fn window_edges(monitors: &[Monitor], overlay: HWND) -> Vec<Surface> {
    let mut surfaces = Vec::new();
    let mut covered: Vec<Rect> = Vec::new();
    let mut current = unsafe { GetTopWindow(None) }.ok();
    let shell = unsafe { GetShellWindow() };
    while let Some(hwnd) = current {
        current = unsafe { GetWindow(hwnd, GW_HWNDNEXT) }.ok();
        if hwnd == overlay || hwnd == shell || is_invisible(hwnd) {
            continue;
        }
        let Some(rect) = window_rect(hwnd) else {
            continue;
        };
        if is_ordinary_window(hwnd) {
            surfaces.extend(window_surfaces(monitors, hwnd, rect, &covered));
        }
        covered.push(rect);
    }
    surfaces
}

pub enum WindowEdgesUpdate {
    Unchanged,
    Unavailable,
    Changed { bounds: Rect, edge: Surface },
}

/// Once attached, the anchor refers to the window itself. Visible spans
/// are used when looking for new contacts.
pub fn moved_window_edges(
    overlay: HWND,
    hwnd: HWND,
    old_bounds: Option<Rect>,
) -> WindowEdgesUpdate {
    if hwnd == overlay || hwnd == unsafe { GetShellWindow() } || is_invisible(hwnd) {
        return WindowEdgesUpdate::Unavailable;
    }
    let Some(bounds) = window_rect(hwnd) else {
        return WindowEdgesUpdate::Unavailable;
    };
    if !is_ordinary_window(hwnd) {
        return WindowEdgesUpdate::Unavailable;
    }
    if old_bounds == Some(bounds) {
        return WindowEdgesUpdate::Unchanged;
    }

    WindowEdgesUpdate::Changed {
        bounds,
        edge: Surface {
            id: SurfaceId::Window(hwnd.0 as usize),
            left: bounds.x,
            right: bounds.x + bounds.width,
            y: bounds.y,
            origin_x: bounds.x,
            can_sit: true,
        },
    }
}

fn window_rect(hwnd: HWND) -> Option<Rect> {
    let mut r = RECT::default();
    if unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut r as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
    }
    .is_err()
        || r.right <= r.left
        || r.bottom <= r.top
    {
        return None;
    }
    Some(Rect {
        x: r.left as f64,
        y: r.top as f64,
        width: (r.right - r.left) as f64,
        height: (r.bottom - r.top) as f64,
    })
}

fn is_ordinary_window(hwnd: HWND) -> bool {
    let extended = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
    // Ordinary app windows provide support. Visible menus, tool windows and
    // the taskbar can cover an edge without becoming platforms themselves.
    extended & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) == 0
        && style & (WS_CAPTION.0 | WS_THICKFRAME.0) != 0
}

fn window_surfaces(monitors: &[Monitor], hwnd: HWND, rect: Rect, covered: &[Rect]) -> Vec<Surface> {
    let mut surfaces = Vec::new();
    for monitor in monitors {
        let area = monitor.area;
        if rect.y <= area.y || rect.y >= area.y + area.height {
            continue;
        }
        let left = rect.x.max(area.x);
        let right = (rect.x + rect.width).min(area.x + area.width);
        if right <= left {
            continue;
        }
        let mut spans = vec![(left, right)];
        for blocker in covered {
            if blocker.y <= rect.y && rect.y < blocker.y + blocker.height {
                subtract(&mut spans, blocker.x, blocker.x + blocker.width);
            }
        }
        surfaces.extend(spans.into_iter().map(|(left, right)| Surface {
            id: SurfaceId::Window(hwnd.0 as usize),
            left,
            right,
            y: rect.y,
            origin_x: rect.x,
            can_sit: true,
        }));
    }
    surfaces
}

fn is_invisible(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    unsafe {
        !IsWindowVisible(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
            || DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&mut cloaked as *mut u32).cast(),
                size_of::<u32>() as u32,
            )
            .is_ok()
                && cloaked != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracked_window_event_wakes_the_worker_without_waiting_for_poll() {
        use std::sync::mpsc;
        use windows::{core::w, Win32::UI::Accessibility::NotifyWinEvent};

        let (send_window, receive_window) = mpsc::sync_channel(0);
        let (notify, requests) = mpsc::channel();
        let owner = thread::spawn(move || {
            let window = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("Static"),
                    w!(""),
                    WS_POPUP,
                    0,
                    0,
                    40,
                    40,
                    None,
                    None,
                    None,
                    None,
                )
            }
            .expect("hidden test window");
            send_window.send(window.0 as usize).unwrap();
            for object in requests {
                unsafe { NotifyWinEvent(EVENT_OBJECT_LOCATIONCHANGE, window, object, 0) };
            }
            unsafe { DestroyWindow(window) }.unwrap();
        });

        let mut watch = WindowWatch::default();
        watch.track(Some(receive_window.recv().unwrap()));
        assert!(watch.hook.is_some());
        notify.send(OBJID_CLIENT.0).unwrap();
        assert!(!watch.wait(Duration::from_millis(100)));
        notify.send(OBJID_WINDOW.0).unwrap();
        assert!(watch.wait(Duration::from_secs(2)));
        watch.track(None);
        drop(notify);
        owner.join().unwrap();
    }

    fn monitor(area: Rect, bounds: Rect) -> Monitor {
        Monitor {
            id: "display".into(),
            name: "Display".into(),
            area,
            bounds,
            scale: 1.,
            primary: true,
        }
    }

    #[test]
    fn floor_uses_work_area_bottom_above_bottom_taskbar() {
        let display = monitor(
            Rect {
                x: 0.,
                y: 0.,
                width: 1920.,
                height: 1040.,
            },
            Rect {
                x: 0.,
                y: 0.,
                width: 1920.,
                height: 1080.,
            },
        );

        let floors = floors(&[display]);

        assert_eq!(floors.len(), 1);
        assert_eq!(floors[0].y, 1040.);
        assert_eq!((floors[0].left, floors[0].right), (0., 1920.));
        assert!(floors[0].can_sit);
    }

    #[test]
    fn floor_reaches_monitor_bottom_below_top_taskbar() {
        let display = monitor(
            Rect {
                x: 0.,
                y: 40.,
                width: 1920.,
                height: 1040.,
            },
            Rect {
                x: 0.,
                y: 0.,
                width: 1920.,
                height: 1080.,
            },
        );

        let floors = floors(&[display]);

        assert_eq!(floors.len(), 1);
        assert_eq!(floors[0].y, 1080.);
        assert_eq!((floors[0].left, floors[0].right), (0., 1920.));
        assert!(!floors[0].can_sit);
    }

    #[test]
    fn side_taskbar_does_not_cut_a_gap_in_the_floor() {
        let display = monitor(
            Rect {
                x: 48.,
                y: 0.,
                width: 1872.,
                height: 1080.,
            },
            Rect {
                x: 0.,
                y: 0.,
                width: 1920.,
                height: 1080.,
            },
        );

        let floors = floors(&[display]);

        assert_eq!(floors.len(), 1);
        assert_eq!(floors[0].y, 1080.);
        assert_eq!((floors[0].left, floors[0].right), (0., 1920.));
        assert!(!floors[0].can_sit);
    }
}
