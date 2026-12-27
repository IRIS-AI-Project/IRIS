//! Native Edit and UI Automation capture/replace from desktop text_editor/selection.rs.
//! Tiny keeps the original window active, so it needs no Tauri focus watcher.
const CHANGED: &str = "Выделение изменилось. Скопируйте результат вручную.";
#[derive(Default)]
struct Selection {
    text: String,
    replaceable: bool,
    snapshot: Option<Snapshot>,
}
pub struct Source {
    pub text: String,
    pub clipboard: bool,
    target: Option<Target>,
    snapshot: Option<Snapshot>,
}
impl Source {
    pub fn capture(raw: windows_sys::Win32::Foundation::HWND) -> Result<Self, String> {
        let window = HWND(raw);
        if window.0.is_null() || unsafe { GetForegroundWindow() } != window {
            return Err(CHANGED.into());
        }
        let (s, target) = capture_focus(window)
            .and_then(capture)
            .ok_or("Выделите текст в доступном поле или выберите «Из буфера».")?;
        Ok(Self {
            text: s.text,
            clipboard: false,
            target: target.filter(|_| s.replaceable),
            snapshot: s.snapshot,
        })
    }
    pub fn clipboard() -> Result<Self, String> {
        Ok(Self {
            text: clipboard_text().ok_or("В буфере нет подходящего текста.")?,
            clipboard: true,
            target: None,
            snapshot: None,
        })
    }
    pub(crate) fn fragment(text: String, clipboard: bool) -> Self {
        // A partial document range can never authorize a whole-field edit.
        Self {
            text,
            clipboard,
            target: None,
            snapshot: None,
        }
    }
    pub fn can_revalidate(&self) -> bool {
        self.snapshot.is_some()
    }
    /// Re-read the original selection before sending it. Clipboard and manually
    /// supplied fragments have no selection to validate and always return false.
    /// UI Automation may block, so call this away from the UI thread.
    pub fn still_current(&self) -> bool {
        let Some(snapshot) = &self.snapshot else {
            return false;
        };
        let Ok(current) = Self::capture(snapshot.focus().window as _) else {
            return false;
        };
        current.text == self.text && current.snapshot.as_ref() == Some(snapshot)
    }
    pub fn replaceable(&self) -> bool {
        self.target.is_some()
    }
    pub fn replace(&self, result: &str) -> Result<(), String> {
        let target = self.target.as_ref().ok_or(CHANGED)?;
        replace(target, result, || unsafe {
            GetForegroundWindow() == handle(target.focus.window)
        })
    }
}
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
};
use windows::Win32::{
    Foundation::{HGLOBAL, HWND, LPARAM, RPC_E_CHANGED_MODE, WPARAM},
    System::{
        Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
        DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard},
        Memory::{GlobalLock, GlobalSize, GlobalUnlock},
        Ole::{
            CF_UNICODETEXT, SafeArrayDestroy, SafeArrayGetElement, SafeArrayGetLBound,
            SafeArrayGetUBound,
        },
    },
    UI::{
        Accessibility::{
            CUIAutomation8, IUIAutomation2, IUIAutomationElement, IUIAutomationTextPattern,
            IUIAutomationValuePattern, TextPatternRangeEndpoint_End,
            TextPatternRangeEndpoint_Start, UIA_TextEditPatternId, UIA_TextPattern2Id,
            UIA_TextPatternId, UIA_ValuePatternId,
        },
        Controls::{EM_GETLIMITTEXT, EM_GETPASSWORDCHAR, EM_GETSEL, EM_REPLACESEL},
        Input::KeyboardAndMouse::IsWindowEnabled,
        WindowsAndMessaging::*,
    },
};

const MAX_SELECTED: usize = 12000;
const MAX_FIELD: usize = 1_000_000;
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Focus {
    window: usize,
    field: usize,
    thread: u32,
    process: u32,
    window_process: u32,
}

#[derive(PartialEq, Eq)]
enum Snapshot {
    Native {
        focus: Focus,
        range: Range<usize>,
        field_hash: u64,
    },
    Automation {
        focus: Focus,
        identity: AutomationIdentity,
    },
}
impl Snapshot {
    fn focus(&self) -> Focus {
        match self {
            Self::Native { focus, .. } | Self::Automation { focus, .. } => *focus,
        }
    }
}
#[derive(PartialEq, Eq)]
struct AutomationIdentity {
    provider_id: Vec<i32>,
    enclosing_id: Vec<i32>,
    prefix_len: usize,
    prefix_hash: u64,
}

pub struct Target {
    focus: Focus,
    range: Range<usize>,
    original: Vec<u16>,
    field_hash: u64,
    automation: Option<AutomationTarget>,
}

struct AutomationTarget {
    runtime_id: Vec<i32>,
    full: String,
    prefix: String,
    suffix: String,
}

struct Apartment(bool);
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            if self.0 {
                CoUninitialize();
            }
        }
    }
}

fn automation() -> Option<(Apartment, IUIAutomation2)> {
    unsafe {
        let initialized = CoInitializeEx(None, COINIT_MULTITHREADED);
        if initialized.is_err() && initialized != RPC_E_CHANGED_MODE {
            return None;
        }
        let apartment = Apartment(initialized.is_ok());
        let automation: IUIAutomation2 =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
        automation.SetConnectionTimeout(350).ok()?;
        automation.SetTransactionTimeout(350).ok()?;
        Some((apartment, automation))
    }
}

fn runtime_id(element: &IUIAutomationElement) -> Option<Vec<i32>> {
    unsafe {
        let array = element.GetRuntimeId().ok()?;
        let read = || {
            let first = SafeArrayGetLBound(array, 1).ok()?;
            let last = SafeArrayGetUBound(array, 1).ok()?;
            if last < first || last - first > 64 {
                return None;
            }
            (first..=last)
                .map(|index| {
                    let mut value = 0i32;
                    SafeArrayGetElement(array, &index, (&mut value as *mut i32).cast()).ok()?;
                    Some(value)
                })
                .collect()
        };
        let result = read();
        let _ = SafeArrayDestroy(array);
        result
    }
}

fn find_element<T>(
    automation: &IUIAutomation2,
    focus: Focus,
    mut accept: impl FnMut(&IUIAutomationElement) -> Option<T>,
) -> Option<T> {
    unsafe {
        // A collapsed range on a leaf can coexist with a selection on its document.
        let walker = automation.RawViewWalker().ok()?;
        let mut checked_field = false;
        // A virtual focus and the HWND can expose different providers.
        // Never try the second route after a failed password or identity check.
        for by_handle in [false, true] {
            let mut element = if by_handle {
                if focus.field == 0 || checked_field {
                    break;
                }
                automation.ElementFromHandle(handle(focus.field)).ok()?
            } else {
                let Ok(element) = automation.GetFocusedElement() else {
                    continue;
                };
                if focus.field == 0 && !element.CurrentHasKeyboardFocus().ok()?.as_bool() {
                    return None;
                }
                element
            };
            let mut result = None;
            let mut verified = false;
            for _ in 0..20 {
                let pid = element.CurrentProcessId().ok()? as u32;
                if (pid != focus.process && pid != focus.window_process)
                    || element.CurrentIsPassword().ok()?.as_bool()
                    || !same_field(focus)
                {
                    return None;
                }
                let native = element.CurrentNativeWindowHandle().ok()?;
                if !native.0.is_null() {
                    if GetAncestor(native, GA_ROOT) != handle(focus.window) {
                        return None;
                    }
                    verified = true;
                    checked_field |= native == handle(focus.field);
                }
                if result.is_none() {
                    result = accept(&element);
                }
                if result.is_some() && verified {
                    return result;
                }
                if native == handle(focus.window) {
                    break;
                }
                let Ok(parent) = walker.GetParentElement(&element) else {
                    break;
                };
                element = parent;
            }
        }
        None
    }
}

fn handle(raw: usize) -> HWND {
    HWND(raw as *mut _)
}

fn gui_info(thread: u32) -> Option<GUITHREADINFO> {
    let mut gui = GUITHREADINFO {
        cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetGUIThreadInfo(thread, &mut gui).ok()? };
    Some(gui)
}

fn external_focus(window: HWND) -> Option<Focus> {
    let mut window_process = 0;
    let window_thread = unsafe { GetWindowThreadProcessId(window, Some(&mut window_process)) };
    if window_thread == 0 || window_process == std::process::id() {
        return None;
    }
    let field = gui_info(window_thread)?.hwndFocus;
    if field.0.is_null() || unsafe { GetAncestor(field, GA_ROOT) } != window {
        return None;
    }
    // WebView2/Electron/Qt can put the focused native field on a different
    // thread or in a renderer process. Verify that field's own identity.
    let mut process = 0;
    let thread = unsafe { GetWindowThreadProcessId(field, Some(&mut process)) };
    if thread == 0 || process == std::process::id() {
        return None;
    }
    Some(Focus {
        window: window.0 as usize,
        field: field.0 as usize,
        thread,
        process,
        window_process,
    })
}

fn capture_focus(window: HWND) -> Option<Focus> {
    let mut process = 0;
    let thread = unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    if thread == 0 || process == std::process::id() {
        return None;
    }
    // Some hosts briefly have no focused child while exposing their editor.
    // Retry only that case, and stop immediately if the foreground changes.
    for delay in [0, 20, 55, 100] {
        if delay != 0 {
            std::thread::sleep(std::time::Duration::from_millis(delay));
        }
        if unsafe { GetForegroundWindow() } != window {
            return None;
        }
        if let Some(focus) = external_focus(window) {
            return Some(focus);
        }
    }
    // Some applications expose only a virtual UIA focus. Require the active
    // window, keyboard focus and a matching native ancestor, and never write.
    let gui = gui_info(thread)?;
    (gui.hwndActive == window && gui.hwndFocus.0.is_null()).then_some(Focus {
        window: window.0 as usize,
        field: 0,
        thread,
        process,
        window_process: process,
    })
}

fn same_field(focus: Focus) -> bool {
    let field = handle(focus.field);
    let window = handle(focus.window);
    let mut process = 0;
    let mut window_process = 0;
    let window_thread = unsafe { GetWindowThreadProcessId(window, Some(&mut window_process)) };
    if focus.field == 0 {
        return window_thread == focus.thread
            && window_process == focus.window_process
            && unsafe { GetForegroundWindow() == window && !IsIconic(window).as_bool() }
            && gui_info(window_thread)
                .is_some_and(|gui| gui.hwndActive == window && gui.hwndFocus.0.is_null());
    }
    let thread = unsafe { GetWindowThreadProcessId(field, Some(&mut process)) };
    if window_process != focus.window_process
        || thread != focus.thread
        || process != focus.process
        || unsafe { GetAncestor(field, GA_ROOT) } != window
        || unsafe { IsIconic(window).as_bool() }
    {
        return false;
    }
    gui_info(thread)
        .is_some_and(|gui| gui.hwndFocus == field && (unsafe { GetForegroundWindow() }) == window)
}

fn send(field: HWND, msg: u32, w: usize, l: isize) -> Option<usize> {
    let mut result = 0;
    let sent = unsafe {
        SendMessageTimeoutW(
            field,
            msg,
            WPARAM(w),
            LPARAM(l),
            SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
            160,
            Some(&mut result),
        )
    };
    (sent.0 != 0).then_some(result)
}

fn edit_kind(field: HWND) -> Option<bool> {
    let mut class = [0u16; 256];
    let length = unsafe { GetClassNameW(field, &mut class) };
    let class = String::from_utf16_lossy(&class[..length as usize]).to_ascii_lowercase();
    let name = class
        .strip_prefix("windowsforms10.")
        .unwrap_or(&class)
        .split('.')
        .next()?;
    match name {
        "edit" => Some(false),
        "richedit20w" | "richedit50w" | "richedit60w" | "richeditd2dpt" => Some(true),
        _ => None,
    }
}

fn is_edit(field: HWND) -> bool {
    edit_kind(field).is_some()
}

fn edit_units(text: &str, rich: bool) -> Vec<u16> {
    // EM_GETSEL counts a paragraph break as one UTF-16 unit in RichEdit.
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', if rich { "\r" } else { "\r\n" })
        .encode_utf16()
        .collect()
}

fn password_state_is_safe(style: i32, password_char: Option<usize>) -> bool {
    style & ES_PASSWORD == 0 && password_char == Some(0)
}
fn safe_edit_style(field: HWND) -> Option<i32> {
    if !is_edit(field) {
        return None;
    }
    let style = unsafe { GetWindowLongW(field, GWL_STYLE) };
    // Fail closed if the password state cannot be read. In particular, UIA
    // must never be used to bypass a protected native Edit control.
    let password_char = if style & ES_PASSWORD == 0 {
        send(field, EM_GETPASSWORDCHAR, 0, 0)
    } else {
        None
    };
    if !password_state_is_safe(style, password_char) {
        return None;
    }
    Some(style)
}
fn edit_style(field: HWND) -> Option<i32> {
    let style = safe_edit_style(field)?;
    unsafe { IsWindowUnicode(field).as_bool() }.then_some(style)
}

fn native_range(field: HWND) -> Option<Range<usize>> {
    let mut start = 0u32;
    let mut end = 0u32;
    send(
        field,
        EM_GETSEL,
        (&mut start as *mut u32) as usize,
        (&mut end as *mut u32) as isize,
    )?;
    Some(start as usize..end as usize)
}
fn range(field: HWND) -> Option<Range<usize>> {
    let selection = native_range(field)?;
    (!selection.is_empty() && selection.len() <= MAX_SELECTED).then_some(selection)
}

fn value(field: HWND) -> Option<Vec<u16>> {
    let length = send(field, WM_GETTEXTLENGTH, 0, 0)?;
    if length > MAX_FIELD {
        return None;
    }
    let mut value = vec![0u16; length + 2];
    let read = send(field, WM_GETTEXT, value.len(), value.as_mut_ptr() as isize)?;
    if read != length {
        return None;
    }
    value.truncate(read);
    if edit_kind(field)? {
        return Some(edit_units(&String::from_utf16(&value).ok()?, true));
    }
    Some(value)
}

fn fingerprint(text: &[u16]) -> u64 {
    let mut hash = DefaultHasher::new();
    text.hash(&mut hash);
    hash.finish()
}

fn capture(focus: Focus) -> Option<(Selection, Option<Target>)> {
    if !same_field(focus) {
        return None;
    }
    let field = handle(focus.field);
    let mut native_allows_replace = focus.field != 0;
    if focus.field != 0 && is_edit(field) {
        let style = safe_edit_style(field)?;
        native_allows_replace =
            style & ES_READONLY == 0 && unsafe { IsWindowEnabled(field).as_bool() };
        // A collapsed or oversized selection is definitive. Do not look for
        // an unrelated selection in an ancestor's accessibility tree.
        if let Some(selected) = native_range(field) {
            if selected.is_empty() || selected.len() > MAX_SELECTED {
                return None;
            }
            if unsafe { IsWindowUnicode(field).as_bool() }
                && let Some(full) = value(field)
            {
                if !same_field(focus) {
                    return None;
                }
                if let Some(current) = native_range(field) {
                    if current != selected {
                        return None;
                    }
                    if let Some(original) = full.get(selected.clone())
                        && let Ok(text) = String::from_utf16(original)
                    {
                        if text.trim().is_empty() {
                            return None;
                        }
                        let field_hash = fingerprint(&full);
                        let replaceable =
                            style & ES_READONLY == 0 && unsafe { IsWindowEnabled(field).as_bool() };
                        let snapshot = Some(Snapshot::Native {
                            focus,
                            range: selected.clone(),
                            field_hash,
                        });
                        let target = replaceable.then(|| Target {
                            focus,
                            range: selected,
                            original: original.to_vec(),
                            field_hash,
                            automation: None,
                        });
                        return Some((
                            Selection {
                                text,
                                replaceable,
                                snapshot,
                            },
                            target,
                        ));
                    }
                }
            }
        }
        // The native read failed for a non-password control. Try UIA, which
        // can expose a selection even when the native Edit API is incomplete.
    }

    let (_apartment, client) = automation()?;
    let mut found = automation_selection(focus, &client);
    // Chromium can expose only the host until accessibility starts up.
    // Keep a single client alive while cold providers build their tree.
    // The menu can already display its default actions during the last retry.
    let started = std::time::Instant::now();
    for delay in [35, 85, 140, 220, 350] {
        if found.is_some() || !same_field(focus) {
            break;
        }
        if started.elapsed() >= std::time::Duration::from_millis(1200) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(delay));
        found = automation_selection(focus, &client);
    }
    let found = found?;
    let snapshot = found
        .identity
        .map(|identity| Snapshot::Automation { focus, identity });
    let automation = found
        .target
        .filter(|_| native_allows_replace)
        .map(|(saved, _)| saved);
    let replaceable = automation.is_some();
    let target = automation.map(|automation| Target {
        focus,
        range: 0..0,
        original: found.text.encode_utf16().collect(),
        field_hash: 0,
        automation: Some(automation),
    });
    same_field(focus).then_some((
        Selection {
            text: found.text,
            replaceable,
            snapshot,
        },
        target,
    ))
}

pub fn clipboard_text() -> Option<String> {
    struct Clipboard;
    impl Drop for Clipboard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseClipboard();
            }
        }
    }

    for _ in 0..2 {
        if unsafe { OpenClipboard(None) }.is_ok() {
            let _clipboard = Clipboard;
            let memory = HGLOBAL(unsafe { GetClipboardData(u32::from(CF_UNICODETEXT.0)).ok()? }.0);
            let len =
                (unsafe { GlobalSize(memory) } / std::mem::size_of::<u16>()).min(MAX_SELECTED + 1);
            let ptr = unsafe { GlobalLock(memory) }.cast::<u16>();
            if ptr.is_null() {
                return None;
            }
            // The clipboard stays open and the handle stays locked while reading.
            let units = unsafe { std::slice::from_raw_parts(ptr, len) };
            let text = units
                .iter()
                .position(|&unit| unit == 0)
                .and_then(|end| String::from_utf16(&units[..end]).ok())
                .filter(|text| !text.trim().is_empty());
            unsafe {
                let _ = GlobalUnlock(memory);
            }
            return text;
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    None
}

struct AccessibleSelection {
    text: String,
    identity: Option<AutomationIdentity>,
    target: Option<(AutomationTarget, IUIAutomationElement)>,
}
fn multiple_ranges(
    count: i32,
    mut read: impl FnMut(i32) -> Option<String>,
) -> Option<AccessibleSelection> {
    if !(2..=32).contains(&count) {
        return None;
    }
    let mut text = String::new();
    let mut units = 0;
    for i in 0..count {
        let part = read(i)?;
        units += part.encode_utf16().count() + usize::from(i != 0);
        if units > MAX_SELECTED {
            return None;
        }
        // Quick shows a preview for fragmented selections. Never allow
        // replacing the field with the concatenation of disjoint ranges.
        if i != 0 {
            text.push('\u{fffc}');
        }
        text.push_str(&part);
    }
    text.chars()
        .any(|c| !c.is_whitespace() && c != '\u{fffc}')
        .then_some(AccessibleSelection {
            text,
            identity: None,
            target: None,
        })
}

fn automation_selection(focus: Focus, automation: &IUIAutomation2) -> Option<AccessibleSelection> {
    find_element(automation, focus, |element| unsafe {
        let pattern: IUIAutomationTextPattern = element
            .GetCurrentPatternAs(UIA_TextPatternId)
            .or_else(|_| element.GetCurrentPatternAs(UIA_TextPattern2Id))
            .or_else(|_| element.GetCurrentPatternAs(UIA_TextEditPatternId))
            .ok()?;
        let selected = pattern.GetSelection().ok()?;
        let count = selected.Length().ok()?;
        if count != 1 {
            return multiple_ranges(count, |i| {
                let range = selected.GetElement(i).ok()?;
                let enclosing = range.GetEnclosingElement().ok()?;
                if enclosing.CurrentIsPassword().ok()?.as_bool() {
                    return None;
                }
                String::from_utf16(&range.GetText(MAX_SELECTED as i32 + 1).ok()?).ok()
            });
        }
        let range = selected.GetElement(0).ok()?;
        let enclosing = range.GetEnclosingElement().ok()?;
        if enclosing.CurrentIsPassword().ok()?.as_bool() {
            return None;
        }
        let text = String::from_utf16(&range.GetText(MAX_SELECTED as i32 + 1).ok()?).ok()?;
        if text.trim().is_empty() || text.encode_utf16().count() > MAX_SELECTED {
            return None;
        }
        // Even read-only selections need an identity. The prefix distinguishes
        // identical text selected at different positions in the same provider.
        let identity = (|| {
            let provider_id = runtime_id(element)?;
            let enclosing_id = runtime_id(&enclosing)?;
            let prefix = pattern.DocumentRange().ok()?;
            prefix
                .MoveEndpointByRange(
                    TextPatternRangeEndpoint_End,
                    &range,
                    TextPatternRangeEndpoint_Start,
                )
                .ok()?;
            let prefix = prefix.GetText(MAX_FIELD as i32 + 1).ok()?;
            if prefix.len() > MAX_FIELD {
                return None;
            }
            Some(AutomationIdentity {
                provider_id,
                enclosing_id,
                prefix_len: prefix.len(),
                prefix_hash: fingerprint(&prefix),
            })
        })();
        let target = (|| {
            // Browser selection often belongs to the document's TextPattern,
            // while ValuePattern belongs to the enclosing input or textarea.
            let walker = automation.RawViewWalker().ok()?;
            let provider_id = runtime_id(element)?;
            let mut field = enclosing.clone();
            let mut value = None;
            for _ in 0..16 {
                if field.CurrentIsPassword().ok()?.as_bool() {
                    return None;
                }
                if let Ok(pattern) =
                    field.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                {
                    value = Some(pattern);
                    break;
                }
                if runtime_id(&field)? == provider_id {
                    break;
                }
                field = walker.GetParentElement(&field).ok()?;
            }
            let value = value?;
            if value.CurrentIsReadOnly().ok()?.as_bool()
                || !field.CurrentIsEnabled().ok()?.as_bool()
            {
                return None;
            }
            let full = String::from_utf16(&value.CurrentValue().ok()?).ok()?;
            if full.encode_utf16().count() > MAX_FIELD {
                return None;
            }
            let scope = if runtime_id(&field)? == provider_id {
                pattern.DocumentRange().ok()?
            } else {
                pattern.RangeFromChild(&field).ok()?
            };
            let prefix = scope.Clone().ok()?;
            prefix
                .MoveEndpointByRange(
                    TextPatternRangeEndpoint_End,
                    &range,
                    TextPatternRangeEndpoint_Start,
                )
                .ok()?;
            let prefix = String::from_utf16(&prefix.GetText(MAX_FIELD as i32 + 1).ok()?).ok()?;
            let suffix = scope.Clone().ok()?;
            suffix
                .MoveEndpointByRange(
                    TextPatternRangeEndpoint_Start,
                    &range,
                    TextPatternRangeEndpoint_End,
                )
                .ok()?;
            let suffix = String::from_utf16(&suffix.GetText(MAX_FIELD as i32 + 1).ok()?).ok()?;
            if full != format!("{prefix}{text}{suffix}") {
                return None;
            }
            Some((
                AutomationTarget {
                    runtime_id: runtime_id(&field)?,
                    full,
                    prefix,
                    suffix,
                },
                field,
            ))
        })();
        Some(AccessibleSelection {
            text,
            identity,
            target,
        })
    })
}

fn replace_automation(
    target: &Target,
    saved: &AutomationTarget,
    text: &str,
    still_authorized: impl Fn() -> bool,
) -> Result<(), String> {
    if text.contains('\0') || text.encode_utf16().count() > MAX_SELECTED {
        return Err(CHANGED.into());
    }
    let (_apartment, automation) = automation().ok_or(CHANGED)?;
    let selected = automation_selection(target.focus, &automation).ok_or(CHANGED)?;
    let (now, element) = selected.target.ok_or(CHANGED)?;
    unsafe {
        let value: IUIAutomationValuePattern = element
            .GetCurrentPatternAs(UIA_ValuePatternId)
            .map_err(|_| CHANGED)?;
        if selected
            .text
            .encode_utf16()
            .ne(target.original.iter().copied())
            || now.runtime_id != saved.runtime_id
            || now.full != saved.full
            || now.prefix != saved.prefix
            || now.suffix != saved.suffix
            || value.CurrentIsReadOnly().map_err(|_| CHANGED)?.as_bool()
            || !element.CurrentIsEnabled().map_err(|_| CHANGED)?.as_bool()
            || !same_field(target.focus)
            || !still_authorized()
        {
            return Err(CHANGED.into());
        }
        let replacement = format!("{}{text}{}", saved.prefix, saved.suffix);
        if replacement.encode_utf16().count() > MAX_FIELD {
            return Err(CHANGED.into());
        }
        value
            .SetValue(&windows::core::BSTR::from(replacement.as_str()))
            .map_err(|_| CHANGED)?;
        // WebView providers may acknowledge SetValue before their renderer
        // publishes the new accessible value. Observe completion without retrying
        // the write, so a delayed response cannot apply the edit twice.
        let started = std::time::Instant::now();
        loop {
            if value
                .CurrentValue()
                .ok()
                .and_then(|text| String::from_utf16(&text).ok())
                .as_ref()
                == Some(&replacement)
            {
                break;
            }
            if started.elapsed() >= std::time::Duration::from_millis(600) {
                return Err(
                    "Поле не подтвердило результат замены. Проверьте его содержимое.".into(),
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    Ok(())
}

fn replace(target: &Target, text: &str, still_authorized: impl Fn() -> bool) -> Result<(), String> {
    if let Some(saved) = &target.automation {
        return replace_automation(target, saved, text, still_authorized);
    }
    let field = handle(target.focus.field);
    let style = edit_style(field)
        .filter(|style| style & ES_READONLY == 0)
        .ok_or(CHANGED)?;
    if !still_authorized()
        || !same_field(target.focus)
        || !unsafe { IsWindowEnabled(field).as_bool() }
    {
        return Err(CHANGED.into());
    }
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    if normalized.contains('\0') || (style & ES_MULTILINE == 0 && normalized.contains('\n')) {
        return Err("Поле не поддерживает такой текст. Скопируйте черновик вручную.".into());
    }
    let replacement = edit_units(&normalized, edit_kind(field).ok_or(CHANGED)?);
    let full = value(field).ok_or(CHANGED)?;
    let limit = send(field, EM_GETLIMITTEXT, 0, 0).ok_or(CHANGED)?;
    if fingerprint(&full) != target.field_hash
        || full.get(target.range.clone()) != Some(&target.original)
        || replacement.len() > MAX_SELECTED
        || full.len() - target.range.len() + replacement.len() > limit.min(MAX_FIELD)
    {
        return Err(CHANGED.into());
    }
    let mut expected = full;
    expected.splice(target.range.clone(), replacement.iter().copied());
    let terminated: Vec<u16> = replacement.into_iter().chain([0]).collect();
    if !same_field(target.focus)
        || range(field).as_ref() != Some(&target.range)
        || !still_authorized()
    {
        return Err(CHANGED.into());
    }
    if send(field, EM_REPLACESEL, 1, terminated.as_ptr() as isize).is_none()
        || value(field).as_ref() != Some(&expected)
    {
        return Err("Поле не подтвердило результат замены. Проверьте его содержимое.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        process::{Child, Command, Stdio},
        time::{Duration, Instant},
    };
    use windows::{
        Win32::UI::{Controls::EM_SETSEL, Input::KeyboardAndMouse::SetFocus},
        core::w,
    };
    #[test]
    fn disjoint_ranges_are_bounded_and_preview_only() {
        let ranges = multiple_ranges(2, |i| Some(["первая", "вторая"][i as usize].into())).unwrap();
        assert_eq!(ranges.text, "первая\u{fffc}вторая");
        assert!(ranges.identity.is_none() && ranges.target.is_none());
        assert!(multiple_ranges(2, |i| (i == 0).then(|| "public".into())).is_none());
        assert!(multiple_ranges(2, |_| Some(" ".into())).is_none());
        assert!(multiple_ranges(2, |_| Some("😀".repeat(MAX_SELECTED / 4))).is_none());
        assert!(multiple_ranges(33, |_| panic!()).is_none());
    }

    #[test]
    fn native_offsets_count_paragraphs_and_surrogates() {
        let text = "a\r\n😀b";
        let rich = edit_units(text, true);
        let plain = edit_units(text, false);
        assert_eq!(String::from_utf16(&rich[2..4]).unwrap(), "😀");
        assert_eq!(String::from_utf16(&plain[3..5]).unwrap(), "😀");
        assert_eq!(
            edit_units("a\rb\nc", false),
            edit_units("a\r\nb\r\nc", false)
        );
    }
    #[test]
    fn read_only_selection_cannot_be_replaced() {
        let source = Source {
            text: "hello".into(),
            clipboard: false,
            target: None,
            snapshot: None,
        };
        assert!(!source.replaceable());
        assert!(source.replace("world").is_err());
        assert!(!source.still_current());
        assert!(!Source::fragment("hello".into(), false).still_current());
    }
    #[test]
    fn password_checks_fail_closed() {
        assert!(password_state_is_safe(0, Some(0)));
        assert!(!password_state_is_safe(ES_PASSWORD, Some(0)));
        assert!(!password_state_is_safe(0, Some('*' as usize)));
        assert!(!password_state_is_safe(0, None));
    }
    #[test]
    fn snapshots_distinguish_fields_ranges_and_providers() {
        let focus = Focus {
            window: 1,
            field: 2,
            thread: 3,
            process: 4,
            window_process: 4,
        };
        let native = |focus, range, field_hash| Snapshot::Native {
            focus,
            range,
            field_hash,
        };
        assert!(native(focus, 1..3, 5) == native(focus, 1..3, 5));
        assert!(native(focus, 1..3, 5) != native(focus, 4..6, 5));
        assert!(native(focus, 1..3, 5) != native(Focus { field: 9, ..focus }, 1..3, 5));
        assert!(native(focus, 1..3, 5) != native(focus, 1..3, 6));
        let automation = |prefix_hash| Snapshot::Automation {
            focus,
            identity: AutomationIdentity {
                provider_id: vec![1],
                enclosing_id: vec![2],
                prefix_len: 4,
                prefix_hash,
            },
        };
        assert!(automation(1) == automation(1));
        assert!(automation(1) != automation(2));
        assert!(automation(1) != native(focus, 1..3, 5));
    }

    // Interactive only. The child owns the windows so that capture exercises
    // the same cross-process focus checks as a real application.
    #[test]
    #[ignore = "Window fixture for selection validation"]
    fn interactive_selection_fixture() {
        unsafe {
            let root = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("Iris Tiny selection test"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                360,
                180,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let field = |style| {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("Edit"),
                    w!("До Срок 18 мая После"),
                    WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style as u32),
                    0,
                    0,
                    300,
                    30,
                    Some(root),
                    None,
                    None,
                    None,
                )
                .unwrap()
            };
            let writable = field(0);
            let readonly = field(ES_READONLY);
            let password = field(ES_PASSWORD);
            if std::env::var_os("IRIS_TINY_HIDDEN_SELECTION_FIXTURE").is_none() {
                let _ = ShowWindow(root, SW_SHOW);
                let _ = SetForegroundWindow(root);
                let _ = SetFocus(Some(writable));
            }
            send(handle(writable.0 as usize), EM_SETSEL, 3, 14).unwrap();
            send(handle(readonly.0 as usize), EM_SETSEL, 3, 14).unwrap();
            send(handle(password.0 as usize), EM_SETSEL, 3, 14).unwrap();
            println!(
                "fixture:{}:{}:{}:{}",
                root.0 as usize, writable.0 as usize, readonly.0 as usize, password.0 as usize
            );
            std::io::stdout().flush().unwrap();
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                match message.message {
                    m if m == WM_APP + 1 => {
                        let _ = SetFocus(Some(readonly));
                    }
                    m if m == WM_APP + 2 => {
                        let _ = SetFocus(Some(password));
                    }
                    _ => {
                        let _ = TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
            }
        }
    }
    struct Fixture(Child);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    #[test]
    #[ignore = "Creates hidden cross-process Windows controls"]
    fn selection_is_current_only_for_the_original_field_and_range() {
        // The fixture stays hidden. Production foreground and focus checks
        // remain active and must reject it; no user window is activated.
        let mut fixture = Fixture(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--ignored",
                    "--exact",
                    "selection::tests::interactive_selection_fixture",
                    "--nocapture",
                ])
                .env("IRIS_TINY_HIDDEN_SELECTION_FIXTURE", "1")
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let handles: Vec<usize> = BufReader::new(fixture.0.stdout.take().unwrap())
            .lines()
            .find_map(|line| {
                let line = line.ok()?;
                let (_, values) = line.split_once("fixture:")?;
                values.split(':').map(|value| value.parse().ok()).collect()
            })
            .expect("Fixture did not expose its windows");
        let root = handle(handles[0]);
        let field = handle(handles[1]);
        let mut process = 0;
        let thread = unsafe { GetWindowThreadProcessId(field, Some(&mut process)) };
        assert_ne!(thread, 0);
        let focus = Focus {
            window: handles[0],
            field: handles[1],
            thread,
            process,
            window_process: process,
        };
        assert!(safe_edit_style(field).is_some());
        assert!(safe_edit_style(handle(handles[2])).is_some_and(|s| s & ES_READONLY != 0));
        assert!(safe_edit_style(handle(handles[3])).is_none());
        let selected = range(field).unwrap();
        let full = value(field).unwrap();
        let original = full.get(selected.clone()).unwrap().to_vec();
        assert_eq!(String::from_utf16(&original).unwrap(), "Срок 18 мая");
        let target = Target {
            focus,
            range: selected.clone(),
            original,
            field_hash: fingerprint(&full),
            automation: None,
        };
        // An inactive field can be read by the fixture, but cannot authorize
        // production capture or replacement.
        assert!(!same_field(focus));
        assert!(Source::capture(root.0 as _).is_err());
        assert!(replace(&target, "Другое", || true).is_err());
        send(field, EM_SETSEL, 3, 6).unwrap();
        assert_ne!(range(field).as_ref(), Some(&selected));
        assert!(replace(&target, "Другое", || true).is_err());
        assert_eq!(value(field).as_ref(), Some(&full));
    }

    #[test]
    #[ignore = "Requires an interactive Windows desktop and foreground access"]
    fn manual_foreground_capture_and_replacement() {
        let mut fixture = Fixture(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--ignored",
                    "--exact",
                    "selection::tests::interactive_selection_fixture",
                    "--nocapture",
                ])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let handles: Vec<usize> = BufReader::new(fixture.0.stdout.take().unwrap())
            .lines()
            .find_map(|line| {
                let line = line.ok()?;
                let (_, values) = line.split_once("fixture:")?;
                values.split(':').map(|value| value.parse().ok()).collect()
            })
            .expect("Fixture did not expose its windows");
        let root = handle(handles[0]);
        let wait_for = |condition: &mut dyn FnMut() -> bool| {
            let started = Instant::now();
            while !condition() {
                assert!(
                    started.elapsed() < Duration::from_secs(5),
                    "Fixture did not gain focus"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        wait_for(&mut || unsafe { GetForegroundWindow() == root });
        // Pick a local action immediately, before the ring has polled its
        // first probe. This must use the original selection on the first try.
        let mut quick = crate::quick::Quick::default();
        quick.prime(root.0 as _);
        quick.run(crate::quick::UPPER, root.0 as _, std::ptr::null_mut(), None);
        let mut result = None;
        wait_for(&mut || {
            result = quick.poll(None);
            result.is_some()
        });
        assert_eq!(result.unwrap().text, "СРОК 18 МАЯ");
        let source = Source::capture(root.0 as _).unwrap();
        assert_eq!(source.text, "Срок 18 мая");
        assert!(source.replaceable() && source.still_current());
        {
            let focus = external_focus(root).unwrap();
            let (_apartment, client) = automation().unwrap();
            let accessible = automation_selection(focus, &client).unwrap();
            assert_eq!(accessible.text, source.text);
            assert!(accessible.identity.is_some());
        }
        send(handle(handles[1]), EM_SETSEL, 3, 6).unwrap();
        assert!(!source.still_current());
        assert!(source.replace("Замена").is_err());
        send(handle(handles[1]), EM_SETSEL, 3, 14).unwrap();
        source.replace("Новый срок").unwrap();
        assert_eq!(
            String::from_utf16(&value(handle(handles[1])).unwrap()).unwrap(),
            "До Новый срок После"
        );
        unsafe {
            PostMessageW(Some(root), WM_APP + 1, WPARAM(0), LPARAM(0)).unwrap();
        }
        wait_for(&mut || external_focus(root).is_some_and(|f| f.field == handles[2]));
        send(handle(handles[2]), EM_SETSEL, 3, 14).unwrap();
        let readonly = Source::capture(root.0 as _).unwrap();
        assert!(readonly.still_current());
        assert!(!readonly.replaceable() && readonly.replace("x").is_err());
        {
            let focus = external_focus(root).unwrap();
            let (_apartment, client) = automation().unwrap();
            let accessible = automation_selection(focus, &client).unwrap();
            assert!(accessible.identity.is_some() && accessible.target.is_none());
        }
        unsafe {
            PostMessageW(Some(root), WM_APP + 2, WPARAM(0), LPARAM(0)).unwrap();
        }
        wait_for(&mut || external_focus(root).is_some_and(|f| f.field == handles[3]));
        assert!(!readonly.still_current());
        assert!(Source::capture(root.0 as _).is_err());
        {
            let focus = external_focus(root).unwrap();
            let (_apartment, client) = automation().unwrap();
            assert!(automation_selection(focus, &client).is_none());
        }
    }
}
