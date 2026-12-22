use std::io;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;

use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;

use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::{panel, win};

const CLASS: windows_sys::core::PCWSTR = windows_sys::w!("IrisTiny.Sides");
const SIZE: i32 = 44;
const LEFT: usize = 1;
const LAUNCH: usize = 2;
const EDIT: usize = 3;
const FILE: usize = 4;
const TOOLS_CLICK: u32 = WM_APP + 20;
const HOVER_PREVIEW: u32 = WM_APP + 21;
const HOVER_LEAVE: u32 = WM_APP + 22;
use std::time::Instant;

pub fn anchors(bounds: RECT, dpi: u32) -> [POINT; 4] {
    let px = |n| panel::pixels(n, dpi);
    let size = px(SIZE);
    let inset = px(8).min(((bounds.right - bounds.left - 2 * size - px(4)) / 2).max(0));
    let x = bounds.left + inset;
    let right = bounds.right - inset - size;
    let y = bounds.top + ((bounds.bottom - bounds.top) as f32 * 0.12).round() as i32;
    [
        POINT {
            x,
            y: y + size + px(10),
        },
        POINT { x, y },
        POINT { x: right, y },
        POINT {
            x: right,
            y: y + size,
        },
    ]
}

struct Tween {
    from: f32,
    to: f32,
    start: Instant,
}
impl Tween {
    fn fixed(v: f32) -> Self {
        Self {
            from: v,
            to: v,
            start: Instant::now(),
        }
    }
    fn sample(&self, ms: f32, power: i32) -> f32 {
        let t = (self.start.elapsed().as_secs_f32() * 1000. / ms).min(1.);
        self.to + (self.from - self.to) * (1. - t).powi(power)
    }
    fn change(&mut self, from: f32, to: f32, motion: bool) {
        *self = Self {
            from: if motion { from } else { to },
            ..Self::fixed(to)
        };
    }
}

struct Button {
    hwnd: HWND,
    id: usize,
    bitmap: panel::Bitmap,
    position: POINT,
    dpi: u32,
    light: Tween,
    pressed: bool,
    dirty: bool,
}
impl Button {
    fn new(avatar: HWND, id: usize, title: &str, dpi: u32) -> io::Result<Self> {
        let bitmap = panel::Bitmap::new([panel::pixels(SIZE, dpi); 2])?;
        let hwnd = win::popup(
            CLASS,
            title,
            WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
        )?;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, avatar as isize);
        }
        Ok(Self {
            hwnd,
            id,
            bitmap,
            position: POINT::default(),
            dpi,
            light: Tween::fixed(0.),
            pressed: false,
            dirty: true,
        })
    }
}
impl Drop for Button {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
}

pub struct Sides {
    avatar: HWND,
    buttons: [Button; 4],
    motion: bool,
    presence: Tween,
    active: bool,
    preview_sent: bool,
}
impl Sides {
    pub fn new(avatar: HWND) -> io::Result<Self> {
        win::register(CLASS, Some(side_proc))?;
        let dpi = unsafe { GetDpiForWindow(avatar) }.max(96);
        let button = |id, title| Button::new(avatar, id, title, dpi);
        Ok(Self {
            avatar,
            buttons: [
                button(LEFT, "Инструменты")?,
                button(LAUNCH, "Открыть Iris")?,
                button(EDIT, "Редактор текста")?,
                button(FILE, "Файлы для Iris")?,
            ],
            motion: true,
            presence: Tween::fixed(0.),
            active: false,
            preview_sent: false,
        })
    }
    fn opacity(&self) -> f32 {
        self.presence
            .sample(if self.visible() { 180. } else { 110. }, 3)
    }
    pub fn show(&mut self, avatar: HWND, motion: bool) {
        self.motion = motion;
        let dpi = unsafe { GetDpiForWindow(avatar) }.max(96);
        for (b, pos) in self.buttons.iter_mut().zip(anchors(win::rect(avatar), dpi)) {
            if b.dpi != dpi
                && let Ok(bitmap) = panel::Bitmap::new([panel::pixels(SIZE, dpi); 2])
            {
                b.bitmap = bitmap;
                b.dpi = dpi;
            }
            b.position = pos;
            b.dirty = true;
        }
        self.presence.change(self.opacity(), 1., motion);
        self.frame();
        for b in &self.buttons {
            unsafe {
                ShowWindow(b.hwnd, SW_SHOWNOACTIVATE);
            }
        }
    }
    pub fn close(&mut self) {
        self.presence.change(self.opacity(), 0., self.motion);
        for b in &mut self.buttons {
            b.dirty = true;
        }
        self.frame();
    }
    pub fn hide(&mut self) {
        self.presence = Tween::fixed(0.);
        self.active = false;
        self.preview_sent = false;
        for b in &mut self.buttons {
            unsafe {
                ShowWindow(b.hwnd, SW_HIDE);
            }
            b.light = Tween::fixed(0.);
            b.pressed = false;
            b.dirty = true;
        }
    }
    pub fn visible(&self) -> bool {
        self.presence.to == 1.
    }
    pub fn contains_cursor(&self) -> bool {
        let hwnd = unsafe { WindowFromPoint(win::cursor()) };
        hwnd == self.avatar || self.buttons.iter().any(|b| b.hwnd == hwnd)
    }
    pub fn over_tools(&self) -> bool {
        self.buttons[0].light.to == 1.
    }
    pub fn tick(&mut self, active: bool) -> bool {
        if active != self.active {
            self.active = active;
            self.buttons[0].dirty = true;
        }
        let under = unsafe { WindowFromPoint(win::cursor()) };
        if !self.visible() && (under == self.avatar || self.buttons.iter().any(|b| b.hwnd == under))
        {
            self.presence.change(self.opacity(), 1., self.motion);
        }
        self.hover(under);
        self.frame()
    }
    fn hover(&mut self, under: HWND) {
        for b in &mut self.buttons {
            let hot = under == b.hwnd;
            if b.light.to != f32::from(hot) {
                b.light
                    .change(b.light.sample(150., 2), f32::from(hot), self.motion);
                if !hot {
                    b.pressed = false;
                }
                b.dirty = true;
                if b.id == LEFT {
                    self.preview_sent = false;
                    if !hot {
                        unsafe {
                            PostMessageW(self.avatar, HOVER_LEAVE, 0, 0);
                        }
                    }
                }
            }
            if b.id == LEFT
                && hot
                && !self.preview_sent
                && b.light.start.elapsed().as_millis() >= 65
            {
                self.preview_sent = true;
                unsafe {
                    PostMessageW(self.avatar, HOVER_PREVIEW, 0, 0);
                }
            }
        }
    }
    fn frame(&mut self) -> bool {
        let shown = self.opacity();
        if !self.visible() && shown == 0. {
            self.hide();
            return false;
        }
        let moving = shown != self.presence.to;
        for b in &mut self.buttons {
            if !b.dirty && !moving {
                continue;
            }
            let hot = b.light.sample(150., 2);
            let active = b.id == LEFT && self.active;
            let size = panel::pixels(SIZE, b.dpi) as usize;
            render_button(b.bitmap.pixels(), size, b.dpi, b.id, hot, active, b.pressed);
            let base = if active { 0.78 } else { 0.52 };
            b.bitmap.present(
                b.hwnd,
                b.position,
                (255. * shown * (base + (1. - base) * hot)).round() as u8,
            );
            b.dirty = moving || hot != b.light.to;
        }
        true
    }
    pub fn handle(&mut self, msg: &mut MSG) -> bool {
        if !self.visible() {
            return false;
        }
        let Some(b) = self.buttons.iter_mut().find(|b| b.hwnd == msg.hwnd) else {
            return false;
        };
        match msg.message {
            WM_LBUTTONDOWN => {
                b.pressed = true;
                b.dirty = true;
                if b.id == LEFT {
                    self.preview_sent = true;
                }
                true
            }
            WM_LBUTTONUP => {
                if b.pressed {
                    b.pressed = false;
                    b.dirty = true;
                    unsafe {
                        if b.id == LEFT {
                            PostMessageW(self.avatar, TOOLS_CLICK, 0, 0);
                        } else {
                            let command = match b.id {
                                EDIT => panel::EDITOR,
                                FILE => panel::FILES,
                                _ => panel::OPEN_IRIS,
                            };
                            PostMessageW(self.avatar, panel::COMMAND, command as usize, 0);
                        }
                    }
                }
                true
            }
            _ => false,
        }
    }
}

fn render_button(
    pixels: &mut [u32],
    side: usize,
    dpi: u32,
    id: usize,
    hot: f32,
    active: bool,
    pressed: bool,
) {
    let scale = dpi as f32 / 96.;
    let width = side;
    let r = side as f32 / 2.;
    pixels.fill(0);
    for y in 0..side {
        for x in 0..side {
            let dx = (x as f32 + 0.5 - r).abs() / r;
            let mut dy = (y as f32 + 0.5 - r) / r;
            if id == EDIT {
                dy = dy.min(0.);
            } else if id == FILE {
                dy = dy.max(0.);
            }
            let distance = r * (1. - (dx.powi(4) + dy.powi(4)).sqrt().sqrt());
            let shade =
                (1. - y as f32 / side as f32) * 7. + hot * 12. - if pressed { 14. } else { 0. };
            let base = if active {
                [97., 82., 124.]
            } else {
                [41., 42., 49.]
            };
            blend_pixel(
                &mut pixels[y * side + x],
                base.map(|c| (c + shade) as u8),
                ((distance + 0.5).clamp(0., 1.) * 249.) as u8,
            );
        }
    }
    let icon = [244, 241, 250];
    let track = [205, 199, 219];
    if id == EDIT || id == FILE {
        let path: &[[f32; 2]] = if id == EDIT {
            &[
                [13., 31.],
                [14., 26.],
                [26., 14.],
                [30., 18.],
                [18., 30.],
                [13., 31.],
                [14., 26.],
                [18., 30.],
            ]
        } else {
            &[
                [12., 29.],
                [12., 15.],
                [19., 15.],
                [22., 18.],
                [32., 18.],
                [32., 29.],
                [12., 29.],
            ]
        };
        for pts in path.windows(2) {
            line(pixels, width, scale, pts[0], pts[1], 1.7, icon, 255);
        }
        return;
    }
    if id == LEFT {
        for (row, knob) in [(16.0, 20.0), (22.0, 26.0), (28.0, 17.0)] {
            line(
                pixels,
                width,
                scale,
                [13.5, row],
                [30.5, row],
                1.45,
                track,
                216,
            );
            circle(pixels, width, scale, [knob, row], 2.45, [37, 34, 43], 255);
            circle(pixels, width, scale, [knob, row], 1.55, icon, 255);
        }
    } else {
        line(
            pixels,
            width,
            scale,
            [13.0, 22.0],
            [30.0, 22.0],
            1.8,
            icon,
            248,
        );
        line(
            pixels,
            width,
            scale,
            [23.0, 15.0],
            [30.0, 22.0],
            1.8,
            icon,
            248,
        );
        line(
            pixels,
            width,
            scale,
            [30.0, 22.0],
            [23.0, 29.0],
            1.8,
            icon,
            248,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn line(
    pixels: &mut [u32],
    side: usize,
    scale: f32,
    start: [f32; 2],
    end: [f32; 2],
    thickness: f32,
    color: [u8; 3],
    alpha: u8,
) {
    let [x1, y1] = [start[0] * scale, start[1] * scale];
    let [x2, y2] = [end[0] * scale, end[1] * scale];
    let dx = x2 - x1;
    let dy = y2 - y1;
    let length2 = dx * dx + dy * dy;
    let radius = thickness * scale * 0.5;
    let min_x = (x1.min(x2) - radius - 1.0).floor().max(0.0) as usize;
    let max_x = (x1.max(x2) + radius + 1.0).ceil().min(side as f32) as usize;
    let min_y = (y1.min(y2) - radius - 1.0).floor().max(0.0) as usize;
    let max_y = (y1.max(y2) + radius + 1.0).ceil().min(side as f32) as usize;
    for y in min_y..max_y {
        for x in min_x..max_x {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let t = if length2 > 0.0 {
                (((px - x1) * dx + (py - y1) * dy) / length2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let distance = (px - (x1 + t * dx)).hypot(py - (y1 + t * dy));
            let coverage = (radius + 0.5 - distance).clamp(0.0, 1.0);
            if coverage > 0.0 {
                blend_pixel(
                    &mut pixels[y * side + x],
                    color,
                    (f32::from(alpha) * coverage) as u8,
                );
            }
        }
    }
}

fn circle(
    pixels: &mut [u32],
    side: usize,
    scale: f32,
    center: [f32; 2],
    radius: f32,
    color: [u8; 3],
    alpha: u8,
) {
    let [cx, cy] = [center[0] * scale, center[1] * scale];
    let r = radius * scale;
    let x0 = (cx - r - 1.0).floor().max(0.0) as usize;
    let x1 = (cx + r + 1.0).ceil().min(side as f32) as usize;
    let y0 = (cy - r - 1.0).floor().max(0.0) as usize;
    let y1 = (cy + r + 1.0).ceil().min(side as f32) as usize;
    for y in y0..y1 {
        for x in x0..x1 {
            let distance = (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy);
            let coverage = (r + 0.5 - distance).clamp(0.0, 1.0);
            if coverage > 0.0 {
                blend_pixel(
                    &mut pixels[y * side + x],
                    color,
                    (f32::from(alpha) * coverage) as u8,
                );
            }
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
        let dst = (*target >> shift) & 0xff;
        src + dst * inv / 255
    };
    *target = ((source_alpha + dest_alpha * inv / 255) << 24)
        | (channel(16) << 16)
        | (channel(8) << 8)
        | channel(0);
}

unsafe extern "system" fn side_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match message {
            WM_SETCURSOR => {
                SetCursor(LoadCursorW(std::ptr::null_mut(), IDC_HAND));
                1
            }
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            WM_NCHITTEST => HTCLIENT as LRESULT,
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                EndPaint(hwnd, &ps);
                0
            }
            WM_CLOSE => {
                ShowWindow(hwnd, SW_HIDE);
                0
            }
            _ => DefWindowProcW(hwnd, message, w, l),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_layout_and_joined_corners() {
        for dpi in [96, 120, 144, 192] {
            let px = |n| panel::pixels(n, dpi);
            let bounds = RECT {
                left: -900,
                top: 50,
                right: -900 + px(192),
                bottom: 50 + px(288),
            };
            let [tools, launch, edit, file] = anchors(bounds, dpi);
            assert_eq!(tools.y - launch.y, px(44) + px(10));
            assert_eq!(edit.x + px(44), bounds.right - px(8));
            assert_eq!(file.y - edit.y, px(44));
            let size = px(44) as usize;
            let mut buf = vec![0; size * size];
            render_button(&mut buf, size, dpi, EDIT, 0., false, false);
            assert_eq!(buf[0], 0);
            assert_ne!(buf[size * size - size], 0);
            assert_ne!(buf[size / 6 * size + size / 6], 0);
        }
    }
    #[test]
    fn native_preview_once_per_hover() {
        unsafe {
            let class = windows_sys::w!("IrisTiny.TestOwner");
            win::register(class, Some(DefWindowProcW)).unwrap();
            let owner = win::popup(class, "Test", WS_EX_NOACTIVATE).unwrap();
            let mut sides = Sides::new(owner).unwrap();
            let tools = sides.buttons[0].hwnd;
            let mut msg = MSG::default();
            let mut preview =
                || PeekMessageW(&mut msg, owner, HOVER_PREVIEW, HOVER_PREVIEW, PM_REMOVE) != 0;
            sides.hover(tools);
            assert!(!preview());
            sides.buttons[0].light.start -= std::time::Duration::from_millis(66);
            sides.hover(tools);
            assert!(preview());
            sides.hover(tools);
            assert!(!preview());
            sides.hover(sides.buttons[1].hwnd);
            assert!(!sides.over_tools());
            assert!(PeekMessageW(&mut msg, owner, HOVER_LEAVE, HOVER_LEAVE, PM_REMOVE) != 0);
            drop(sides);
            DestroyWindow(owner);
        }
    }
}
