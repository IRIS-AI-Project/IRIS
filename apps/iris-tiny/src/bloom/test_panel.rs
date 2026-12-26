use super::life::Look;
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
const LOOKS: [(Look, f32, &str); 14] = [
    (Look::Quick, 1., "Быстрый миг"),
    (Look::Soft, -1., "Мягкий миг"),
    (Look::Double, 1., "Двойное моргание"),
    (Look::Flutter, -1., "Трепет век"),
    (Look::Drowsy, 1., "Клюёт носом"),
    (Look::Nestle, -1., "Зажмурилась"),
    (Look::Wink, -1., "Подмигнуть слева"),
    (Look::Wink, 1., "Подмигнуть справа"),
    (Look::Bashful, 1., "Робко подмигнуть"),
    (Look::Peek, -1., "Подсмотреть"),
    (Look::Aside, 1., "Взгляд в сторону"),
    (Look::Again, -1., "Оглянуться ещё раз"),
    (Look::Ponder, 1., "Взгляд вверх"),
    (Look::Beam, -1., "Довольный прищур"),
];

pub(super) fn look_for(action: usize) -> Option<(Look, f32)> {
    if action == 2 {
        return Some((Look::Blink, 1.));
    }
    LOOKS
        .get(action.checked_sub(BUTTONS.len() + 1)?)
        .map(|&(look, side, _)| (look, side))
}

const BUTTONS: [&str; 22] = [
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
    "Улечься спать",
    "Ирис слушает",
    "Ирис говорит",
    "Игривость",
    "Радость",
    "Нежность",
    "Переживает",
    "Хмурится",
    "Устала",
    "Заслушалась",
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

pub(super) fn show(owner: HWND) -> io::Result<()> {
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
            115 + (BUTTONS.len() + LOOKS.len()).div_ceil(2) as i32 * 30,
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
                "Выбери реакцию и посмотри на Bloom.\r\nВнизу можно попробовать моргания и взгляды."
            ),
            WS_CHILD | WS_VISIBLE,
            12,
            12,
            386,
            38,
            hwnd,
            null_mut(),
            instance,
            null(),
        );
        let font = GetStockObject(DEFAULT_GUI_FONT) as usize;
        SendMessageW(label, WM_SETFONT, font, 0);
        let labels = BUTTONS
            .iter()
            .copied()
            .chain(LOOKS.iter().map(|item| item.2));
        for (index, label) in labels.enumerate() {
            let button = CreateWindowExW(
                0,
                w!("BUTTON"),
                win::wide(label).as_ptr(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | if index == 0 { WS_GROUP } else { 0 },
                12 + (index % 2) as i32 * 196,
                58 + (index / 2) as i32 * 30 + if index >= BUTTONS.len() { 8 } else { 0 },
                186,
                26,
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
