use crate::win;
use std::{
    io,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::{
            COLOR_WINDOW, DEFAULT_GUI_FONT, FillRect, GetStockObject, GetSysColorBrush, HDC,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    w,
};

const CLASS: windows_sys::core::PCWSTR = w!("IrisTiny.BloomTest");
pub(crate) const EVENT: u32 = WM_APP + 40;
const BUTTONS: [&str; 12] = [
    "Обычное поведение",
    "Моргание",
    "Любопытство",
    "Довольство",
    "Удивление",
    "Смущение",
    "Сонливость",
    "Спрятаться в бутон",
    "Пробуждение",
    "Сердечко",
    "Задумчивость",
    "Толчок",
];

unsafe extern "system" fn proc(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match message {
            WM_ERASEBKGND => {
                let mut area = RECT::default();
                GetClientRect(hwnd, &mut area);
                FillRect(wp as HDC, &area, GetSysColorBrush(COLOR_WINDOW));
                1
            }
            WM_COMMAND if lp != 0 && wp >> 16 == 0 => {
                PostMessageW(GetWindow(hwnd, GW_OWNER), EVENT, wp & 0xffff, 0);
                0
            }
            WM_CLOSE => {
                PostMessageW(GetWindow(hwnd, GW_OWNER), EVENT, 0, 0);
                DestroyWindow(hwnd);
                0
            }
            _ => DefWindowProcW(hwnd, message, wp, lp),
        }
    }
}

pub(crate) fn show(owner: HWND) -> io::Result<()> {
    win::register(CLASS, Some(proc))?;
    unsafe {
        let existing = FindWindowW(CLASS, null());
        if !existing.is_null() {
            ShowWindow(existing, SW_SHOWNORMAL);
            SetForegroundWindow(existing);
            return Ok(());
        }
        let instance = GetModuleHandleW(null());
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST,
            CLASS,
            w!("Проверка Bloom"),
            WS_CAPTION | WS_SYSMENU,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            422,
            338,
            owner,
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            return Err(io::Error::last_os_error());
        }
        let label = CreateWindowExW(
            0,
            w!("STATIC"),
            w!(
                "Реакции видны на Bloom на рабочем столе.\r\nПеретащи его мышью для проверки захвата и падения.\r\nCtrl+Shift+Q открывает обычное круговое меню."
            ),
            WS_CHILD | WS_VISIBLE,
            12,
            12,
            386,
            58,
            hwnd,
            null_mut(),
            instance,
            null(),
        );
        let font = GetStockObject(DEFAULT_GUI_FONT) as usize;
        SendMessageW(label, WM_SETFONT, font, 0);
        for (index, label) in BUTTONS.iter().enumerate() {
            let button = CreateWindowExW(
                0,
                w!("BUTTON"),
                win::wide(label).as_ptr(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP,
                12 + (index % 2) as i32 * 196,
                78 + (index / 2) as i32 * 34,
                186,
                28,
                hwnd,
                (index + 1) as HMENU,
                instance,
                null(),
            );
            if button.is_null() {
                let error = io::Error::last_os_error();
                DestroyWindow(hwnd);
                return Err(error);
            }
            SendMessageW(button, WM_SETFONT, font, 0);
        }
        ShowWindow(hwnd, SW_SHOWNORMAL);
    }
    Ok(())
}

pub(crate) fn dialog_message(message: &mut MSG) -> bool {
    if message.message != WM_KEYDOWN {
        return false;
    }
    unsafe {
        let dialog = FindWindowW(CLASS, null());
        !dialog.is_null()
            && IsChild(dialog, message.hwnd) != 0
            && IsDialogMessageW(dialog, message) != 0
    }
}
