#![allow(unsafe_op_in_unsafe_fn)]
// Compact native input window for commands that need additional text.
use crate::{glass, panel, quick, selection::Source, win};
use std::{
    io,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::{DRAWITEMSTRUCT, EM_LINESCROLL, EM_SETLIMITTEXT},
        Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_ESCAPE, VK_RETURN, VK_SHIFT},
        Shell::{DefSubclassProc, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

const CLASS: windows_sys::core::PCWSTR = windows_sys::w!("IrisTiny.CommandInput");
const CLOUD_CLASS: windows_sys::core::PCWSTR = windows_sys::w!("IrisTiny.CommandClouds");
const SUBMIT: usize = 1;
const CANCEL: usize = 2;
const PASTE: usize = 3;
const EDITOR: usize = 4;
const FILES: usize = 5;
const IRIS: usize = 6;
const MORE: usize = 7;
const CONTEXT: usize = 8;

pub enum Event {
    Cancel,
    Open(u32),
    Submit(String, String),
}

struct State {
    window: HWND,
    backdrop: HWND,
    body: HWND,
    extra: HWND,
    brush: HBRUSH,
    font: HFONT,
    small: HFONT,
    hot: HWND,
    dpi: u32,
    action: u32,
    selection: String,
    pending: usize,
    expanded: usize,
}

pub struct Prompt {
    state: Box<State>,
}

const CAPTION: usize = 103;
const WIDTH: i32 = 372;
const BUTTON_HEIGHT: i32 = 42;
const HEADING: usize = 104;
const SS_ENDELLIPSIS: u32 = 0x4000;

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
    if !state.is_null() {
        match msg {
            WM_CLOSE => {
                (*state).pending = CANCEL;
                return 0;
            }
            WM_COMMAND => {
                let id = w & 0xffff;
                if matches!(
                    id,
                    SUBMIT | CANCEL | PASTE | EDITOR | FILES | IRIS | MORE | CONTEXT
                ) && w >> 16 == 0
                {
                    (*state).pending = id;
                    return 0;
                }
            }
            WM_MOVE if !(*state).backdrop.is_null() => {
                let r = win::rect(hwnd);
                SetWindowPos(
                    (*state).backdrop,
                    null_mut(),
                    r.left,
                    r.top,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            WM_NCHITTEST => return HTCAPTION as isize,
            WM_ERASEBKGND | WM_PRINTCLIENT => {
                let mut rect = RECT::default();
                GetClientRect(hwnd, &mut rect);
                let dc = w as HDC;
                if win::high_contrast() {
                    FillRect(dc, &rect, GetSysColorBrush(COLOR_WINDOW));
                } else {
                    FillRect(dc, &rect, (*state).brush);
                }
                return 1;
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT => {
                let dc = w as HDC;
                if win::high_contrast() {
                    SetTextColor(dc, GetSysColor(COLOR_WINDOWTEXT));
                    SetBkColor(dc, GetSysColor(COLOR_WINDOW));
                    return GetSysColorBrush(COLOR_WINDOW) as LRESULT;
                }
                let secondary = GetDlgCtrlID(l as HWND) as usize == CAPTION;
                SetTextColor(dc, if secondary { glass::MUTED } else { glass::TEXT });
                SetBkColor(dc, glass::GRAPHITE);
                return (*state).brush as LRESULT;
            }
            WM_DRAWITEM if l != 0 => {
                let item = &*(l as *const DRAWITEMSTRUCT);
                panel::draw_button_with_radius(
                    item,
                    (*state).small,
                    &read_text(item.hwndItem),
                    item.CtlID as usize == SUBMIT,
                    f32::from((*state).hot == item.hwndItem),
                    21,
                );
                return 1;
            }
            _ => {}
        }
    }
    DefWindowProcW(hwnd, msg, w, l)
}

// Win32 multiline edits do not support the native cue banner.
unsafe extern "system" fn edit_hint(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    let result = DefSubclassProc(hwnd, msg, w, l);
    if !matches!(msg, WM_PAINT | WM_PRINTCLIENT) || GetWindowTextLengthW(hwnd) != 0 {
        return result;
    }
    let own_dc = msg == WM_PAINT;
    let dc = if own_dc { GetDC(hwnd) } else { w as HDC };
    if !dc.is_null() {
        let saved = SaveDC(dc);
        let mut rect = RECT::default();
        GetClientRect(hwnd, &mut rect);
        rect.left = panel::pixels(11, windows_sys::Win32::UI::HiDpi::GetDpiForWindow(hwnd));
        SelectObject(dc, SendMessageW(hwnd, WM_GETFONT, 0, 0) as HGDIOBJ);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(
            dc,
            if win::high_contrast() {
                GetSysColor(COLOR_GRAYTEXT)
            } else {
                glass::MUTED
            },
        );
        DrawTextW(
            dc,
            windows_sys::w!("Введите текст"),
            -1,
            &mut rect,
            DT_TOP | DT_SINGLELINE | DT_NOPREFIX,
        );
        RestoreDC(dc, saved);
        if own_dc {
            ReleaseDC(hwnd, dc);
        }
    }
    result
}

fn footer_y(action: u32, selection: &str) -> i32 {
    match action {
        quick::ASK => 146,
        quick::LANGUAGE if selection.is_empty() => 258,
        quick::LANGUAGE => 118,
        _ => 138,
    }
}
// Keep the gap transparent and outside the native input region.
unsafe fn shape_prompt(
    window: HWND,
    dpi: u32,
    footer: i32,
    height: i32,
    ask: bool,
    expanded: bool,
    edge: i32,
) {
    let px = |n| panel::pixels(n, dpi);
    let radius = px(40) - edge * 2;
    let inset = if ask { 18 } else { 36 };
    let input = CreateRoundRectRgn(
        edge,
        edge,
        px(WIDTH) - edge,
        px(footer - 17) - edge,
        px(glass::PROMPT_RADIUS * 2) - edge * 2,
        px(glass::PROMPT_RADIUS * 2) - edge * 2,
    );
    let actions = CreateRoundRectRgn(
        px(inset) + edge,
        px(footer - 4) + edge,
        px(WIDTH - inset) - edge,
        height - edge,
        if expanded { radius } else { px(52) - edge * 2 },
        if expanded { radius } else { px(52) - edge * 2 },
    );
    let applied = !input.is_null()
        && !actions.is_null()
        && CombineRgn(input, input, actions, RGN_OR) != 0
        && SetWindowRgn(window, input, 1) != 0;
    if !actions.is_null() {
        DeleteObject(actions);
    }
    if !applied {
        if !input.is_null() {
            DeleteObject(input);
        }
        panel::shape_window(window, px(WIDTH), height, dpi);
    }
}

fn layout_clouds(s: &State, height: i32, expanded: bool) {
    let footer = footer_y(s.action, &s.selection);
    let ask = s.action == quick::ASK;
    let width = panel::pixels(WIDTH, s.dpi);
    let edge = if !s.backdrop.is_null() {
        if let Ok(mut bitmap) = panel::Bitmap::new([width, height]) {
            glass::prompt_clouds(
                bitmap.pixels(),
                [width, height],
                s.dpi as f32 / 96.,
                footer as f32,
                if ask { 18. } else { 36. },
                expanded,
            );
            let r = win::rect(s.window);
            bitmap.present(
                s.backdrop,
                POINT {
                    x: r.left,
                    y: r.top,
                },
                255,
            );
            2
        } else {
            unsafe {
                ShowWindow(s.backdrop, SW_HIDE);
            }
            0
        }
    } else {
        0
    };
    unsafe { shape_prompt(s.window, s.dpi, footer, height, ask, expanded, edge) };
}

fn context_label(selection: &str, open: bool) -> String {
    if open {
        "Свернуть".into()
    } else if selection.is_empty() {
        "+ Контекст".into()
    } else {
        format!("{} симв.", selection.chars().count())
    }
}
impl Prompt {
    fn expand(&mut self, section: usize) {
        let s = &mut self.state;
        let next = if section == s.expanded { 0 } else { section };
        let footer = footer_y(s.action, &s.selection);
        let extra = match next {
            MORE => 46,
            CONTEXT if s.selection.is_empty() => 166,
            CONTEXT => 118,
            _ => 0,
        };
        let size = [WIDTH, footer + 48 + extra].map(|n| panel::pixels(n, s.dpi));
        let r = win::rect(s.window);
        let pos = POINT {
            x: r.left,
            y: r.top,
        };
        let pos = win::constrain(pos, size, win::work_area(pos));
        unsafe {
            for (id, visible) in [
                (100, next == CONTEXT),
                (PASTE, next == CONTEXT),
                (EDITOR, next == MORE),
                (FILES, next == MORE),
                (IRIS, next == MORE),
            ] {
                let c = GetDlgItem(s.window, id as i32);
                if !c.is_null() {
                    ShowWindow(c, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
                }
            }
            SetWindowTextW(
                GetDlgItem(s.window, CONTEXT as i32),
                win::wide(context_label(&read_text(s.body), next == CONTEXT)).as_ptr(),
            );
            win::place(s.window, pos, size);
            layout_clouds(s, size[1], next != 0);
            InvalidateRect(s.window, null(), 1);
            if !cfg!(test) {
                SetFocus(if next == CONTEXT && s.selection.is_empty() {
                    s.body
                } else {
                    s.extra
                });
            }
        }
        s.expanded = next;
    }

    pub fn show(
        anchor: POINT,
        dpi: u32,
        action: u32,
        selection: &str,
        name: Option<&str>,
        partial: bool,
    ) -> io::Result<Self> {
        win::register(CLASS, Some(window_proc))?;
        let ask = action == quick::ASK;
        let language = action == quick::LANGUAGE;
        let footer = footer_y(action, selection);
        let scale = |v| panel::pixels(v, dpi);
        let width = scale(WIDTH);
        let height = scale(footer + 48);
        let pos = win::constrain(
            POINT {
                x: anchor.x - width / 2,
                y: anchor.y - height / 2,
            },
            [width, height],
            win::work_area(anchor),
        );
        let backdrop = if win::high_contrast() {
            null_mut()
        } else {
            win::register(CLOUD_CLASS, Some(DefWindowProcW))
                .and_then(|()| {
                    win::popup(
                        CLOUD_CLASS,
                        "",
                        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                    )
                })
                .unwrap_or(null_mut())
        };
        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                CLASS,
                windows_sys::w!("Iris Tiny"),
                WS_POPUP | WS_CLIPCHILDREN,
                pos.x,
                pos.y,
                width,
                height,
                backdrop,
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            )
        };
        if window.is_null() {
            let error = io::Error::last_os_error();
            if !backdrop.is_null() {
                unsafe { DestroyWindow(backdrop) };
            }
            return Err(error);
        }
        let mut p = Self {
            state: Box::new(State {
                window,
                backdrop,
                body: null_mut(),
                extra: null_mut(),
                action,
                selection: selection.to_owned(),
                brush: unsafe { CreateSolidBrush(glass::GRAPHITE) },
                font: panel::native_font_with_face(dpi, 17, 450, windows_sys::w!("Segoe UI")),
                small: panel::native_font_with_face(dpi, 17, 500, windows_sys::w!("Segoe UI")),
                dpi,
                hot: null_mut(),
                pending: 0,
                expanded: 0,
            }),
        };
        unsafe {
            layout_clouds(&p.state, height, false);
            if p.state.brush.is_null() || p.state.font.is_null() || p.state.small.is_null() {
                return Err(io::Error::last_os_error());
            }
            SetWindowLongPtrW(
                window,
                GWLP_USERDATA,
                (&mut *p.state as *mut State) as isize,
            );
        }
        let child =
            |class: &str, title: &str, style: u32, x, y, w, h, id: usize| -> io::Result<HWND> {
                let hwnd = unsafe {
                    CreateWindowExW(
                        0,
                        win::wide(class).as_ptr(),
                        win::wide(title).as_ptr(),
                        WS_CHILD | WS_VISIBLE | style,
                        scale(x),
                        scale(y),
                        scale(w),
                        scale(h),
                        window,
                        id as _,
                        GetModuleHandleW(null()),
                        null(),
                    )
                };
                if hwnd.is_null() {
                    return Err(io::Error::last_os_error());
                }
                unsafe {
                    let font = if class == "BUTTON" || id == CAPTION {
                        p.state.small
                    } else {
                        p.state.font
                    };
                    SendMessageW(hwnd, WM_SETFONT, font as usize, 1);
                }
                Ok(hwnd)
            };
        let action_title = super::palette::action_title(action);
        let title = if partial {
            "Проверьте фрагменты выделения"
        } else if let Some(name) = name {
            name
        } else {
            match action {
                quick::ASK => "Что сделать?",
                quick::LANGUAGE => "Язык перевода",
                quick::POLITE => "Официальный ответ",
                _ => action_title
                    .split_once(" · ")
                    .map_or(action_title.as_str(), |(_, label)| label),
            }
        };
        child("STATIC", title, SS_ENDELLIPSIS, 21, 15, 330, 25, HEADING)?;
        let multi = WS_TABSTOP | (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32;
        let extra = if ask {
            child("EDIT", "", multi, 22, 65, 328, 48, 101)?
        } else if language {
            child(
                "EDIT",
                "",
                WS_TABSTOP | ES_AUTOHSCROLL as u32,
                22,
                53,
                328,
                24,
                101,
            )?
        } else {
            null_mut()
        };
        let toggle = ask || language && !selection.is_empty();
        let top = if toggle {
            footer + 48
        } else if language {
            108
        } else {
            65
        };
        if language && !toggle {
            child("STATIC", "Исходный текст", 0, 18, 89, 284, 20, CAPTION)?;
        }
        let style = if selection.is_empty() {
            multi
        } else {
            multi | ES_READONLY as u32
        };
        let display = selection.replace("\r\n", "\n").replace('\n', "\r\n");
        let body = child(
            "EDIT",
            &display,
            style,
            22,
            top,
            328,
            if !ask && !language { 46 } else { 110 },
            100,
        )?;
        unsafe {
            SendMessageW(body, EM_SETLIMITTEXT, 12000, 0);
        }
        unsafe {
            if ask {
                SetWindowSubclass(extra, Some(edit_hint), 1, 0);
            }
            if selection.is_empty() {
                SetWindowSubclass(body, Some(edit_hint), 1, 0);
            }
        }
        if toggle {
            unsafe {
                ShowWindow(body, SW_HIDE);
            }
        }
        let button = |id, label: &str, x, y, w| {
            child(
                "BUTTON",
                label,
                WS_TABSTOP | BS_OWNERDRAW as u32,
                x,
                y,
                w,
                BUTTON_HEIGHT,
                id,
            )
        };
        if toggle {
            let label = context_label(selection, false);
            button(
                CONTEXT,
                &label,
                if ask { 26 } else { 46 },
                footer,
                if ask { 121 } else { 132 },
            )?;
        } else {
            button(PASTE, "Из буфера", 46, footer, 132)?;
        }
        if ask {
            button(MORE, "Ещё", 150, footer, 59)?;
            for (id, name, x, w) in [
                (EDITOR, "Редактор", 18, 92),
                (FILES, "Файлы", 116, 76),
                (IRIS, "Открыть Iris", 198, 104),
            ] {
                let b = button(id, name, x, footer + 44, w)?;
                unsafe {
                    ShowWindow(b, SW_HIDE);
                }
            }
            if selection.is_empty() {
                let b = button(PASTE, "Из буфера", 18, footer + 166, 104)?;
                unsafe {
                    ShowWindow(b, SW_HIDE);
                }
            }
        }
        let label = match action {
            quick::ASK => "Отправить",
            quick::LANGUAGE | quick::TRANSLATE => "Перевести",
            quick::FIRST => "Исправить",
            quick::EXPLAIN => "Объяснить",
            quick::REPLY
            | quick::BRIEF
            | quick::REPLY_FRIENDLY
            | quick::POLITE
            | quick::DECLINE => "Составить",
            _ => "Выполнить",
        };
        button(SUBMIT, label, if ask { 212 } else { 190 }, footer + 1, 138)?;
        if !extra.is_null() {
            unsafe {
                SendMessageW(
                    extra,
                    EM_SETLIMITTEXT,
                    if action == quick::LANGUAGE { 80 } else { 12000 },
                    0,
                );
            }
        }
        p.state.body = body;
        p.state.extra = extra;
        unsafe {
            if cfg!(test) {
                return Ok(p);
            }
            if !backdrop.is_null() {
                ShowWindow(backdrop, SW_SHOWNOACTIVATE);
            }
            ShowWindow(window, SW_SHOW);
            SetForegroundWindow(window);
            SetFocus(if !extra.is_null() { extra } else { body });
        }
        Ok(p)
    }

    pub fn active(&self) -> bool {
        unsafe { GetForegroundWindow() == self.state.window }
    }

    pub fn handle(&mut self, msg: &mut MSG) -> bool {
        let w = self.state.window;
        if msg.hwnd != w && unsafe { IsChild(w, msg.hwnd) } == 0 {
            return false;
        }
        if msg.message == WM_MOUSEWHEEL {
            let pt = msg.pt;
            let edit = if self.state.action == quick::ASK
                && unsafe { WindowFromPoint(pt) } == self.state.extra
            {
                self.state.extra
            } else {
                self.state.body
            };
            let lines = -((msg.wParam >> 16) as i16 as i32).signum() * 3;
            unsafe {
                SendMessageW(edit, EM_LINESCROLL, 0, lines as isize);
            }
            return true;
        }
        if msg.message == WM_KEYDOWN {
            if msg.wParam == VK_ESCAPE as usize {
                self.state.pending = if self.state.expanded != 0 {
                    self.state.expanded
                } else {
                    CANCEL
                };
                return true;
            }
            if msg.wParam == VK_RETURN as usize && unsafe { GetKeyState(VK_SHIFT as i32) } >= 0 {
                let id = unsafe { GetDlgCtrlID(msg.hwnd) } as usize;
                self.state.pending =
                    if matches!(id, CANCEL | PASTE | EDITOR | FILES | IRIS | MORE | CONTEXT) {
                        id
                    } else {
                        SUBMIT
                    };
                return true;
            }
        }
        // IsDialogMessage handles Tab and Shift+Tab between the native controls.
        if msg.message == WM_KEYDOWN && msg.wParam == 9 {
            return unsafe { IsDialogMessageW(w, msg) != 0 };
        }
        false
    }

    pub fn poll(&mut self) -> Option<Event> {
        unsafe {
            let hot = WindowFromPoint(win::cursor());
            let hot = if GetParent(hot) == self.state.window && (1..=8).contains(&GetDlgCtrlID(hot))
            {
                hot
            } else {
                null_mut()
            };
            if hot != self.state.hot {
                for h in [self.state.hot, hot] {
                    if !h.is_null() {
                        InvalidateRect(h, null(), 0);
                    }
                }
                self.state.hot = hot;
            }
        }
        let pending = std::mem::take(&mut self.state.pending);
        match pending {
            MORE | CONTEXT => {
                self.expand(pending);
                None
            }
            CANCEL => Some(Event::Cancel),
            EDITOR => Some(Event::Open(crate::panel::EDITOR)),
            FILES => Some(Event::Open(crate::panel::FILES)),
            IRIS => Some(Event::Open(crate::panel::OPEN_IRIS)),
            PASTE => {
                if self.state.selection.is_empty()
                    && let Ok(source) = Source::clipboard()
                {
                    unsafe {
                        SetWindowTextW(self.state.body, win::wide(&source.text).as_ptr());
                    }
                }
                None
            }
            SUBMIT => {
                let body = if self.state.selection.is_empty() {
                    read_text(self.state.body)
                } else {
                    self.state.selection.clone()
                };
                let extra = if self.state.extra.is_null() {
                    String::new()
                } else {
                    read_text(self.state.extra)
                };
                if self.state.action == quick::ASK {
                    if extra.trim().is_empty() {
                        unsafe {
                            SetFocus(self.state.extra);
                        }
                        return None;
                    }
                    Some(Event::Submit(body, extra))
                } else if self.state.action == quick::LANGUAGE {
                    let language = extra.trim().chars().take(80).collect::<String>();
                    if body.trim().is_empty() || language.is_empty() {
                        unsafe {
                            SetFocus(if language.is_empty() {
                                self.state.extra
                            } else {
                                self.state.body
                            });
                        }
                        return None;
                    }
                    Some(Event::Submit(
                        body,
                        format!(
                            "Переведи текст на язык: {language}. Сохрани смысл и форматирование."
                        ),
                    ))
                } else if body.trim().is_empty() {
                    unsafe {
                        SetFocus(self.state.body);
                    }
                    None
                } else {
                    Some(Event::Submit(body, String::new()))
                }
            }
            _ => None,
        }
    }
}

fn read_text(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd).clamp(0, 12000) as usize;
        let mut buf = vec![0u16; len + 1];
        let count = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
        String::from_utf16_lossy(&buf[..count])
    }
}

impl Drop for Prompt {
    fn drop(&mut self) {
        unsafe {
            SetWindowLongPtrW(self.state.window, GWLP_USERDATA, 0);
            DestroyWindow(self.state.window);
            if !self.state.backdrop.is_null() {
                DestroyWindow(self.state.backdrop);
            }
            if !self.state.small.is_null() {
                DeleteObject(self.state.small);
            }
            if !self.state.font.is_null() {
                DeleteObject(self.state.font);
            }
            if !self.state.brush.is_null() {
                DeleteObject(self.state.brush);
            }
        }
    }
}

#[test]
fn native_prompt_submission() {
    for (action, context, extra) in [
        (quick::ASK, "", "Вопрос"),
        (quick::ASK, "Текст", "Вопрос"),
        (quick::LANGUAGE, "Текст", "Итальянский"),
        (quick::LAYOUT, "", ""),
    ] {
        let mut p = Prompt::show(POINT::default(), 96, action, context, None, false).unwrap();
        unsafe {
            if action == quick::LAYOUT {
                SetWindowTextW(p.state.body, win::wide("ghbdtn").as_ptr());
            } else {
                SetWindowTextW(p.state.extra, win::wide(extra).as_ptr());
            }
            SendMessageW(p.state.window, WM_COMMAND, SUBMIT, 0);
        }
        let Some(Event::Submit(text, task)) = p.poll() else {
            panic!("missing submit")
        };
        assert_eq!(
            text,
            if action == quick::LAYOUT {
                "ghbdtn"
            } else {
                context
            }
        );
        assert!(task.contains(extra));
        assert!(p.poll().is_none());
    }
}

#[test]
fn prompt_surfaces_match_result_metrics() {
    for dpi in [96, 120, 144, 192] {
        for (cmd, selection) in [
            (quick::ASK, "Контекст"),
            (quick::ASK, ""),
            (quick::LANGUAGE, "Текст"),
            (quick::TRANSLATE, ""),
            (quick::LAYOUT, ""),
        ] {
            let p = Prompt::show(POINT::default(), dpi, cmd, selection, None, false).unwrap();
            let hwnd = p.state.window;
            let bounds = win::rect(hwnd);
            assert_eq!(bounds.right - bounds.left, panel::pixels(WIDTH, dpi));
            unsafe {
                assert_eq!(
                    GetWindowLongW(hwnd, GWL_STYLE) as u32 & (WS_CAPTION | WS_SYSMENU),
                    0
                );
                assert_eq!(
                    GetWindowLongW(p.state.body, GWL_STYLE) as u32 & (WS_VSCROLL | WS_BORDER),
                    0
                );
                let mut child = GetWindow(hwnd, GW_CHILD);
                let mut areas = Vec::new();
                while !child.is_null() {
                    if GetWindowLongW(child, GWL_STYLE) as u32 & WS_VISIBLE == 0 {
                        child = GetWindow(child, GW_HWNDNEXT);
                        continue;
                    }
                    let r = win::rect(child);
                    assert!(
                        r.left >= bounds.left
                            && r.right <= bounds.right
                            && r.top >= bounds.top
                            && r.bottom <= bounds.bottom
                    );
                    for other in &areas {
                        assert_eq!(IntersectRect(&mut RECT::default(), &r, other), 0);
                    }
                    areas.push(r);
                    if (1..=8).contains(&GetDlgCtrlID(child)) {
                        assert_eq!(r.bottom - r.top, panel::pixels(BUTTON_HEIGHT, dpi));
                    }
                    child = GetWindow(child, GW_HWNDNEXT);
                }
            }
        }
    }
}

#[test]
fn compact_context_survives_menu_switches() {
    let mut p = Prompt::show(POINT::default(), 96, quick::ASK, "", None, false).unwrap();
    let w = p.state.window;
    let height = || {
        let r = win::rect(w);
        r.bottom - r.top
    };
    assert_eq!(height(), 194);
    p.expand(CONTEXT);
    assert_eq!(height(), 360);
    unsafe {
        SetWindowTextW(p.state.body, win::wide("Текст").as_ptr());
    }
    p.expand(MORE);
    assert_eq!(height(), 240);
    p.expand(MORE);
    assert_eq!(height(), 194);
    assert_eq!(read_text(p.state.body), "Текст");
    assert_eq!(
        read_text(unsafe { GetDlgItem(w, CONTEXT as i32) }),
        "5 симв."
    );
}
