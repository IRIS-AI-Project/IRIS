use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;

use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows_sys::Win32::UI::Controls::Dialogs::*;

use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

pub fn checked(value: windows_sys::core::BOOL) -> io::Result<()> {
    (value != 0)
        .then_some(())
        .ok_or_else(io::Error::last_os_error)
}

pub fn report(owner: HWND, message: impl AsRef<OsStr>) {
    unsafe {
        MessageBoxW(
            owner,
            wide(message).as_ptr(),
            windows_sys::w!("Iris Tiny"),
            MB_OK | MB_ICONWARNING,
        );
    }
}

pub fn register(class: windows_sys::core::PCWSTR, proc: WNDPROC) -> io::Result<()> {
    unsafe {
        let spec = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: proc,
            hInstance: GetModuleHandleW(null()),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: class,
            ..Default::default()
        };
        (RegisterClassExW(&spec) != 0 || GetLastError() == ERROR_CLASS_ALREADY_EXISTS)
            .then_some(())
            .ok_or_else(io::Error::last_os_error)
    }
}

pub fn popup(class: windows_sys::core::PCWSTR, title: &str, ex: u32) -> io::Result<HWND> {
    let hwnd = unsafe {
        CreateWindowExW(
            ex | WS_EX_TOOLWINDOW,
            class,
            wide(title).as_ptr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        )
    };
    (!hwnd.is_null())
        .then_some(hwnd)
        .ok_or_else(io::Error::last_os_error)
}

pub fn rect(hwnd: HWND) -> RECT {
    let mut bounds = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut bounds) };
    bounds
}

pub fn cursor() -> POINT {
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point) };
    point
}

pub fn work_area(point: POINT) -> RECT {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        if GetMonitorInfoW(MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST), &mut info) != 0 {
            return info.rcWork;
        }
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            (&mut info.rcWork as *mut RECT).cast(),
            0,
        );
    }
    info.rcWork
}

pub fn constrain(p: POINT, size: [i32; 2], work: RECT) -> POINT {
    POINT {
        x: p.x.clamp(work.left, (work.right - size[0]).max(work.left)),
        y: p.y.clamp(work.top, (work.bottom - size[1]).max(work.top)),
    }
}

pub fn move_to(hwnd: HWND, point: POINT) {
    unsafe {
        SetWindowPos(
            hwnd,
            null_mut(),
            point.x,
            point.y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        );
    }
}

pub fn place(hwnd: HWND, point: POINT, size: [i32; 2]) {
    unsafe {
        SetWindowPos(
            hwnd,
            null_mut(),
            point.x,
            point.y,
            size[0],
            size[1],
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        );
    }
}

pub fn motion_enabled() -> bool {
    let mut enabled = 1i32;
    unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&mut enabled as *mut i32).cast(),
            0,
        );
    }
    enabled != 0
}

pub fn high_contrast() -> bool {
    let mut config = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            config.cbSize,
            (&mut config as *mut HIGHCONTRASTW).cast(),
            0,
        );
    }
    config.dwFlags & HCF_HIGHCONTRASTON != 0
}

pub fn select_iris(owner: HWND) -> io::Result<Option<PathBuf>> {
    let mut filename = [0u16; 32768];
    let filter = wide("Приложение Iris (Iris.exe)\0Iris.exe\0");
    let mut request = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: filter.as_ptr(),
        lpstrFile: filename.as_mut_ptr(),
        nMaxFile: filename.len() as u32,
        lpstrTitle: windows_sys::w!("Выберите полноценное приложение Iris"),
        Flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    unsafe {
        if GetOpenFileNameW(&mut request) == 0 {
            let error = CommDlgExtendedError();
            return if error == 0 {
                Ok(None)
            } else {
                Err(io::Error::other(format!(
                    "Диалог выбора Iris завершился с кодом {error}"
                )))
            };
        }
    }
    let limit = filename
        .iter()
        .position(|&value| value == 0)
        .unwrap_or(filename.len());
    Ok(Some(
        std::ffi::OsString::from_wide(&filename[..limit]).into(),
    ))
}
