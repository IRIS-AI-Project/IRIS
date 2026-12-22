use crate::panel::Bitmap as Surface;
use std::io;
const KIND: windows_sys::core::PCWSTR = windows_sys::w!("IrisTiny.Kind");
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::SystemInformation::{
    GetLocalTime, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::{panel, win};

const CLASS: windows_sys::core::PCWSTR = windows_sys::w!("IrisTiny.Widget");
const TICK: usize = 1;
pub const HIDE: u32 = WM_APP + 4;
pub const MOVED: u32 = WM_APP + 5;
pub const REFRESH: u32 = WM_APP + 10;

#[repr(usize)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Clock = 1,
    Calendar = 2,
    Memory = 3,
}

impl Kind {
    pub fn from_id(id: usize) -> Option<Self> {
        match id {
            1 => Some(Self::Clock),
            2 => Some(Self::Calendar),
            3 => Some(Self::Memory),
            _ => None,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Clock => "Часы · Iris Tiny",
            Self::Calendar => "Календарь · Iris Tiny",
            Self::Memory => "Память · Iris Tiny",
        }
    }

    fn size(self) -> [i32; 2] {
        match self {
            Self::Clock => [218, 132],
            Self::Calendar => [286, 286],
            Self::Memory => [240, 164],
        }
    }

    fn refresh_ms(self) -> u32 {
        match self {
            Self::Clock | Self::Calendar => {
                let t = local_time();
                (60_000 - u32::from(t.wSecond) * 1000 - u32::from(t.wMilliseconds)).max(16)
            }
            Self::Memory => 5000,
        }
    }
}

pub struct Widget {
    hwnd: HWND,
    kind: Kind,
    surface: Surface,
    dpi: u32,
}

impl Widget {
    pub fn new(parent: HWND, kind: Kind) -> io::Result<Self> {
        win::register(CLASS, Some(widget_proc))?;
        let hwnd = win::popup(CLASS, kind.title(), WS_EX_LAYERED | WS_EX_NOACTIVATE)?;
        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
        let size = kind.size().map(|value| panel::pixels(value, dpi));
        let surface = Surface::new(size).inspect_err(|_| unsafe {
            DestroyWindow(hwnd);
        })?;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, parent as isize);
            if SetPropW(hwnd, KIND, kind as usize as HANDLE) == 0 {
                let err = io::Error::last_os_error();
                DestroyWindow(hwnd);
                return Err(err);
            }
        }
        Ok(Self {
            hwnd,
            kind,
            surface,
            dpi,
        })
    }

    pub fn show(&mut self, position: Option<[i32; 2]>) {
        let start = position.map_or(POINT { x: 0, y: 0 }, |[x, y]| POINT { x, y });
        let work = win::work_area(start);
        win::move_to(self.hwnd, start);
        let dpi = unsafe { GetDpiForWindow(self.hwnd) }.max(96);
        let offset = match self.kind {
            Kind::Clock => POINT { x: 24, y: 24 },
            Kind::Calendar => POINT { x: 24, y: 210 },
            Kind::Memory => POINT { x: 260, y: 24 },
        };
        let preferred = position.map_or(
            POINT {
                x: work.left + panel::pixels(offset.x, dpi),
                y: work.top + panel::pixels(offset.y, dpi),
            },
            |_| start,
        );
        if dpi != self.dpi
            && let Ok(surface) =
                Surface::new(self.kind.size().map(|value| panel::pixels(value, dpi)))
        {
            self.surface = surface;
            self.dpi = dpi;
        }
        let size = self.kind.size().map(|value| panel::pixels(value, self.dpi));
        let location = win::constrain(preferred, size, work);
        win::place(self.hwnd, location, size);
        self.redraw();
        unsafe {
            ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            schedule_tick(self.hwnd, self.kind);
        }
    }

    pub fn hide(&self) {
        unsafe {
            KillTimer(self.hwnd, TICK);
            ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    pub fn position(&self) -> [i32; 2] {
        let bounds = win::rect(self.hwnd);
        [bounds.left, bounds.top]
    }

    pub fn refresh_material(&mut self) {
        if unsafe { IsWindowVisible(self.hwnd) } != 0 {
            self.redraw();
        }
    }

    fn redraw(&mut self) {
        let current_dpi = unsafe { GetDpiForWindow(self.hwnd) }.max(96);
        if current_dpi != self.dpi
            && let Ok(surface) = Surface::new(
                self.kind
                    .size()
                    .map(|value| panel::pixels(value, current_dpi)),
            )
        {
            self.surface = surface;
            self.dpi = current_dpi;
        }
        self.surface.render(self.kind, self.dpi);
        let bounds = win::rect(self.hwnd);
        self.surface.present(
            self.hwnd,
            POINT {
                x: bounds.left,
                y: bounds.top,
            },
            255,
        );
    }
}

impl Drop for Widget {
    fn drop(&mut self) {
        unsafe {
            KillTimer(self.hwnd, TICK);
            RemovePropW(self.hwnd, KIND);
            DestroyWindow(self.hwnd);
        }
    }
}

impl Surface {
    fn render(&mut self, kind: Kind, dpi: u32) {
        let [width, height] = self.size;
        let scale = dpi as f32 / 96.0;
        let dc = self.dc;
        let pixels = self.pixels();
        pixels.fill(0);
        draw_glass(pixels, width as usize, height as usize, scale);
        match kind {
            Kind::Clock => draw_clock(dc, pixels, width, height, scale),
            Kind::Calendar => draw_calendar(dc, pixels, width, height, scale),
            Kind::Memory => draw_memory(dc, pixels, width, height, scale),
        }
    }
}
fn draw_glass(pixels: &mut [u32], width: usize, height: usize, scale: f32) {
    let half_w = width as f32 * 0.5;
    let half_h = height as f32 * 0.5;
    let radius = 32.0 * scale;
    for y in 0..height {
        for x in 0..width {
            let dx = (x as f32 + 0.5 - half_w).abs() - (half_w - radius);
            let dy = (y as f32 + 0.5 - half_h).abs() - (half_h - radius);
            let outside = dx.max(0.0).hypot(dy.max(0.0));
            let inside = dx.max(dy).min(0.0);
            let distance = outside + inside - radius;
            let coverage = (0.5 - distance).clamp(0.0, 1.0);
            if coverage == 0.0 {
                continue;
            }
            let glow = (0.32
                - ((x as f32 / width as f32 - 0.18).powi(2)
                    + (y as f32 / height as f32 - 0.1).powi(2))
                .sqrt()
                    * 0.32)
                .clamp(0.0, 0.32);
            let alpha = (203.0 * coverage).round() as u32;
            let r = ((28.0 + glow * 22.0) * alpha as f32 / 255.0).round() as u32;
            let g = ((27.0 + glow * 16.0) * alpha as f32 / 255.0).round() as u32;
            let b = ((33.0 + glow * 34.0) * alpha as f32 / 255.0).round() as u32;
            pixels[y * width + x] = (alpha << 24) | (r << 16) | (g << 8) | b;
        }
    }
    let inset = (1.0 * scale).round() as i32;
    draw_outline(pixels, width, height, scale, inset);
}

fn draw_outline(pixels: &mut [u32], width: usize, height: usize, scale: f32, inset: i32) {
    let inset = inset.max(1) as f32;
    let half_w = width as f32 * 0.5 - inset;
    let half_h = height as f32 * 0.5 - inset;
    let radius = 32.0 * scale - inset;
    for y in 0..height {
        for x in 0..width {
            let dx = (x as f32 + 0.5 - width as f32 * 0.5).abs() - (half_w - radius);
            let dy = (y as f32 + 0.5 - height as f32 * 0.5).abs() - (half_h - radius);
            let distance = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius;
            if distance.abs() > 0.75 * scale.max(1.0) {
                continue;
            }
            blend_pixel(
                &mut pixels[y * width + x],
                [185, 185, 185],
                (42.0 * (1.0 - distance.abs() / (0.75 * scale.max(1.0)))).clamp(0.0, 42.0) as u8,
            );
        }
    }
}

fn blend_pixel(target: &mut u32, color: [u8; 3], alpha: u8) {
    let source_alpha = u32::from(alpha);
    let dest_alpha = (*target >> 24) & 0xff;
    let inv = 255 - source_alpha;
    let channel = |shift: u32| {
        let index = match shift {
            16 => 0,
            8 => 1,
            _ => 2,
        };
        let src = u32::from(color[index]) * source_alpha / 255;
        let dst = (*target >> shift) & 0xffu32;
        src + dst * inv / 255
    };
    *target = ((source_alpha + dest_alpha * inv / 255) << 24)
        | (channel(16) << 16)
        | (channel(8) << 8)
        | channel(0);
}

#[allow(clippy::too_many_arguments)]
fn fill_round(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    scale: f32,
    rect: [f32; 4],
    radius: f32,
    color: [u8; 3],
    alpha: u8,
) {
    let [left, top, right, bottom] = rect.map(|value| value * scale);
    let x0 = left.floor().max(0.0) as usize;
    let y0 = top.floor().max(0.0) as usize;
    let x1 = right.ceil().min(width as f32) as usize;
    let y1 = bottom.ceil().min(height as f32) as usize;
    let r = radius * scale;
    for y in y0..y1 {
        for x in x0..x1 {
            let dx = (x as f32 + 0.5 - (left + right) * 0.5).abs() - ((right - left) * 0.5 - r);
            let dy = (y as f32 + 0.5 - (top + bottom) * 0.5).abs() - ((bottom - top) * 0.5 - r);
            let distance = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r;
            let coverage = (0.5 - distance).clamp(0.0, 1.0);
            if coverage > 0.0 {
                blend_pixel(
                    &mut pixels[y * width + x],
                    color,
                    (f32::from(alpha) * coverage) as u8,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn text(
    dc: HDC,
    pixels: &mut [u32],
    canvas_width: i32,
    scale: f32,
    rect: [i32; 4],
    label: &str,
    points: i32,
    weight: i32,
    color: COLORREF,
    align: u32,
) {
    let size = points as f32 * scale;
    let font = unsafe {
        CreateFontW(
            -(size.round() as i32),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            ANTIALIASED_QUALITY as u32,
            (DEFAULT_PITCH | FF_DONTCARE) as u32,
            windows_sys::w!("Geologica"),
        )
    };
    if font.is_null() {
        return;
    }
    let mut bounds = RECT {
        left: (rect[0] as f32 * scale).round() as i32,
        top: (rect[1] as f32 * scale).round() as i32,
        right: (rect[2] as f32 * scale).round() as i32,
        bottom: (rect[3] as f32 * scale).round() as i32,
    };
    let encoded = win::wide(label);
    let canvas_width = canvas_width as usize;
    let left = bounds.left.clamp(0, canvas_width as i32) as usize;
    let right = bounds.right.clamp(0, canvas_width as i32) as usize;
    let top = bounds.top.clamp(0, (pixels.len() / canvas_width) as i32) as usize;
    let bottom = bounds.bottom.clamp(0, (pixels.len() / canvas_width) as i32) as usize;
    let mut before = Vec::with_capacity((right - left) * (bottom - top));
    for y in top..bottom {
        before.extend_from_slice(&pixels[y * canvas_width + left..y * canvas_width + right]);
    }
    unsafe {
        let old_font = SelectObject(dc, font as HGDIOBJ);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, color);
        DrawTextW(
            dc,
            encoded.as_ptr(),
            encoded.len().saturating_sub(1) as i32,
            &mut bounds,
            DT_NOPREFIX | DT_VCENTER | DT_SINGLELINE | align,
        );
        GdiFlush();
        let target = [
            (color & 0xff) as f32,
            ((color >> 8) & 0xff) as f32,
            ((color >> 16) & 0xff) as f32,
        ];
        let mut saved = 0;
        for y in top..bottom {
            for x in left..right {
                let index = y * canvas_width + x;
                let background = before[saved];
                saved += 1;
                let after = pixels[index];
                let old_rgb = [
                    ((background >> 16) & 0xff) as f32,
                    ((background >> 8) & 0xff) as f32,
                    (background & 0xff) as f32,
                ];
                let new_rgb = [
                    ((after >> 16) & 0xff) as f32,
                    ((after >> 8) & 0xff) as f32,
                    (after & 0xff) as f32,
                ];
                let mut numerator = 0.0;
                let mut denominator = 0.0;
                for channel in 0..3 {
                    let delta = target[channel] - old_rgb[channel];
                    numerator += (new_rgb[channel] - old_rgb[channel]) * delta;
                    denominator += delta * delta;
                }
                let coverage = if denominator > 1.0 {
                    (numerator / denominator).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                if coverage <= 0.0 {
                    pixels[index] = (background & 0xff00_0000) | (after & 0x00ff_ffff);
                    continue;
                }
                let old_alpha = ((background >> 24) & 0xff) as f32;
                let alpha = (coverage * 255.0 + old_alpha * (1.0 - coverage)).round() as u32;
                pixels[index] = (alpha << 24) | (after & 0x00ff_ffff);
            }
        }
        SelectObject(dc, old_font);
        DeleteObject(font as HGDIOBJ);
    }
}

fn local_time() -> SYSTEMTIME {
    let mut time = SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut time) };
    time
}

fn draw_clock(dc: HDC, pixels: &mut [u32], width: i32, _height: i32, scale: f32) {
    let now = local_time();
    let weekdays = [
        "воскресенье",
        "понедельник",
        "вторник",
        "среда",
        "четверг",
        "пятница",
        "суббота",
    ];
    let months = [
        "января",
        "февраля",
        "марта",
        "апреля",
        "мая",
        "июня",
        "июля",
        "августа",
        "сентября",
        "октября",
        "ноября",
        "декабря",
    ];
    text(
        dc,
        pixels,
        width,
        scale,
        [24, 16, 192, 36],
        "СЕЙЧАС",
        10,
        620,
        panel::rgb(179, 179, 179),
        DT_LEFT,
    );
    text(
        dc,
        pixels,
        width,
        scale,
        [21, 33, 198, 92],
        &format!("{:02}:{:02}", now.wHour, now.wMinute),
        48,
        620,
        panel::rgb(245, 245, 245),
        DT_LEFT,
    );
    text(
        dc,
        pixels,
        width,
        scale,
        [24, 93, 198, 116],
        &format!(
            "{}, {} {}",
            weekdays[now.wDayOfWeek as usize],
            now.wDay,
            months[now.wMonth.saturating_sub(1) as usize]
        ),
        11,
        480,
        panel::rgb(201, 201, 201),
        DT_LEFT,
    );
}

fn draw_calendar(dc: HDC, pixels: &mut [u32], width: i32, height: i32, scale: f32) {
    let now = local_time();
    let months = [
        "Январь",
        "Февраль",
        "Март",
        "Апрель",
        "Май",
        "Июнь",
        "Июль",
        "Август",
        "Сентябрь",
        "Октябрь",
        "Ноябрь",
        "Декабрь",
    ];
    let month_index = now.wMonth.saturating_sub(1) as usize;
    text(
        dc,
        pixels,
        width,
        scale,
        [22, 16, 186, 43],
        &format!("{} {}", months[month_index], now.wYear),
        17,
        570,
        panel::rgb(243, 243, 243),
        DT_LEFT,
    );
    text(
        dc,
        pixels,
        width,
        scale,
        [193, 18, 262, 40],
        &format!("{:02}.{:02}", now.wDay, now.wMonth),
        12,
        620,
        panel::rgb(183, 183, 183),
        DT_RIGHT,
    );

    let labels = ["ПН", "ВТ", "СР", "ЧТ", "ПТ", "СБ", "ВС"];
    let x0 = 18.0;
    let col_width = 250.0 / 7.0;
    for (column, label) in labels.iter().enumerate() {
        let left = x0 + column as f32 * col_width;
        text(
            dc,
            pixels,
            width,
            scale,
            [(left + 1.0) as i32, 54, (left + col_width - 1.0) as i32, 75],
            label,
            9,
            570,
            panel::rgb(149, 149, 149),
            DT_CENTER,
        );
    }
    let first_weekday = weekday_monday(now.wYear as i32, now.wMonth as i32, 1);
    let days = days_in_month(now.wYear as i32, now.wMonth as i32);
    for day in 1..=days {
        let cell = first_weekday + day - 1;
        let row = cell / 7;
        let column = cell % 7;
        let left = x0 + column as f32 * col_width;
        let top = 83.0 + row as f32 * 32.0;
        if day == now.wDay as i32 {
            fill_round(
                pixels,
                width as usize,
                height as usize,
                scale,
                [left + 1.0, top, left + col_width - 1.0, top + 28.0],
                14.0,
                [85, 85, 85],
                230,
            );
        }
        text(
            dc,
            pixels,
            width,
            scale,
            [
                (left + 1.0) as i32,
                top as i32,
                (left + col_width - 1.0) as i32,
                (top + 28.0) as i32,
            ],
            &day.to_string(),
            14,
            if day == now.wDay as i32 { 620 } else { 460 },
            if day == now.wDay as i32 {
                panel::rgb(255, 255, 255)
            } else {
                panel::rgb(220, 220, 220)
            },
            DT_CENTER,
        );
    }
}

fn days_in_month(year: i32, month: i32) -> i32 {
    match month {
        2 if year % 400 == 0 || (year % 4 == 0 && year % 100 != 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn weekday_monday(year: i32, month: i32, day: i32) -> i32 {
    let (year, month) = if month < 3 {
        (year - 1, month + 12)
    } else {
        (year, month)
    };
    let k = year % 100;
    let j = year / 100;
    let zeller = (day + (13 * (month + 1)) / 5 + k + k / 4 + j / 4 + 5 * j) % 7;
    (zeller + 5) % 7
}

fn draw_memory(dc: HDC, pixels: &mut [u32], width: i32, height: i32, scale: f32) {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) } != 0;
    text(
        dc,
        pixels,
        width,
        scale,
        [23, 16, 214, 37],
        "СИСТЕМА",
        10,
        620,
        panel::rgb(179, 179, 179),
        DT_LEFT,
    );
    text(
        dc,
        pixels,
        width,
        scale,
        [21, 38, 215, 72],
        "Оперативная память",
        16,
        560,
        panel::rgb(242, 242, 242),
        DT_LEFT,
    );
    if ok {
        let used = status.ullTotalPhys.saturating_sub(status.ullAvailPhys);
        let total_gb = status.ullTotalPhys as f64 / 1_073_741_824.0;
        let used_gb = used as f64 / 1_073_741_824.0;
        text(
            dc,
            pixels,
            width,
            scale,
            [23, 82, 214, 104],
            &format!("{used_gb:.1} из {total_gb:.1} ГБ").replace('.', ","),
            13,
            520,
            panel::rgb(222, 222, 222),
            DT_LEFT,
        );
        let percent = status.dwMemoryLoad.min(100);
        let bar_y = 111.0;
        fill_round(
            pixels,
            width as usize,
            height as usize,
            scale,
            [23.0, bar_y, 217.0, bar_y + 7.0],
            4.0,
            [58, 58, 58],
            180,
        );
        fill_round(
            pixels,
            width as usize,
            height as usize,
            scale,
            [
                23.0,
                bar_y,
                23.0 + 194.0 * percent as f32 / 100.0,
                bar_y + 7.0,
            ],
            4.0,
            [116, 116, 116],
            238,
        );
        text(
            dc,
            pixels,
            width,
            scale,
            [22, 124, 217, 150],
            &format!("Загрузка  {percent}%"),
            11,
            520,
            panel::rgb(181, 181, 181),
            DT_LEFT,
        );
    } else {
        text(
            dc,
            pixels,
            width,
            scale,
            [23, 84, 214, 110],
            "Нет данных о памяти",
            12,
            480,
            panel::rgb(199, 199, 199),
            DT_LEFT,
        );
    }
}

fn schedule_tick(hwnd: HWND, kind: Kind) {
    unsafe { SetTimer(hwnd, TICK, kind.refresh_ms(), None) };
}

unsafe extern "system" fn widget_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        let kind = Kind::from_id(GetPropW(hwnd, KIND) as usize);
        match message {
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            WM_NCHITTEST => HTCAPTION as LRESULT,
            WM_EXITSIZEMOVE => {
                PostMessageW(
                    GetWindowLongPtrW(hwnd, GWLP_USERDATA) as HWND,
                    MOVED,
                    kind.map_or(0, |value| value as usize),
                    0,
                );
                0
            }
            WM_CLOSE | WM_NCRBUTTONUP => {
                PostMessageW(
                    GetWindowLongPtrW(hwnd, GWLP_USERDATA) as HWND,
                    HIDE,
                    kind.map_or(0, |value| value as usize),
                    0,
                );
                0
            }
            WM_DPICHANGED => {
                let area = &*(l as *const RECT);
                let Some(kind) = kind else { return 0 };
                let dpi = (w & 0xffff) as u32;
                let size = kind.size().map(|value| panel::pixels(value, dpi));
                win::place(
                    hwnd,
                    POINT {
                        x: area.left,
                        y: area.top,
                    },
                    size,
                );
                PostMessageW(
                    GetWindowLongPtrW(hwnd, GWLP_USERDATA) as HWND,
                    REFRESH,
                    kind as usize,
                    0,
                );
                0
            }
            WM_TIMECHANGE | WM_TIMER if IsWindowVisible(hwnd) != 0 => {
                let parent = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as HWND;
                PostMessageW(parent, REFRESH, kind.map_or(0, |value| value as usize), 0);
                schedule_tick(hwnd, kind.unwrap_or(Kind::Clock));
                0
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                EndPaint(hwnd, &ps);
                0
            }
            _ => DefWindowProcW(hwnd, message, w, l),
        }
    }
}

#[test]
fn calendar_grid() {
    assert_eq!(weekday_monday(2026, 12, 14), 0);
    assert_eq!(weekday_monday(2026, 2, 1), 6);
    assert_eq!(days_in_month(2000, 2), 29);
    assert_eq!(days_in_month(2100, 2), 28);
}
