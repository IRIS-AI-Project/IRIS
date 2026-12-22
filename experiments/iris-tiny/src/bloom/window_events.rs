use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    ptr::null_mut,
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    UI::{
        Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
        WindowsAndMessaging::*,
    },
};

use super::edges;

#[derive(Default)]
struct Pending {
    topology: bool,
    geometry: HashSet<usize>,
}

// Out-of-context hooks run on the installing thread's message loop. The
// callback records changes and leaves desktop queries to the animation tick.
thread_local! {
    static PENDING: RefCell<Pending> = RefCell::new(Pending::default());
}

unsafe extern "system" fn window_event(
    _: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if (hwnd.is_null() && event != EVENT_SYSTEM_DESKTOPSWITCH) || child != 0 {
        return;
    }
    if !matches!(
        event,
        EVENT_SYSTEM_FOREGROUND
            | EVENT_SYSTEM_MOVESIZESTART
            | EVENT_SYSTEM_MOVESIZEEND
            | EVENT_SYSTEM_MINIMIZESTART
            | EVENT_SYSTEM_MINIMIZEEND
            | EVENT_SYSTEM_DESKTOPSWITCH
            | EVENT_OBJECT_CREATE
            | EVENT_OBJECT_DESTROY
            | EVENT_OBJECT_SHOW
            | EVENT_OBJECT_HIDE
            | EVENT_OBJECT_REORDER
            | EVENT_OBJECT_STATECHANGE
            | EVENT_OBJECT_LOCATIONCHANGE
            | EVENT_OBJECT_CLOAKED
            | EVENT_OBJECT_UNCLOAKED
    ) {
        return;
    }
    if event >= EVENT_OBJECT_CREATE {
        if object != 0 {
            return;
        }
        let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
        if !root.is_null() && root != hwnd {
            return;
        }
    }
    match event {
        EVENT_OBJECT_LOCATIONCHANGE
        | EVENT_OBJECT_STATECHANGE
        | EVENT_SYSTEM_MOVESIZESTART
        | EVENT_SYSTEM_MOVESIZEEND => {
            PENDING.with(|pending| {
                pending.borrow_mut().geometry.insert(hwnd as usize);
            });
        }
        EVENT_SYSTEM_FOREGROUND
        | EVENT_SYSTEM_MINIMIZESTART
        | EVENT_SYSTEM_MINIMIZEEND
        | EVENT_SYSTEM_DESKTOPSWITCH
        | EVENT_OBJECT_CREATE
        | EVENT_OBJECT_DESTROY
        | EVENT_OBJECT_SHOW
        | EVENT_OBJECT_HIDE
        | EVENT_OBJECT_REORDER
        | EVENT_OBJECT_CLOAKED
        | EVENT_OBJECT_UNCLOAKED => PENDING.with(|pending| pending.borrow_mut().topology = true),
        _ => {}
    }
}

#[derive(Clone, Copy)]
pub struct Platform {
    pub hwnd: HWND,
    pub rect: RECT,
    pub previous: RECT,
    /// Estimated seconds between samples, capped after a stationary period.
    pub interval: f32,
}

struct Window {
    platform: Platform,
    supports: bool,
    changed: Instant,
}

pub struct Windows {
    hooks: Vec<HWINEVENTHOOK>,
    windows: Vec<Window>,
    indices: HashMap<usize, usize>,
    spare_windows: Vec<Window>,
    spare_indices: HashMap<usize, usize>,
    dirty: HashSet<usize>,
    refreshed: Instant,
    enumerated: Instant,
    foreground: HWND,
    foreground_since: Instant,
}

impl Windows {
    /// Install on the thread that owns the Bloom message loop.
    pub fn new() -> Self {
        let ranges = [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_SYSTEM_DESKTOPSWITCH, EVENT_SYSTEM_DESKTOPSWITCH),
            (EVENT_OBJECT_CREATE, EVENT_OBJECT_REORDER),
            (EVENT_OBJECT_STATECHANGE, EVENT_OBJECT_LOCATIONCHANGE),
            (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
        ];
        let hooks = ranges
            .into_iter()
            .filter_map(|(first, last)| {
                let hook = unsafe {
                    SetWinEventHook(
                        first,
                        last,
                        null_mut(),
                        Some(window_event),
                        0,
                        0,
                        WINEVENT_OUTOFCONTEXT
                            | if first == EVENT_SYSTEM_FOREGROUND {
                                0
                            } else {
                                WINEVENT_SKIPOWNPROCESS
                            },
                    )
                };
                (!hook.is_null()).then_some(hook)
            })
            .collect();
        let now = Instant::now();
        let mut result = Self {
            hooks,
            windows: Vec::new(),
            indices: HashMap::new(),
            spare_windows: Vec::new(),
            spare_indices: HashMap::new(),
            dirty: HashSet::new(),
            refreshed: now,
            enumerated: now,
            foreground: null_mut(),
            foreground_since: now,
        };
        result.enumerate(now);
        result
    }

    /// Call from the existing animation tick. Geometry changes touch only
    /// affected windows, and bursts are coalesced to at most one update per
    /// 25 ms. A periodic full refresh recovers from missing notifications.
    pub fn update(&mut self) -> bool {
        let now = Instant::now();
        if now.duration_since(self.refreshed) < Duration::from_millis(25) {
            return false;
        }
        let topology = PENDING.with(|pending| {
            let mut pending = pending.borrow_mut();
            if !pending.topology && pending.geometry.is_empty() {
                return None;
            }
            std::mem::swap(&mut self.dirty, &mut pending.geometry);
            Some(std::mem::take(&mut pending.topology))
        });
        if topology == Some(true) || now.duration_since(self.enumerated) >= Duration::from_secs(5) {
            self.dirty.clear();
            self.enumerate(now);
            return true;
        }
        if topology.is_none() {
            return false;
        }
        let mut needs_enumeration = false;
        for hwnd in self.dirty.drain() {
            let Some(&index) = self.indices.get(&hwnd) else {
                // Location changes on non-visible windows do not change
                // desktop topology. Show/create events handle discovery.
                continue;
            };
            let window = &mut self.windows[index];
            let Some(rect) = edges::visible_rect(hwnd as HWND) else {
                needs_enumeration = true;
                continue;
            };
            update_bounds(window, rect, now);
            window.supports = edges::supports(hwnd as HWND, rect);
        }
        self.refreshed = now;
        if needs_enumeration {
            self.enumerate(now);
        }
        true
    }

    fn enumerate(&mut self, now: Instant) {
        self.refreshed = now;
        self.enumerated = now;
        let foreground = unsafe { GetForegroundWindow() };
        if foreground != self.foreground {
            self.foreground = foreground;
            self.foreground_since = now;
        }
        std::mem::swap(&mut self.windows, &mut self.spare_windows);
        std::mem::swap(&mut self.indices, &mut self.spare_indices);
        self.windows.clear();
        self.indices.clear();
        unsafe {
            let mut hwnd = GetTopWindow(null_mut());
            for _ in 0..2048 {
                if hwnd.is_null() {
                    break;
                }
                if let Some(rect) = edges::visible_rect(hwnd) {
                    let mut window = Window {
                        platform: Platform {
                            hwnd,
                            rect,
                            previous: rect,
                            interval: 0.,
                        },
                        supports: edges::supports(hwnd, rect),
                        changed: now,
                    };
                    if let Some(&index) = self.spare_indices.get(&(hwnd as usize)) {
                        let old = &self.spare_windows[index];
                        window.platform.rect = old.platform.rect;
                        window.platform.previous = old.platform.rect;
                        window.changed = old.changed;
                        update_bounds(&mut window, rect, now);
                    }
                    self.indices.insert(hwnd as usize, self.windows.len());
                    self.windows.push(window);
                }
                let next = GetWindow(hwnd, GW_HWNDNEXT);
                if next == hwnd {
                    break;
                }
                hwnd = next;
            }
        }
        self.spare_windows.clear();
        self.spare_indices.clear();
    }

    pub fn foreground(&self) -> HWND {
        self.foreground
    }

    pub fn foreground_age(&self) -> f32 {
        self.foreground_since.elapsed().as_secs_f32()
    }

    /// Eligible window bounds in front-to-back order. Check exposed() at
    /// the intended landing point before selecting a platform.
    pub fn platforms(&self) -> impl Iterator<Item = Platform> + '_ {
        self.windows
            .iter()
            .filter(|window| window.supports)
            .map(|window| {
                let mut platform = window.platform;
                if window.changed != self.refreshed {
                    platform.previous = platform.rect;
                    platform.interval = 0.;
                }
                platform
            })
    }

    pub fn platform(&self, hwnd: HWND) -> Option<RECT> {
        let &index = self.indices.get(&(hwnd as usize))?;
        let window = &self.windows[index];
        window.supports.then_some(window.platform.rect)
    }

    pub fn stable(&self, hwnd: HWND, seconds: f32) -> bool {
        let Some(&index) = self.indices.get(&(hwnd as usize)) else {
            return false;
        };
        let window = &self.windows[index];
        window.supports && window.changed.elapsed().as_secs_f32() >= seconds
    }

    /// Whether this window has room for a body centered at screen x.
    pub fn exposed(&self, hwnd: HWND, x: i32, half_width: i32) -> Option<RECT> {
        let &index = self.indices.get(&(hwnd as usize))?;
        let window = &self.windows[index];
        if !window.supports {
            return None;
        }
        let target = window.platform.rect;
        let left = x.saturating_sub(half_width.max(0));
        let right = x.saturating_add(half_width.max(0));
        if left < target.left || right >= target.right {
            return None;
        }
        let y = target.top.saturating_add(1);
        for above in &self.windows[..index] {
            let rect = above.platform.rect;
            if left < rect.right && right >= rect.left && y >= rect.top && y < rect.bottom {
                return None;
            }
        }
        Some(target)
    }

    pub fn clear(&self, rect: RECT, except: HWND) -> bool {
        !self
            .windows
            .iter()
            .any(|window| except != window.platform.hwnd && overlaps(rect, window.platform.rect))
    }

    pub fn clear_above(&self, hwnd: HWND, rect: RECT) -> bool {
        self.indices.get(&(hwnd as usize)).is_some_and(|&index| {
            !self.windows[..index]
                .iter()
                .any(|window| overlaps(rect, window.platform.rect))
        })
    }
}

fn overlaps(a: RECT, b: RECT) -> bool {
    a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
}

fn update_bounds(window: &mut Window, rect: RECT, now: Instant) {
    let old = window.platform.rect;
    if same_rect(old, rect) {
        return;
    }
    window.platform.previous = old;
    window.platform.rect = rect;
    window.platform.interval = now.duration_since(window.changed).as_secs_f32().min(0.05);
    window.changed = now;
}

fn same_rect(a: RECT, b: RECT) -> bool {
    a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
}

impl Drop for Windows {
    fn drop(&mut self) {
        for hook in self.hooks.drain(..) {
            unsafe { UnhookWinEvent(hook) };
        }
    }
}
