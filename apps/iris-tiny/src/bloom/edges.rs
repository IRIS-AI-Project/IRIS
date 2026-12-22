use std::mem::size_of;
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::{
        Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
        Gdi::{
            ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromPoint,
            MonitorFromWindow,
        },
    },
    UI::WindowsAndMessaging::*,
};

pub(super) fn fullscreen_at(point: windows_sys::Win32::Foundation::POINT) -> bool {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() || unsafe { GetShellWindow() } == hwnd {
        return false;
    }
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONULL) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mut client = RECT::default();
    let mut origin = windows_sys::Win32::Foundation::POINT::default();
    if monitor.is_null()
        || unsafe { GetMonitorInfoW(monitor, &mut info) } == 0
        || unsafe { GetClientRect(hwnd, &mut client) } == 0
        || unsafe { ClientToScreen(hwnd, &mut origin) } == 0
    {
        return false;
    }
    let screen = info.rcMonitor;
    origin.x <= screen.left + 2
        && origin.y <= screen.top + 2
        && origin.x + client.right >= screen.right - 2
        && origin.y + client.bottom >= screen.bottom - 2
}

fn class_name(hwnd: HWND) -> String {
    let mut name = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, name.as_mut_ptr(), name.len() as i32) };
    String::from_utf16_lossy(&name[..len.max(0) as usize])
}

/// Visible desktop window bounds in physical screen coordinates.
pub(super) fn visible_rect(hwnd: HWND) -> Option<RECT> {
    unsafe {
        if hwnd.is_null() || IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
            return None;
        }
        let mut process = 0;
        GetWindowThreadProcessId(hwnd, &mut process);
        if process == std::process::id() {
            return None;
        }
        let mut cloaked: u32 = 0;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&mut cloaked as *mut u32).cast(),
            size_of::<u32>() as u32,
        ) >= 0
            && cloaked != 0
        {
            return None;
        }
        // Shell desktop windows do not provide a usable support edge.
        if matches!(
            class_name(hwnd).as_str(),
            "Progman" | "WorkerW" | "SHELLDLL_DefView"
        ) {
            return None;
        }
        if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT != 0 {
            return None;
        }
        let mut rect = RECT::default();
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&mut rect as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        ) < 0
            && GetWindowRect(hwnd, &mut rect) == 0
        {
            return None;
        }
        (rect.right - rect.left >= 32 && rect.bottom - rect.top >= 24).then_some(rect)
    }
}

pub(super) fn supports(hwnd: HWND, rect: RECT) -> bool {
    unsafe {
        if IsZoomed(hwnd) != 0
            || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) != 0
            || matches!(
                class_name(hwnd).as_str(),
                "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            )
        {
            return false;
        }
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL);
        if !monitor.is_null() {
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(monitor, &mut info) != 0 {
                let m = info.rcMonitor;
                if rect.left <= m.left + 2
                    && rect.top <= m.top + 2
                    && rect.right >= m.right - 2
                    && rect.bottom >= m.bottom - 2
                {
                    return false;
                }
            }
        }
        true
    }
}
