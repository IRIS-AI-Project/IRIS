use crate::{
    glass,
    quick::{self, Feedback},
    win,
};
use std::{io, ptr::null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS: windows_sys::core::PCWSTR = windows_sys::w!("IrisTiny.Result");
pub const COMMAND: u32 = WM_APP + 3;
pub const EDITOR: u32 = 1;
pub const FILES: u32 = 2;
pub const OPEN_IRIS: u32 = 3;

pub struct Panel {
    pub anchor: Option<(POINT, u32)>,
    hwnd: HWND,
    feedback: Feedback,
    image: Option<Bitmap>,
    labels: Vec<u8>,
    highlights: Vec<u8>,
    dpi: u32,
    position: POINT,
    offset: i32,
    max_offset: i32,
    hot: Option<usize>,
    down: Option<usize>,
    visible: bool,
    contrast: bool,
}
impl Panel {
    pub fn new(avatar: HWND) -> io::Result<Self> {
        win::register(CLASS, Some(window_proc))?;
        let hwnd = win::popup(
            CLASS,
            "Iris result",
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
        )?;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, avatar as isize);
        }
        Ok(Self {
            anchor: None,
            hwnd,
            feedback: Feedback::default(),
            image: None,
            labels: Vec::new(),
            highlights: Vec::new(),
            dpi: 0,
            position: POINT::default(),
            offset: 0,
            max_offset: 0,
            hot: None,
            down: None,
            visible: false,
            contrast: win::high_contrast(),
        })
    }
    pub fn open(&self) -> bool {
        self.visible
    }
    pub fn refresh_material(&mut self) {
        self.contrast = win::high_contrast();
        if self.visible {
            self.draw();
        }
    }
    pub fn hide(&mut self) {
        self.visible = false;
        self.feedback = Feedback::default();
        self.offset = 0;
        self.max_offset = 0;
        self.hot = None;
        self.down = None;
        self.labels.clear();
        unsafe {
            ShowWindow(self.hwnd, SW_HIDE);
        }
    }
    pub fn contains_cursor(&self) -> bool {
        let p = win::cursor();
        let r = win::rect(self.hwnd);
        self.visible && (r.left..r.right).contains(&p.x) && (r.top..r.bottom).contains(&p.y)
    }
    pub fn update(&mut self, avatar: HWND, feedback: Feedback, _motion: bool) {
        if feedback.text.is_empty() {
            self.hide();
            return;
        }
        self.feedback = feedback;
        // Outside click and Escape dismiss the surface, even while busy.
        self.feedback.buttons[2] = "";
        self.offset = 0;
        self.hot = None;
        self.down = None;
        self.labels.clear();
        let bounds = win::rect(avatar);
        let center = POINT {
            x: (bounds.left + bounds.right) / 2,
            y: (bounds.top + bounds.bottom) / 2,
        };
        let dpi = self.anchor.map_or_else(
            || unsafe { GetDpiForWindow(avatar) }.max(96),
            |(_, dpi)| dpi,
        );
        let size = glass::SIZE.map(|v| pixels(v, dpi));
        if self.dpi != dpi || self.image.as_ref().is_none_or(|image| image.size != size) {
            let Ok(image) = Bitmap::new(size) else {
                self.hide();
                return;
            };
            self.image = Some(image);
            self.dpi = dpi;
        }
        let point = self.anchor.map_or(center, |(point, _)| point);
        self.position = win::constrain(point, size, win::work_area(point));
        self.visible = true;
        self.draw();
        unsafe {
            ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
    }
    fn hit(&self, point: POINT) -> Option<usize> {
        (0..3).find(|&i| {
            glass::footer_bounds(self.feedback.buttons, i).is_some_and(|[x, y, w, h]| {
                let [x, y, w, h] = [x, y, w, h].map(|n| pixels(n, self.dpi));
                (x..x + w).contains(&point.x) && (y..y + h).contains(&point.y)
            })
        })
    }
    fn activate(&self, i: usize) {
        let cmd = if self.feedback.buttons[i] == "Из буфера" {
            quick::CLIPBOARD
        } else {
            quick::REPLACE + i as u32
        };
        unsafe {
            PostMessageW(GetWindow(self.hwnd, GW_OWNER), COMMAND, cmd as usize, 0);
        }
    }
    pub fn handle(&mut self, msg: &mut MSG, _animate: bool) -> bool {
        if !self.visible || msg.hwnd != self.hwnd {
            return false;
        }
        match msg.message {
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
                let point = POINT {
                    x: msg.lParam as i16 as i32,
                    y: (msg.lParam >> 16) as i16 as i32,
                };
                let hit = self.hit(point);
                if msg.message == WM_LBUTTONDOWN {
                    self.down = hit;
                }
                if msg.message == WM_LBUTTONUP {
                    if let Some(i) = self.down.take()
                        && Some(i) == hit
                    {
                        self.activate(i);
                    }
                }
                if self.hot != hit || msg.message != WM_MOUSEMOVE {
                    self.hot = hit;
                    self.draw();
                }
                if msg.message == WM_MOUSEMOVE {
                    let mut tracking = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: self.hwnd,
                        dwHoverTime: 0,
                    };
                    unsafe {
                        TrackMouseEvent(&mut tracking);
                    }
                }
                true
            }
            WM_MOUSELEAVE => {
                self.hot = None;
                self.down = None;
                self.draw();
                true
            }
            WM_MOUSEWHEEL => {
                let step = (msg.wParam >> 16) as i16 as i32;
                self.offset =
                    (self.offset - step.signum() * pixels(42, self.dpi)).clamp(0, self.max_offset);
                self.labels.clear();
                self.draw();
                true
            }
            WM_KEYDOWN if msg.wParam == VK_ESCAPE as usize => {
                self.hide();
                true
            }
            _ => false,
        }
    }
    fn draw(&mut self) {
        let Some(image) = &mut self.image else {
            return;
        };
        let [w, h] = image.size.map(|v| v as usize);
        let p = |v| pixels(v, self.dpi);
        if self.labels.is_empty() {
            image.pixels().fill(0);
            unsafe {
                let dc = image.dc;
                let font = native_font(self.dpi, 15, 450);
                let prev = SelectObject(dc, font);
                SetBkMode(dc, TRANSPARENT as i32);
                SetTextColor(dc, 0xffffff);
                let mut area = RECT {
                    left: p(18),
                    right: p(302),
                    top: p(16) - self.offset,
                    bottom: p(126),
                };
                let msg = win::wide(&self.feedback.text);
                let flags = DT_WORDBREAK | DT_NOPREFIX | DT_EDITCONTROL;
                let mut measure = area;
                DrawTextW(dc, msg.as_ptr(), -1, &mut measure, flags | DT_CALCRECT);
                self.max_offset = (measure.bottom - measure.top - p(110)).max(0);
                SaveDC(dc);
                IntersectClipRect(dc, p(16), p(16), p(304), p(126));
                area.bottom = measure.bottom.max(area.bottom);
                if let Some(original) = self.feedback.original.as_deref() {
                    draw_preview(
                        dc,
                        &self.feedback.text,
                        original,
                        area.left,
                        area.top,
                        area.right,
                    );
                } else {
                    DrawTextW(dc, msg.as_ptr(), -1, &mut area, flags);
                }
                RestoreDC(dc, -1);
                SelectObject(dc, prev);
                DeleteObject(font);
            }
            for (i, label) in self.feedback.buttons.iter().enumerate() {
                let Some([x, y, w, h]) = glass::footer_bounds(self.feedback.buttons, i) else {
                    continue;
                };
                text_with_face(
                    image.dc,
                    &mut RECT {
                        left: p(x),
                        top: p(y),
                        right: p(x + w),
                        bottom: p(y + h),
                    },
                    label,
                    p(13),
                    550,
                    0xffffff,
                    ui_face(),
                );
            }
            unsafe {
                GdiFlush();
            }
            // Preview text is painted red in the mask so its coverage can be
            // recovered independently of the white text.
            self.highlights = image
                .pixels()
                .iter()
                .map(|pixel| (((*pixel >> 16) & 255) as u8).saturating_sub(*pixel as u8))
                .collect();
            self.labels = image
                .pixels()
                .iter()
                .map(|pixel| (*pixel as u8).max(((*pixel >> 16) & 255) as u8))
                .collect();
        }
        let buf = image.pixels();
        glass::surface(buf, w, h, self.dpi, 0.86, false);
        glass::footer(
            buf,
            w,
            h,
            self.dpi,
            self.feedback.buttons,
            self.hot,
            self.down,
        );
        let foreground = if self.contrast {
            unsafe { GetSysColor(COLOR_WINDOWTEXT) }
        } else {
            rgb(226, 224, 219)
        };
        let primary = glass::primary_footer(self.feedback.buttons)
            .and_then(|i| glass::footer_bounds(self.feedback.buttons, i))
            .map(|[x, y, width, height]| [p(x), p(y), p(x + width), p(y + height)]);
        for (index, (pixel, &alpha)) in buf.iter_mut().zip(&self.labels).enumerate() {
            if alpha == 0 {
                continue;
            }
            let a = u32::from(alpha);
            let foreground = if self.highlights[index] > 0 && !self.contrast {
                rgb(224, 199, 255)
            } else if primary.is_some_and(|[left, top, right, bottom]| {
                let (x, y) = ((index % w) as i32, (index / w) as i32);
                (left..right).contains(&x) && (top..bottom).contains(&y)
            }) {
                glass::button_text(true)
            } else {
                foreground
            };
            let over = |background, front| (a * front + (255 - a) * background + 127) / 255;
            let r = over((*pixel >> 16) & 255, foreground & 255);
            let g = over((*pixel >> 8) & 255, (foreground >> 8) & 255);
            let b = over(*pixel & 255, (foreground >> 16) & 255);
            let a = over(*pixel >> 24, 255);
            *pixel = (a << 24) | (r << 16) | (g << 8) | b;
        }
        image.present(self.hwnd, self.position, 255);
    }
}
impl Drop for Panel {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
}

pub(crate) struct Bitmap {
    pub(crate) dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u32,
    pub(crate) size: [i32; 2],
}

impl Bitmap {
    pub(crate) fn new([width, height]: [i32; 2]) -> io::Result<Self> {
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return Err(io::Error::last_os_error());
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                DeleteDC(dc);
                return Err(io::Error::last_os_error());
            }
            let previous = SelectObject(dc, bitmap);
            if previous.is_null() {
                DeleteObject(bitmap);
                DeleteDC(dc);
                return Err(io::Error::last_os_error());
            }
            Ok(Self {
                dc,
                bitmap,
                previous,
                bits: bits.cast(),
                size: [width, height],
            })
        }
    }

    pub(crate) fn pixels(&mut self) -> &mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.size[0] * self.size[1]) as usize) }
    }

    pub(crate) fn present(&self, hwnd: HWND, position: POINT, opacity: u8) {
        let size = windows_sys::Win32::Foundation::SIZE {
            cx: self.size[0],
            cy: self.size[1],
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: opacity,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            UpdateLayeredWindow(
                hwnd,
                null_mut(),
                &position,
                &size,
                self.dc,
                &POINT::default(),
                0,
                &blend,
                ULW_ALPHA,
            );
        }
    }
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

pub fn pixels(value: i32, dpi: u32) -> i32 {
    (value * dpi as i32 + 48) / 96
}

pub fn rgb(red: u8, green: u8, blue: u8) -> COLORREF {
    u32::from(red) | u32::from(green) << 8 | u32::from(blue) << 16
}

// Keep byte ranges so UTF-8 words can be compared without changing the text.
fn preview_words(text: &str) -> Vec<(usize, &str)> {
    let mut words = Vec::new();
    let mut start = None;
    for (i, ch) in text.char_indices() {
        if ch.is_whitespace() {
            if let Some(from) = start.take() {
                words.push((from, &text[from..i]));
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(from) = start {
        words.push((from, &text[from..]));
    }
    words
}

fn changed_preview_words(original: &str, result: &str) -> Vec<bool> {
    let before = preview_words(original);
    let after = preview_words(result);
    let mut changed = vec![true; after.len()];
    // Bound the comparison for long documents. Preserve common ends in that case.
    if (before.len() + 1).saturating_mul(after.len() + 1) > 250_000 {
        let prefix = before
            .iter()
            .zip(&after)
            .take_while(|(a, b)| a.1 == b.1)
            .count();
        let suffix = before[prefix..]
            .iter()
            .rev()
            .zip(after[prefix..].iter().rev())
            .take_while(|(a, b)| a.1 == b.1)
            .count();
        changed[..prefix].fill(false);
        changed[after.len() - suffix..].fill(false);
        return changed;
    }
    let width = after.len() + 1;
    let mut lengths = vec![0u32; (before.len() + 1) * width];
    for i in (0..before.len()).rev() {
        for j in (0..after.len()).rev() {
            lengths[i * width + j] = if before[i].1 == after[j].1 {
                1 + lengths[(i + 1) * width + j + 1]
            } else {
                lengths[(i + 1) * width + j].max(lengths[i * width + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < before.len() && j < after.len() {
        if before[i].1 == after[j].1 {
            changed[j] = false;
            i += 1;
            j += 1;
        } else if lengths[(i + 1) * width + j] >= lengths[i * width + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    changed
}

unsafe fn draw_preview(dc: HDC, text: &str, original: &str, left: i32, top: i32, right: i32) {
    let words = preview_words(text);
    let changed = changed_preview_words(original, text);
    unsafe {
        let mut metrics: TEXTMETRICW = std::mem::zeroed();
        GetTextMetricsW(dc, &mut metrics);
        let line = metrics.tmHeight.max(1);
        let width = |s: &[u16]| {
            let mut size = SIZE::default();
            GetTextExtentPoint32W(dc, s.as_ptr(), s.len() as i32, &mut size);
            size.cx
        };
        let (mut x, mut y, mut end) = (left, top, 0);
        for (index, &(start, word)) in words.iter().enumerate() {
            for ch in text[end..start].chars() {
                match ch {
                    '\r' => {}
                    '\n' => {
                        x = left;
                        y += line;
                    }
                    '\t' => {
                        x += width(&[32, 32, 32, 32]);
                    }
                    _ => {
                        let mut buf = [0; 2];
                        let units = ch.encode_utf16(&mut buf);
                        SetTextColor(dc, 0xffffff);
                        TextOutW(dc, x, y, units.as_ptr(), units.len() as i32);
                        x += width(units);
                    }
                }
            }
            let units: Vec<u16> = word.encode_utf16().collect();
            let word_width = width(&units);
            if x > left && x + word_width > right {
                x = left;
                y += line;
            }
            SetTextColor(
                dc,
                if changed[index] {
                    rgb(255, 0, 0)
                } else {
                    0xffffff
                },
            );
            if word_width <= right - left {
                TextOutW(dc, x, y, units.as_ptr(), units.len() as i32);
                x += word_width;
            } else {
                for ch in word.chars() {
                    let mut buf = [0; 2];
                    let units = ch.encode_utf16(&mut buf);
                    let w = width(units);
                    if x > left && x + w > right {
                        x = left;
                        y += line;
                    }
                    TextOutW(dc, x, y, units.as_ptr(), units.len() as i32);
                    x += w;
                }
            }
            end = start + word.len();
        }
    }
}

#[cfg(test)]
mod preview_tests {
    use super::changed_preview_words;

    #[test]
    fn highlights_insertions_and_changes_without_marking_unchanged_words() {
        assert_eq!(
            changed_preview_words("Я освобажусь через пол часа", "Я освобожусь через полчаса"),
            vec![false, true, false, true]
        );
        assert_eq!(
            changed_preview_words("один\nдва", "один\nдва"),
            vec![false, false]
        );
    }
}

pub(crate) fn text_with_face(
    dc: HDC,
    area: &mut RECT,
    label: &str,
    size: i32,
    weight: i32,
    color: COLORREF,
    face: windows_sys::core::PCWSTR,
) {
    let label = win::wide(label);
    unsafe {
        let font = CreateFontW(
            -size,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET.into(),
            0,
            0,
            ANTIALIASED_QUALITY.into(),
            0,
            face,
        );
        let previous = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, color);
        DrawTextW(
            dc,
            label.as_ptr(),
            -1,
            area,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        SelectObject(dc, previous);
        DeleteObject(font);
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match message {
            WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
            WM_ERASEBKGND => 1,
            WM_SETCURSOR => {
                SetCursor(LoadCursorW(null_mut(), IDC_HAND));
                1
            }
            WM_CLOSE => {
                ShowWindow(hwnd, SW_HIDE);
                0
            }
            _ => DefWindowProcW(hwnd, message, w, l),
        }
    }
}

// Native controls keep Windows keyboard, IME and accessibility support.
// Their surrounding window follows the same fourth-power curve as glass::surface.
pub(crate) unsafe fn shape_window(hwnd: HWND, w: i32, h: i32, dpi: u32) {
    unsafe {
        let r = pixels(glass::RADIUS, dpi).min(w / 2).min(h / 2);
        if r <= 0 {
            return;
        }
        let region = CreateRectRgn(0, r, w, h - r);
        if region.is_null() {
            return;
        }
        let row = CreateRectRgn(0, 0, 0, 0);
        if row.is_null() {
            DeleteObject(region);
            return;
        }
        for y in 0..r {
            let dy = 1. - (y as f32 + 0.5) / r as f32;
            let x = (r as f32 * (1. - (1. - dy.powi(4)).sqrt().sqrt())).round() as i32;
            for top in [y, h - y - 1] {
                SetRectRgn(row, x, top, w - x, top + 1);
                CombineRgn(region, region, row, RGN_OR);
            }
        }
        DeleteObject(row);
        if SetWindowRgn(hwnd, region, 1) == 0 {
            DeleteObject(region);
        }
    }
}
const GEOLOGICA: windows_sys::core::PCWSTR = windows_sys::w!("Geologica");

// Keep the private font registered for the process lifetime, including when
// Tiny runs directly from Cargo or the standalone executable is moved.
pub(crate) fn ui_face() -> windows_sys::core::PCWSTR {
    static LOADED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *LOADED.get_or_init(load_ui_font) {
        GEOLOGICA
    } else {
        windows_sys::w!("Segoe UI")
    }
}

fn load_ui_font() -> bool {
    let data = include_bytes!("../../web/src/fonts/Geologica-Variable.ttf");
    unsafe {
        let mut count = 0;
        let resource = AddFontMemResourceEx(
            data.as_ptr().cast(), data.len() as u32, std::ptr::null(), &mut count,
        );
        if resource.is_null() || count == 0 {
            return false;
        }
        // CreateFontW also succeeds on silent GDI substitution. Check the
        // actual family and Cyrillic coverage before caching the choice.
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return false;
        }
        let font = native_font_with_face(96, 13, 450, GEOLOGICA);
        let previous = SelectObject(dc, font);
        let mut face = [0u16; 64];
        let mut glyphs = [0u16; 4];
        let valid = !previous.is_null()
            && GetTextFaceW(dc, face.len() as i32, face.as_mut_ptr()) > 0
            && face.into_iter().take_while(|c| *c != 0).eq("Geologica".encode_utf16())
            && GetGlyphIndicesW(dc, windows_sys::w!("ИрЁя"), 4, glyphs.as_mut_ptr(), GGI_MARK_NONEXISTING_GLYPHS) == 4
            && !glyphs.contains(&0xffff);
        SelectObject(dc, previous);
        DeleteObject(font);
        DeleteDC(dc);
        valid
    }
}

pub(crate) fn native_font(dpi: u32, size: i32, weight: i32) -> HFONT {
    native_font_with_face(dpi, size, weight, ui_face())
}

pub(crate) fn native_font_with_face(
    dpi: u32,
    size: i32,
    weight: i32,
    face: windows_sys::core::PCWSTR,
) -> HFONT {
    unsafe {
        CreateFontW(
            -pixels(size, dpi),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET.into(),
            0,
            0,
            ANTIALIASED_QUALITY.into(),
            0,
            face,
        )
    }
}
pub(crate) unsafe fn draw_button(
    item: &windows_sys::Win32::UI::Controls::DRAWITEMSTRUCT,
    font: HFONT,
    label: &str,
    primary: bool,
    hover: f32,
) {
    unsafe { draw_button_with_radius(item, font, label, primary, hover, glass::CONTROL_RADIUS) }
}

pub(crate) unsafe fn draw_button_with_radius(
    item: &windows_sys::Win32::UI::Controls::DRAWITEMSTRUCT,
    font: HFONT,
    label: &str,
    primary: bool,
    hover: f32,
    radius: i32,
) {
    use windows_sys::Win32::UI::Controls::{ODS_FOCUS, ODS_SELECTED};
    unsafe {
        let dc = item.hDC;
        let mut r = item.rcItem;
        let contrast = win::high_contrast();
        let pressed = item.itemState & ODS_SELECTED != 0;
        let focus = item.itemState & ODS_FOCUS != 0;
        SaveDC(dc);
        if !contrast && let Ok(mut image) = Bitmap::new([r.right, r.bottom]) {
            let dpi = windows_sys::Win32::UI::HiDpi::GetDpiForWindow(item.hwndItem);
            glass::control_with_radius(
                image.pixels(),
                r.right as usize,
                r.bottom as usize,
                glass::button_color(primary, hover, pressed),
                focus,
                pixels(radius, dpi) as f32,
            );
            BitBlt(dc, 0, 0, r.right, r.bottom, image.dc, 0, 0, SRCCOPY);
        } else {
            FillRect(dc, &r, GetSysColorBrush(COLOR_BTNFACE));
            if focus {
                DrawFocusRect(dc, &r);
            }
        }
        SelectObject(dc, font);
        SetTextColor(
            dc,
            if contrast {
                GetSysColor(COLOR_BTNTEXT)
            } else {
                glass::button_text(primary)
            },
        );
        SetBkMode(dc, TRANSPARENT as i32);
        DrawTextW(
            dc,
            win::wide(label).as_ptr(),
            -1,
            &mut r,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        RestoreDC(dc, -1);
    }
}
