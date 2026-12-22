// Every unsafe entry point in this module is a Win32 FFI boundary tied to a live HWND.
#![allow(unsafe_op_in_unsafe_fn)]

use std::{
    ffi::OsString,
    io::{self, Read},
    mem::size_of,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr::{copy_nonoverlapping, null, null_mut},
    sync::{Mutex, MutexGuard, OnceLock},
    thread,
    time::Duration,
};

use windows_sys::Win32::{
    Foundation::{GlobalFree, HINSTANCE, HWND, RECT},
    Graphics::Gdi::*,
    System::{
        DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
        LibraryLoader::GetModuleHandleW,
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
    },
    UI::{
        Controls::Dialogs::{
            CommDlgExtendedError, GetOpenFileNameW, GetSaveFileNameW, OFN_EXPLORER,
            OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST,
            OPENFILENAMEW,
        },
        Controls::{DRAWITEMSTRUCT, EM_REPLACESEL, EM_SETLIMITTEXT, EM_SETSEL},
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE},
        WindowsAndMessaging::*,
    },
};

use crate::{glass, panel, win};
use std::time::Instant;
use windows_sys::Win32::Foundation::POINT;
const MORE: usize = 34;
const CLOSE: usize = 30;
const COPY: usize = 31;
const CLEAN: usize = 32;
const CASE: usize = 33;
const WINDOW_CLASS: &str = "IrisTinyToolsWindow";
const EDITOR_OPEN: usize = 21;
const EDITOR_SAVE_AS: usize = 22;
const FILES_ADD: usize = 10;
const FILES_REMOVE: usize = 11;
const FILES_COPY_PATH: usize = 12;
const CF_UNICODETEXT: u32 = 13;
const ERROR_CLASS_ALREADY_EXISTS: i32 = 1410;
const MAX_EDITOR_UTF16_UNITS: usize = 4 * 1024 * 1024;
const MAX_EDITOR_FILE_BYTES: u64 = 12 * 1024 * 1024;
use crate::glass::{GRAPHITE, TEXT};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Editor,
    Files,
}

impl Mode {
    fn slot(self) -> usize {
        match self {
            Self::Editor => 0,
            Self::Files => 1,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Editor => "Черновик Iris Tiny",
            Self::Files => "Файлы для Iris",
        }
    }

    fn size(self) -> (i32, i32) {
        match self {
            Self::Editor => (380, 222),
            Self::Files => (480, 290),
        }
    }

    fn minimum_size(self) -> (i32, i32) {
        match self {
            Self::Editor => (356, 208),
            Self::Files => (420, 220),
        }
    }
}

struct WindowState {
    mode: Mode,
    header: HWND,
    edit: HWND,
    list: HWND,
    status: HWND,
    actions: [HWND; 7],
    expanded: bool,
    fonts: [HFONT; 2],
    started: Instant,
    side: i32,
    transition: Option<(Instant, bool, POINT, i32)>,
    motion: bool,
    glow: [f32; 7],
    last: Instant,
    files: Vec<PathBuf>,
    dirty: bool,
    suppress_edit_change: bool,
    surface_brush: HBRUSH,
    image: Option<panel::Bitmap>,
}

struct ChildWindow<'a> {
    class_name: &'a str,
    label: &'a str,
    style: u32,
    bounds: (i32, i32, i32, i32),
    id: usize,
}

impl WindowState {
    fn new(mode: Mode) -> Self {
        Self {
            mode,
            header: null_mut(),
            edit: null_mut(),
            list: null_mut(),
            status: null_mut(),
            actions: [null_mut(); 7],
            expanded: false,
            fonts: [null_mut(); 2],
            started: Instant::now(),
            side: 1,
            transition: None,
            motion: win::motion_enabled(),
            glow: [0.; 7],
            last: Instant::now(),
            files: Vec::new(),
            dirty: false,
            suppress_edit_change: false,
            image: None,
            surface_brush: unsafe { CreateSolidBrush(GRAPHITE) },
        }
    }
}

static WINDOWS: OnceLock<Mutex<[isize; 2]>> = OnceLock::new();

fn windows() -> MutexGuard<'static, [isize; 2]> {
    WINDOWS
        .get_or_init(|| Mutex::new([0; 2]))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Shows a small native utility window owned by the Tiny avatar window.
/// Call this on the UI thread that dispatches the application's Win32 messages.
pub fn show(owner: HWND, mode: Mode) -> io::Result<()> {
    register_window_class()?;

    let existing = windows()[mode.slot()] as HWND;
    if !existing.is_null() && unsafe { IsWindow(existing) } != 0 {
        unsafe {
            reveal(existing, owner);
        }
        return Ok(());
    }

    let instance = module_instance()?;
    let (width, height) = mode.size();
    let class_name = wide(WINDOW_CLASS);
    let title = wide(mode.title());
    let window = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP | WS_CLIPCHILDREN,
            100,
            100,
            width,
            height,
            owner,
            null_mut(),
            instance,
            null(),
        )
    };
    if window.is_null() {
        return Err(io::Error::last_os_error());
    }

    let state = Box::into_raw(Box::new(WindowState::new(mode)));
    unsafe { SetWindowLongPtrW(window, GWLP_USERDATA, state as isize) };
    windows()[mode.slot()] = window as isize;
    if let Err(error) = unsafe { create_controls(window, state) } {
        unsafe { DestroyWindow(window) };
        return Err(error);
    }
    unsafe {
        reveal(window, owner);
    }
    Ok(())
}

impl Drop for WindowState {
    fn drop(&mut self) {
        for font in self.fonts {
            if !font.is_null() {
                unsafe {
                    DeleteObject(font);
                }
            }
        }
        if !self.surface_brush.is_null() {
            unsafe { DeleteObject(self.surface_brush) };
        }
    }
}

/// Gives Tab and arrow-key navigation to an open native tools window.
pub fn handle_dialog_message(
    message: &mut windows_sys::Win32::UI::WindowsAndMessaging::MSG,
) -> bool {
    let handles = *windows();
    for handle in handles {
        let window = handle as HWND;
        if window.is_null()
            || (message.hwnd != window && unsafe { IsChild(window, message.hwnd) } == 0)
        {
            continue;
        }
        if message.message == WM_MOUSEWHEEL {
            let ticks = (message.wParam >> 16) as i16 as i32;
            unsafe {
                if handle == handles[0] {
                    SendMessageW(
                        GetDlgItem(window, 100),
                        windows_sys::Win32::UI::Controls::EM_LINESCROLL,
                        0,
                        (-3 * ticks.signum()) as isize,
                    );
                } else {
                    let list = GetDlgItem(window, 201);
                    let top = SendMessageW(list, LB_GETTOPINDEX, 0, 0) as i32;
                    let count = SendMessageW(list, LB_GETCOUNT, 0, 0) as i32;
                    let next = (top - 3 * ticks.signum()).clamp(0, (count - 1).max(0));
                    SendMessageW(list, LB_SETTOPINDEX, next as usize, 0);
                }
            }
            return true;
        }
        if message.message == WM_KEYDOWN {
            let key = message.wParam;
            if key == VK_ESCAPE as usize {
                unsafe {
                    SendMessageW(window, WM_CLOSE, 0, 0);
                }
                return true;
            }
            if handle == handles[0] && unsafe { GetKeyState(VK_CONTROL as i32) } < 0 {
                let id = match key {
                    0x53 => EDITOR_SAVE_AS,
                    0x4f => EDITOR_OPEN,
                    0x0d => COPY,
                    0x41 => {
                        unsafe {
                            SendMessageW(GetDlgItem(window, 100), EM_SETSEL, 0, -1);
                        }
                        return true;
                    }
                    _ => 0,
                };
                if id != 0 {
                    unsafe {
                        SendMessageW(window, WM_COMMAND, id, 0);
                    }
                    return true;
                }
            }
        }
        if unsafe { IsDialogMessageW(window, message) } != 0 {
            return true;
        }
    }
    false
}

/// Returns false when the user cancels exit to keep an unsaved draft open.
/// Call this on the UI thread before the tray menu exits the process.
pub fn can_quit() -> bool {
    let window = windows()[Mode::Editor.slot()] as HWND;
    if window.is_null() || unsafe { IsWindow(window) } == 0 {
        return true;
    }
    let state = unsafe { GetWindowLongPtrW(window, GWLP_USERDATA) as *mut WindowState };
    if state.is_null() || unsafe { !(*state).dirty } {
        return true;
    }
    let prompt = wide("Черновик не сохранён. Закрыть Iris Tiny и удалить его?");
    let title = wide("Незавершённый черновик");
    unsafe {
        MessageBoxW(
            window,
            prompt.as_ptr(),
            title.as_ptr(),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        ) == IDYES
    }
}

fn register_window_class() -> io::Result<()> {
    let instance = module_instance()?;
    let class_name = wide(WINDOW_CLASS);
    let window_class = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(window_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        hIcon: null_mut(),
        hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
        hbrBackground: null_mut(),
        lpszMenuName: null(),
        lpszClassName: class_name.as_ptr(),
    };
    if unsafe { RegisterClassW(&window_class) } == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_CLASS_ALREADY_EXISTS) {
            return Err(error);
        }
    }
    Ok(())
}

fn module_instance() -> io::Result<HINSTANCE> {
    let instance = unsafe { GetModuleHandleW(null()) };
    if instance.is_null() {
        Err(io::Error::last_os_error())
    } else {
        Ok(instance)
    }
}

#[path = "tool_surface.rs"]
mod surface;
use surface::*;

unsafe fn create_controls(window: HWND, state: *mut WindowState) -> io::Result<()> {
    let child = |class_name, label, style, id| {
        create_child(
            window,
            ChildWindow {
                class_name,
                label,
                style: WS_CHILD | WS_VISIBLE | style,
                bounds: (0, 0, 1, 1),
                id,
            },
        )
    };
    let buttons: &[(usize, &str)] = match (*state).mode {
        Mode::Editor => {
            (*state).edit = child(
                "EDIT",
                "",
                WS_TABSTOP | (ES_MULTILINE | ES_WANTRETURN | ES_AUTOVSCROLL) as u32,
                100,
            )?;
            SendMessageW((*state).edit, EM_SETLIMITTEXT, MAX_EDITOR_UTF16_UNITS, 0);
            &[
                (EDITOR_OPEN, "Открыть"),
                (EDITOR_SAVE_AS, "Сохранить"),
                (CLEAN, "Пробелы"),
                (CASE, "Аа"),
                (COPY, "Копировать текст"),
                (CLOSE, "Закрыть"),
                (MORE, "Ещё"),
            ]
        }
        Mode::Files => {
            (*state).header = child("STATIC", "Файлы для Iris", 0, 200)?;
            (*state).list = child(
                "LISTBOX",
                "",
                WS_TABSTOP | (LBS_NOTIFY | LBS_HASSTRINGS | LBS_NOINTEGRALHEIGHT) as u32,
                201,
            )?;
            &[
                (FILES_ADD, "Добавить"),
                (FILES_REMOVE, "Убрать"),
                (FILES_COPY_PATH, "Копировать путь"),
                (CLOSE, "Закрыть"),
            ]
        }
    };
    (*state).status = child(
        "STATIC",
        if (*state).mode == Mode::Editor {
            "Введите текст или вставьте из буфера"
        } else {
            "Добавьте файл, чтобы скопировать его путь"
        },
        0x4000,
        101,
    )?;
    for (i, &(id, label)) in buttons.iter().enumerate() {
        (*state).actions[i] = child("BUTTON", label, WS_TABSTOP | BS_OWNERDRAW as u32, id)?;
    }
    Ok(())
}

unsafe fn create_child(parent: HWND, child: ChildWindow<'_>) -> io::Result<HWND> {
    let class_name = wide(child.class_name);
    let label = wide(child.label);
    let child = CreateWindowExW(
        0,
        class_name.as_ptr(),
        label.as_ptr(),
        child.style,
        child.bounds.0,
        child.bounds.1,
        child.bounds.2,
        child.bounds.3,
        parent,
        child.id as HMENU,
        module_instance()?,
        null(),
    );
    if child.is_null() {
        Err(io::Error::last_os_error())
    } else {
        Ok(child)
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    let state = GetWindowLongPtrW(window, GWLP_USERDATA) as *mut WindowState;
    if state.is_null() {
        return DefWindowProcW(window, message, wparam, lparam);
    }
    match message {
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            paint_surface(window, state);
            return 0;
        }
        WM_DRAWITEM if wparam != 0 && lparam != 0 => {
            draw_action(state, &*(lparam as *const DRAWITEMSTRUCT));
            return 1;
        }
        WM_TIMER if wparam == 1 => {
            frame(window, state);
            return 0;
        }
        WM_NCHITTEST => {
            let r = win::rect(window);
            let x = lparam as i16 as i32;
            let y = (lparam >> 16) as i16 as i32;
            let edge = panel::pixels(10, GetDpiForWindow(window));
            return if x > r.right - edge && y > r.bottom - 3 * edge {
                HTBOTTOMRIGHT
            } else if x > r.right - edge {
                HTRIGHT
            } else if y > r.bottom - edge {
                HTBOTTOM
            } else {
                HTCAPTION
            } as isize;
        }
        WM_DPICHANGED => {
            let area = *(lparam as *const RECT);
            win::place(
                window,
                POINT {
                    x: area.left,
                    y: area.top,
                },
                [area.right - area.left, area.bottom - area.top],
            );
            resize_controls(window, state);
            return 0;
        }
        WM_CTLCOLORDLG | WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            let dc = wparam as HDC;
            let contrast = win::high_contrast();
            SetBkColor(
                dc,
                if contrast {
                    GetSysColor(COLOR_WINDOW)
                } else {
                    GRAPHITE
                },
            );
            SetTextColor(
                dc,
                if contrast {
                    GetSysColor(COLOR_WINDOWTEXT)
                } else if lparam as HWND == (*state).status {
                    panel::rgb(190, 189, 185)
                } else {
                    TEXT
                },
            );
            return if contrast {
                GetSysColorBrush(COLOR_WINDOW)
            } else {
                (*state).surface_brush
            } as isize;
        }
        WM_SETTINGCHANGE => {
            (*state).motion = win::motion_enabled();
            if IsWindowVisible(window) != 0 {
                SetLayeredWindowAttributes(window, 0, 255, LWA_ALPHA);
                frame(window, state);
                InvalidateRect(window, null(), 1);
            }
        }
        WM_SIZE => {
            resize_controls(window, state);
        }
        WM_GETMINMAXINFO => {
            let state = GetWindowLongPtrW(window, GWLP_USERDATA) as *mut WindowState;
            if !state.is_null() {
                let info = &mut *(lparam as *mut MINMAXINFO);
                let minimum = (*state).mode.minimum_size();
                info.ptMinTrackSize.x = panel::pixels(minimum.0, GetDpiForWindow(window));
                info.ptMinTrackSize.y = panel::pixels(minimum.1, GetDpiForWindow(window));
                return 0;
            }
        }
        // Match DesktopAvatar blur, but keep the draft visible under its
        // owned file picker, overwrite prompt or error dialog.
        WM_ACTIVATE if wparam & 0xffff == WA_INACTIVE as usize => {
            let next = lparam as HWND;
            if IsWindowVisible(window) != 0
                && (next.is_null() || GetWindow(next, GW_OWNER) != window)
                && !matches!((*state).transition, Some((_, false, _, _)))
            {
                dismiss(window, state);
            }
        }
        WM_CLOSE => {
            // Hiding retains the editor's draft and the selected local file list.
            dismiss(window, state);
            return 0;
        }
        WM_COMMAND => {
            handle_command(window, state, wparam, lparam);
            return 0;
        }
        WM_NCDESTROY => {
            let state = GetWindowLongPtrW(window, GWLP_USERDATA) as *mut WindowState;
            if !state.is_null() {
                SetWindowLongPtrW(window, GWLP_USERDATA, 0);
                let slot = (*state).mode.slot();
                {
                    let mut handles = windows();
                    if handles[slot] == window as isize {
                        handles[slot] = 0;
                    }
                }
                drop(Box::from_raw(state));
            }
        }
        _ => {}
    }
    DefWindowProcW(window, message, wparam, lparam)
}

unsafe fn handle_command(window: HWND, state: *mut WindowState, wparam: usize, lparam: isize) {
    let id = wparam & 0xffff;
    let notification = ((wparam >> 16) & 0xffff) as u32;
    if (*state).mode == Mode::Editor && lparam as HWND == (*state).edit && notification == EN_CHANGE
    {
        if !(*state).suppress_edit_change {
            (*state).dirty = true;
            set_status(
                (*state).status,
                if GetWindowTextLengthW((*state).edit) == 0 {
                    "Введите текст или вставьте из буфера"
                } else {
                    "Черновик  ·  Ctrl + Enter — копировать"
                },
            );
        }
        return;
    }
    if notification != BN_CLICKED && (*state).mode == Mode::Editor {
        return;
    }
    match ((*state).mode, id) {
        (_, CLOSE | 2) => {
            SendMessageW(window, WM_CLOSE, 0, 0);
        }
        (Mode::Editor, MORE) => {
            (*state).expanded = !(*state).expanded;
            resize_controls(window, state);
        }
        (Mode::Editor, COPY | CASE | CLEAN) => edit_action(window, state, id),
        (Mode::Editor, EDITOR_OPEN) => open_editor_file(window, state),
        (Mode::Editor, EDITOR_SAVE_AS) => save_editor_file_as(window, state),
        (Mode::Files, FILES_ADD) => add_file(window, state),
        (Mode::Files, FILES_REMOVE) => remove_selected_file(state),
        (Mode::Files, FILES_COPY_PATH) => copy_selected_path(window, state),
        (Mode::Files, 201)
            if notification == windows_sys::Win32::UI::WindowsAndMessaging::LBN_DBLCLK =>
        {
            copy_selected_path(window, state)
        }
        _ => {}
    }
}

unsafe fn open_editor_file(window: HWND, state: *mut WindowState) {
    if (*state).dirty {
        let prompt = wide("Открытие файла заменит текущий черновик. Продолжить?");
        let title = wide("Черновик Iris Tiny");
        if MessageBoxW(
            window,
            prompt.as_ptr(),
            title.as_ptr(),
            MB_YESNO | MB_ICONWARNING,
        ) != IDYES
        {
            return;
        }
    }
    let path = match choose_path(window, false) {
        Ok(Some(path)) => path,
        Ok(None) => return,
        Err(error) => {
            show_error(window, &error);
            return;
        }
    };
    match read_text_file(&path) {
        Ok(contents) => {
            let contents = normalize_newlines(&contents);
            if contents.encode_utf16().count() > MAX_EDITOR_UTF16_UNITS {
                let error = io::Error::other("Файл слишком большой для локального черновика.");
                show_error(window, &error);
                return;
            }
            let text = wide(&contents);
            (*state).suppress_edit_change = true;
            let loaded = SetWindowTextW((*state).edit, text.as_ptr()) != 0;
            (*state).suppress_edit_change = false;
            if !loaded {
                show_error(window, &io::Error::last_os_error());
                return;
            }
            (*state).dirty = false;
            set_status((*state).status, &format!("Открыт файл {}", path.display()));
        }
        Err(error) => show_error(window, &error),
    }
}

unsafe fn save_editor_file_as(window: HWND, state: *mut WindowState) {
    let path = match choose_path(window, true) {
        Ok(Some(path)) => path,
        Ok(None) => return,
        Err(error) => {
            show_error(window, &error);
            return;
        }
    };
    let Some(contents) = editor_text((*state).edit) else {
        show_error(window, &io::Error::last_os_error());
        return;
    };
    if let Err(error) = std::fs::write(&path, contents) {
        show_error(window, &error);
        return;
    }
    (*state).dirty = false;
    set_status((*state).status, &format!("Сохранено в {}", path.display()));
}

unsafe fn editor_text(edit: HWND) -> Option<String> {
    let length = GetWindowTextLengthW(edit);
    if length < 0 {
        return None;
    }
    let mut buffer = vec![0u16; length as usize + 1];
    let read = GetWindowTextW(edit, buffer.as_mut_ptr(), buffer.len() as i32);
    if read < 0 {
        return None;
    }
    buffer.truncate(read as usize);
    Some(String::from_utf16_lossy(&buffer))
}

fn read_text_file(path: &Path) -> io::Result<String> {
    let file = std::fs::File::open(path)?;
    let mut contents = String::new();
    file.take(MAX_EDITOR_FILE_BYTES + 1)
        .read_to_string(&mut contents)?;
    if contents.len() as u64 > MAX_EDITOR_FILE_BYTES {
        return Err(io::Error::other(
            "Файл слишком большой для локального черновика.",
        ));
    }
    Ok(contents)
}

unsafe fn add_file(window: HWND, state: *mut WindowState) {
    let path = match choose_path(window, false) {
        Ok(Some(path)) => path,
        Ok(None) => return,
        Err(error) => {
            show_error(window, &error);
            return;
        }
    };
    if (*state).files.contains(&path) {
        set_status((*state).status, "Этот путь уже есть в списке.");
        return;
    }
    (*state).files.push(path);
    if let Err(error) = refresh_file_list(state) {
        show_error(window, &error);
    } else {
        set_status(
            (*state).status,
            "Файл добавлен локально. Передайте его путь Iris вручную.",
        );
    }
}

unsafe fn remove_selected_file(state: *mut WindowState) {
    let selection = SendMessageW((*state).list, LB_GETCURSEL, 0, 0) as i32;
    if selection < 0 || selection as usize >= (*state).files.len() {
        set_status((*state).status, "Выберите файл, который нужно убрать.");
        return;
    }
    (*state).files.remove(selection as usize);
    let _ = SendMessageW((*state).list, LB_DELETESTRING, selection as usize, 0);
    set_status((*state).status, "Файл убран из локального списка.");
}

unsafe fn copy_selected_path(window: HWND, state: *mut WindowState) {
    let selection = SendMessageW((*state).list, LB_GETCURSEL, 0, 0) as i32;
    let state = &*state;
    let path = if selection >= 0 {
        state.files.get(selection as usize).cloned()
    } else {
        None
    };
    let Some(path) = path else {
        set_status(
            state.status,
            "Выберите файл, путь которого нужно скопировать.",
        );
        return;
    };
    let path: Vec<u16> = path.as_os_str().encode_wide().collect();
    match copy_text_to_clipboard(window, &path) {
        Ok(()) => set_status(state.status, "Путь скопирован в буфер обмена."),
        Err(error) => show_error(window, &error),
    }
}

unsafe fn refresh_file_list(state: *mut WindowState) -> io::Result<()> {
    let list = (*state).list;
    SendMessageW(list, LB_RESETCONTENT, 0, 0);
    let labels: Vec<String> = (*state)
        .files
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    for label in labels {
        let label = wide(&label);
        if SendMessageW(list, LB_ADDSTRING, 0, label.as_ptr() as isize) < 0 {
            return Err(io::Error::other("Не удалось обновить список файлов."));
        }
    }
    Ok(())
}

fn choose_path(owner: HWND, save: bool) -> io::Result<Option<PathBuf>> {
    let filter = wide("Текстовые файлы (*.txt)\0*.txt\0Все файлы (*.*)\0*.*\0");
    let title = wide(if save {
        "Сохранить черновик как"
    } else {
        "Открыть файл"
    });
    let default_extension = wide("txt");
    let mut file = vec![0u16; 32_768];
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: filter.as_ptr(),
        lpstrFile: file.as_mut_ptr(),
        nMaxFile: file.len() as u32,
        lpstrTitle: title.as_ptr(),
        lpstrDefExt: default_extension.as_ptr(),
        Flags: OFN_EXPLORER
            | OFN_NOCHANGEDIR
            | if save {
                OFN_PATHMUSTEXIST | OFN_OVERWRITEPROMPT
            } else {
                OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST
            },
        ..Default::default()
    };

    let accepted = unsafe {
        if save {
            GetSaveFileNameW(&mut dialog)
        } else {
            GetOpenFileNameW(&mut dialog)
        }
    };
    if accepted == 0 {
        let code = unsafe { CommDlgExtendedError() };
        return if code == 0 {
            Ok(None)
        } else {
            Err(io::Error::other(format!(
                "Ошибка диалога файла Win32: {code:#x}"
            )))
        };
    }
    let length = file
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(file.len());
    Ok(Some(PathBuf::from(OsString::from_wide(&file[..length]))))
}

pub(crate) unsafe fn copy_text_to_clipboard(owner: HWND, text: &[u16]) -> io::Result<()> {
    let mut buffer = Vec::with_capacity(text.len() + 1);
    buffer.extend_from_slice(text);
    buffer.push(0);
    let allocation = GlobalAlloc(GMEM_MOVEABLE, buffer.len() * size_of::<u16>());
    if allocation.is_null() {
        return Err(io::Error::last_os_error());
    }
    let memory = GlobalLock(allocation) as *mut u16;
    if memory.is_null() {
        GlobalFree(allocation);
        return Err(io::Error::last_os_error());
    }
    copy_nonoverlapping(buffer.as_ptr(), memory, buffer.len());
    GlobalUnlock(allocation);

    let mut opened = false;
    for _ in 0..5 {
        if OpenClipboard(owner) != 0 {
            opened = true;
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    if !opened {
        GlobalFree(allocation);
        return Err(io::Error::last_os_error());
    }
    let emptied = EmptyClipboard() != 0;
    let copied = emptied && !SetClipboardData(CF_UNICODETEXT, allocation).is_null();
    CloseClipboard();
    if copied {
        Ok(())
    } else {
        GlobalFree(allocation);
        Err(io::Error::last_os_error())
    }
}

fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

unsafe fn set_status(status: HWND, message: &str) {
    let message = wide(message);
    SetWindowTextW(status, message.as_ptr());
}

unsafe fn show_error(window: HWND, error: &io::Error) {
    let message = wide(&error.to_string());
    let title = wide("Iris Tiny");
    MessageBoxW(
        window,
        message.as_ptr(),
        title.as_ptr(),
        MB_OK | MB_ICONERROR,
    );
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}
