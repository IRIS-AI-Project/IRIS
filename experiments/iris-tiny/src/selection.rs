//! Native Edit and UI Automation capture/replace from desktop text_editor/selection.rs.
//! Tiny keeps the original window active, so it needs no Tauri focus watcher.
const CHANGED: &str = "Выделение изменилось. Скопируйте результат вручную.";
#[derive(Default)]
struct Selection {
    text: String,
    replaceable: bool,
}
pub struct Source {
    pub text: String,
    pub clipboard: bool,
    target: Option<Target>,
}
impl Source {
    pub fn capture(raw: windows_sys::Win32::Foundation::HWND) -> Result<Self, String> {
        let window = HWND(raw);
        if window.0.is_null() || unsafe { GetForegroundWindow() } != window {
            return Err(CHANGED.into());
        }
        let (s, target) = external_focus(window)
            .and_then(capture)
            .ok_or("Выделите текст в доступном поле или выберите «Из буфера».")?;
        Ok(Self {
            text: s.text,
            clipboard: false,
            target: target.filter(|_| s.replaceable),
        })
    }
    pub fn clipboard() -> Result<Self, String> {
        Ok(Self {
            text: clipboard_text().ok_or("В буфере нет подходящего текста.")?,
            clipboard: true,
            target: None,
        })
    }
    pub(crate) fn fragment(text: String, clipboard: bool) -> Self {
        // A partial document range can never authorize a whole-field edit.
        Self {
            text,
            clipboard,
            target: None,
        }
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
            TextPatternRangeEndpoint_Start, UIA_TextPatternId, UIA_ValuePatternId,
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
        let mut element = automation
            .GetFocusedElement()
            .or_else(|_| automation.ElementFromHandle(handle(focus.field)))
            .ok()?;
        for _ in 0..20 {
            let pid = element.CurrentProcessId().ok()? as u32;
            if (pid != focus.process && pid != focus.window_process)
                || element.CurrentIsPassword().ok()?.as_bool()
                || !same_field(focus)
            {
                return None;
            }
            let native = element.CurrentNativeWindowHandle().ok()?;
            if !native.0.is_null() && GetAncestor(native, GA_ROOT) != handle(focus.window) {
                return None;
            }
            if let Some(result) = accept(&element) {
                return Some(result);
            }
            if native == handle(focus.window) {
                break;
            }
            element = walker.GetParentElement(&element).ok()?;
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

fn same_field(focus: Focus) -> bool {
    let field = handle(focus.field);
    let window = handle(focus.window);
    let mut process = 0;
    let mut window_process = 0;
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut window_process));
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

fn edit_style(field: HWND) -> Option<i32> {
    if !is_edit(field) || !unsafe { IsWindowUnicode(field).as_bool() } {
        return None;
    }
    let style = unsafe { GetWindowLongW(field, GWL_STYLE) };
    if style & ES_PASSWORD != 0 || send(field, EM_GETPASSWORDCHAR, 0, 0)? != 0 {
        return None;
    }
    Some(style)
}

fn range(field: HWND) -> Option<Range<usize>> {
    let mut start = 0u32;
    let mut end = 0u32;
    send(
        field,
        EM_GETSEL,
        (&mut start as *mut u32) as usize,
        (&mut end as *mut u32) as isize,
    )?;
    let selection = start as usize..end as usize;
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
    if is_edit(field) {
        let style = edit_style(field)?;
        let selected = range(field)?;
        let full = value(field)?;
        if !same_field(focus) || range(field)? != selected {
            return None;
        }
        let original = full.get(selected.clone())?.to_vec();
        let text = String::from_utf16(&original).ok()?;
        if text.trim().is_empty() {
            return None;
        }
        let replaceable = style & ES_READONLY == 0 && unsafe { IsWindowEnabled(field).as_bool() };
        let target = replaceable.then(|| Target {
            focus,
            range: selected,
            original,
            field_hash: fingerprint(&full),
            automation: None,
        });
        return Some((Selection { text, replaceable }, target));
    }

    let (_apartment, client) = automation()?;
    let mut found = automation_selection(focus, &client);
    // Chromium can expose only the host until accessibility starts up.
    for delay in [35, 85, 140] {
        if found.is_some() || !same_field(focus) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(delay));
        found = automation_selection(focus, &client);
    }
    let (text, automation) = found?;
    let automation = automation.map(|(saved, _)| saved);
    let replaceable = automation.is_some();
    let target = automation.map(|automation| Target {
        focus,
        range: 0..0,
        original: text.encode_utf16().collect(),
        field_hash: 0,
        automation: Some(automation),
    });
    same_field(focus).then_some((Selection { text, replaceable }, target))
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

type AccessibleSelection = (String, Option<(AutomationTarget, IUIAutomationElement)>);
fn automation_selection(focus: Focus, automation: &IUIAutomation2) -> Option<AccessibleSelection> {
    find_element(automation, focus, |element| unsafe {
        let pattern: IUIAutomationTextPattern =
            element.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
        let selected = pattern.GetSelection().ok()?;
        if selected.Length().ok()? != 1 {
            return None;
        }
        let range = selected.GetElement(0).ok()?;
        let text = String::from_utf16(&range.GetText(MAX_SELECTED as i32 + 1).ok()?).ok()?;
        if text.trim().is_empty() || text.encode_utf16().count() > MAX_SELECTED {
            return None;
        }
        if range
            .GetEnclosingElement()
            .ok()?
            .CurrentIsPassword()
            .ok()?
            .as_bool()
        {
            return None;
        }
        let target = (|| {
            // Browser selection often belongs to the document's TextPattern,
            // while ValuePattern belongs to the enclosing input or textarea.
            let walker = automation.RawViewWalker().ok()?;
            let provider_id = runtime_id(element)?;
            let mut field = range.GetEnclosingElement().ok()?;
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
        Some((text, target))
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
    let (selected, current) = automation_selection(target.focus, &automation).ok_or(CHANGED)?;
    let (now, element) = current.ok_or(CHANGED)?;
    unsafe {
        let value: IUIAutomationValuePattern = element
            .GetCurrentPatternAs(UIA_ValuePatternId)
            .map_err(|_| CHANGED)?;
        if selected.encode_utf16().ne(target.original.iter().copied())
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
        };
        assert!(!source.replaceable());
        assert!(source.replace("world").is_err());
    }
}
