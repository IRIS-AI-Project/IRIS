use super::*;
use crate::{bloom::Bloom, panel::Bitmap};
use tiny_skia::{
    FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, PixmapMut, Stroke, Transform,
};
use windows_sys::Win32::Graphics::Gdi::{GdiFlush, MONITOR_DEFAULTTONEAREST, MonitorFromPoint};
#[path = "palette/art.rs"]
mod art;
use art::*;
#[path = "palette/child_icons.rs"]
mod child_icons;
use child_icons::child_icon;

const CLASS: windows_sys::core::PCWSTR = windows_sys::w!("IrisTiny.Radial");
const SECTOR_EDGE: f32 = 190.;
const FAN_INNER: f32 = 194.;
const FAN_OUTER: f32 = 304.;
const FAN_HIT_EDGE: f32 = 316.;
const PETAL_DELAY: f32 = 0.034;
#[path = "palette/layout.rs"]
mod layout;
use crate::bloom_menu::Menu;
use layout::{Item, Ring};
pub(super) const PROGRAMS: u32 = 2000;
pub(super) const VOICE: u32 = 2001;
pub(super) const MUTE: u32 = 2002;
const MIC_ON: u32 = 2006;
pub(super) const SOUND: u32 = 2007;
const SOUND_OFF: u32 = 2008;
#[path = "palette/media.rs"]
mod media;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct VoiceState {
    pub active: bool,
    pub mic_off: bool,
    pub sound_off: bool,
}
impl From<iris_ipc::IrisBloomState> for VoiceState {
    fn from(state: iris_ipc::IrisBloomState) -> Self {
        Self {
            active: state.native_voice_active,
            mic_off: state.muted,
            sound_off: state.sound_muted,
        }
    }
}
pub(super) const GREET: u32 = 2003;
pub(super) const BUD: u32 = 2004;
pub(super) fn action_title(cmd: u32) -> String {
    layout::title(cmd)
}
fn fan_slot(j: usize, items: &[Item]) -> (f32, f32) {
    // Voice occupies the full petal. Put optional actions on its flanks.
    if items.first().is_some_and(|item| item.1 == MUTE) {
        return ([0., 42., -42., 72.][j], 13.5);
    }
    fan(j, items.len())
}
fn fan(j: usize, count: usize) -> (f32, f32) {
    ((j as f32 - (count as f32 - 1.) * 0.5) * 30., 13.5)
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Hit {
    Result(u32),
    Core,
    Sector(u32),
    Child(u32, usize),
    Media(u32),
}

#[derive(Default, Clone, Copy)]
struct Spring {
    x: f32,
    v: f32,
}
impl Spring {
    fn step(&mut self, to: f32, dt: f32, speed: f32) -> bool {
        self.step_with_bounce(to, dt, speed, 0.72)
    }

    fn step_with_bounce(&mut self, to: f32, dt: f32, speed: f32, bounce: f32) -> bool {
        if self.x == to && self.v == 0. {
            return false;
        }
        // Exact solution of an underdamped spring, independent of frame rate.
        let t = dt * speed;
        let (sin, cos) = (bounce * t).sin_cos();
        let decay = (-t).exp();
        let a = self.x - to;
        let b = (self.v / speed + a) / bounce;
        let y = decay * (a * cos + b * sin);
        self.x = to + y;
        self.v = speed * (bounce * decay * (b * cos - a * sin) - y);
        if dt >= 0.22 || (y.abs() < 0.001 && self.v.abs() < 0.04) {
            self.x = to;
            self.v = 0.;
        }
        true
    }
}
#[derive(Default, Clone, Copy)]
struct Sector {
    reveal: Spring,
    fill: Spring,
    lift: Spring,
    dim: Spring,
}
struct Fan {
    page: u32,
    progress: f32,
    glow: [f32; 4],
}
fn ease_to(value: &mut f32, target: f32, dt: f32, speed: f32) -> bool {
    if *value == target {
        return false;
    }
    let remaining = (*value - target) * (-speed * dt).exp();
    *value = if remaining.abs() < 0.003 {
        target
    } else {
        target + remaining
    };
    true
}
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            WM_SETCURSOR => {
                SetCursor(LoadCursorW(null_mut(), IDC_HAND));
                1
            }
            WM_CLOSE => 0,
            _ => DefWindowProcW(hwnd, msg, w, l),
        }
    }
}
struct Answer {
    text: Mask,
    actions: Vec<(&'static str, u32)>,
}
impl Answer {
    fn angle(&self, j: usize) -> f32 {
        180. + (j as f32 - (self.actions.len() as f32 - 1.) * 0.5) * 39.
    }
}
pub struct Palette {
    answer: Option<Answer>,
    last_hot: Option<Hit>,
    hwnd: HWND,
    image: Option<Bitmap>,
    labels: Labels,
    face: Vec<u32>,
    pos: POINT,
    pub anchor: POINT,
    pub dpi: u32,
    scale: f32,
    pub visible: bool,
    pub closing: bool,
    last: Instant,
    open_time: f32,
    appear: Spring,
    sectors: [Sector; 6],
    page: Option<u32>,
    fans: Vec<Fan>,
    down: Option<Hit>,
    selected: bool,
    dirty: bool,
    pub menu: Menu,
    ring: Ring,
    pub voice: Option<VoiceState>,
    has_selection: Option<bool>,
}
impl Drop for Palette {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
}
impl Palette {
    pub fn new() -> io::Result<Self> {
        win::register(CLASS, Some(proc))?;
        let hwnd = win::popup(
            CLASS,
            "Iris",
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
        )?;
        Ok(Self {
            hwnd,
            image: None,
            answer: None,
            last_hot: None,
            labels: Labels::default(),
            face: Vec::new(),
            pos: POINT::default(),
            anchor: POINT::default(),
            dpi: 96,
            scale: 1.,
            visible: false,
            closing: false,
            last: Instant::now(),
            open_time: 0.,
            appear: Spring::default(),
            sectors: Default::default(),
            page: None,
            fans: vec![],
            down: None,
            selected: false,
            dirty: true,
            ring: layout::resolve(&Menu::default(), Some(false), None),
            menu: Menu::default(),
            voice: None,
            has_selection: None,
        })
    }
    pub fn configure(&mut self, voice: Option<VoiceState>) {
        self.menu = Menu::load().unwrap_or_default();
        self.voice = voice;
        self.ring = layout::resolve(&self.menu, None, voice);
        self.has_selection = None;
        self.labels.clear();
        self.page = None;
        self.fans.clear();
        self.answer = None;
        self.down = None;
    }
    pub fn context(&mut self, selected: bool) {
        if self.has_selection == Some(selected) || self.has_selection == Some(true) {
            return;
        }
        // The default ring may already be visible when a cold accessibility
        // provider finishes. Never turn a press on one command into a release
        // on its replacement, including a child at the same fan position.
        let changed = |page: u32| self.menu.sectors[page as usize].len() == 2;
        if matches!(self.down, Some(Hit::Sector(i) | Hit::Child(i, _)) if changed(i))
            || (matches!(self.down, Some(Hit::Media(_))) && self.page.is_some_and(changed))
        {
            self.down = None;
        }
        if self.page.is_some_and(changed) {
            self.page = None;
        }
        self.fans.retain(|fan| !changed(fan.page));
        self.has_selection = Some(selected);
        self.ring = layout::resolve(&self.menu, Some(selected), self.voice);
        self.dirty = true;
    }
    pub fn update_voice(&mut self, voice: Option<VoiceState>) {
        if self.voice == voice || self.closing {
            return;
        }
        let same_call = voice.is_some_and(|v| v.active) && self.voice.is_some_and(|v| v.active);
        self.voice = voice;
        self.ring = layout::resolve(&self.menu, self.has_selection, voice);
        self.dirty = true;
        if same_call {
            return;
        }
        // A microphone item may have appeared or disappeared under the pointer.
        self.down = None;
        self.page = None;
        self.fans.clear();
        self.dirty = true;
    }
    pub fn open(&mut self) -> io::Result<()> {
        if !self.visible {
            let cursor = win::cursor();
            let work = win::work_area(cursor);
            let mut dpi = 96;
            unsafe {
                let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
                let mut y = 96;
                if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut y) < 0 {
                    dpi = 96;
                }
            }
            let side = ((636. * dpi as f32 / 96.).round() as i32)
                .min(work.right - work.left)
                .min(work.bottom - work.top)
                .max(2)
                & !1;
            if self.image.as_ref().is_none_or(|b| b.size[0] != side) {
                self.image = Some(Bitmap::new([side; 2])?);
                self.labels.clear();
            }
            self.scale = side as f32 / 636.;
            self.dpi = dpi;
            self.pos = win::constrain(
                POINT {
                    x: cursor.x - side / 2,
                    y: cursor.y - side / 2,
                },
                [side; 2],
                work,
            );
            self.anchor = POINT {
                x: self.pos.x + side / 2,
                y: self.pos.y + side / 2,
            };
            self.last = Instant::now();
            self.open_time = 0.;
            self.appear = Spring::default();
            self.sectors = Default::default();
            self.fans.clear();
            self.page = None;
        }
        self.closing = false;
        self.visible = true;
        self.selected = false;
        self.dirty = true;
        Ok(())
    }
    pub fn answer(&mut self, feedback: &quick::Feedback) -> bool {
        if feedback.original.is_some() {
            return false;
        }
        let Some(text) = Mask::new(&feedback.text, 17., self.scale, 305., 3) else {
            return false;
        };
        let mut actions = vec![];
        for i in [1, 0] {
            let label = feedback.buttons[i];
            if !label.is_empty() {
                let cmd = if label == "Из буфера" {
                    quick::CLIPBOARD
                } else {
                    quick::REPLACE + i as u32
                };
                actions.push((label, cmd));
            }
        }
        self.selected = true;
        self.down = None;
        self.navigate(None);
        self.fans.clear();
        self.answer = Some(Answer { text, actions });
        true
    }
    pub fn close(&mut self, selected: bool) {
        if !self.closing {
            self.selected = selected;
        }
        self.closing = true;
        self.down = None;
    }
    pub fn hide(&mut self) {
        unsafe {
            ShowWindow(self.hwnd, SW_HIDE);
        }
        self.visible = false;
        self.answer = None;
        self.down = None;
    }
    fn hit(&self, p: POINT) -> Option<Hit> {
        let dx = (p.x - self.anchor.x) as f32 / self.scale;
        let dy = (p.y - self.anchor.y) as f32 / self.scale;
        let r = dx.hypot(dy);
        if r <= 34. {
            return Some(Hit::Core);
        }
        let angle = dx.atan2(-dy).to_degrees().rem_euclid(360.);
        let i = ((angle + 30.) / 60.) as u32 % 6;
        let delta = |a: f32| ((angle - a + 180.).rem_euclid(360.) - 180.).abs();
        if let Some(answer) = &self.answer
            && (193. ..=313.).contains(&r)
        {
            if delta(0.) <= 56. {
                return Some(Hit::Result(0));
            }
            for (j, &(_, cmd)) in answer.actions.iter().enumerate() {
                if delta(answer.angle(j)) < 18. {
                    return Some(Hit::Result(cmd));
                }
            }
        }
        if let Some(page) = self.page
            && (SECTOR_EDGE..=FAN_HIT_EDGE).contains(&r)
        {
            for j in 0..self.items(page).len() {
                let (offset, w) = fan_slot(j, self.items(page));
                if self.items(page)[j].1 == MUTE {
                    if let Some(cmd) = media::hit(page as f32 * 60. + offset, dx, dy) {
                        return Some(Hit::Media(cmd));
                    }
                    continue;
                }
                if delta(page as f32 * 60. + offset) <= w + 1. {
                    return Some(Hit::Child(page, j));
                }
            }
        }
        (r < SECTOR_EDGE && delta(i as f32 * 60.) <= 28.).then_some(Hit::Sector(i))
    }
    pub fn contains_cursor(&self) -> bool {
        self.visible && self.hit(win::cursor()).is_some()
    }
    fn items(&self, page: u32) -> &[Item] {
        &self.ring[page as usize].1
    }
    fn navigate(&mut self, page: Option<u32>) {
        let page = page.filter(|p| !self.items(*p).is_empty());
        self.page = page;
        if let Some(page) = page
            && !self.fans.iter().any(|f| f.page == page)
        {
            self.fans.push(Fan {
                page,
                progress: 0.,
                glow: Default::default(),
            });
        }
        self.dirty = true;
    }
    pub fn input(&mut self, msg: &MSG) -> Option<u32> {
        if !self.visible || self.closing || msg.hwnd != self.hwnd {
            return None;
        }
        let hit = self.hit(msg.pt);
        match msg.message {
            WM_LBUTTONDOWN => {
                self.down = hit;
                Some(0)
            }
            WM_LBUTTONUP => {
                if self.down.take() != hit {
                    return Some(0);
                }
                match hit? {
                    Hit::Core => Some(quick::ASK),
                    Hit::Media(cmd) | Hit::Result(cmd) => Some(cmd),
                    Hit::Sector(i) => Some(self.ring[i as usize].0.1),
                    Hit::Child(page, j) => Some(self.items(page)[j].1),
                }
            }
            WM_RBUTTONUP => Some(quick::RESET),
            _ => None,
        }
    }

    // The full-size hit surface stays in place even during the first frame.
    pub fn frame(&mut self, bloom: &mut Bloom, motion: bool) -> bool {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last).as_secs_f32();
        self.last = now;
        self.open_time += elapsed;
        let dt = if motion { elapsed } else { 1. };
        let cursor = win::cursor();
        if self.answer.is_none() && !self.closing && self.down.is_none() {
            let dx = (cursor.x - self.anchor.x) as f32 / self.scale;
            let dy = (cursor.y - self.anchor.y) as f32 / self.scale;
            let next = hover_page(self.page, dx, dy).filter(|p| !self.items(*p).is_empty());
            if next != self.page {
                self.navigate(next);
            }
        }
        let hot = self.hit(cursor);
        let target = self.page;
        if self.last_hot != hot
            && (self.answer.is_some()
                || matches!(self.last_hot, Some(Hit::Media(_)))
                || matches!(hot, Some(Hit::Media(_))))
        {
            self.dirty = true;
        }
        self.last_hot = hot;
        let mut dirty = std::mem::take(&mut self.dirty);
        dirty |= self.appear.step_with_bounce(
            if self.closing { 0. } else { 1. },
            dt,
            if self.closing { 29. } else { 20. },
            if self.closing { 0.72 } else { 1.02 },
        );
        if self.closing && self.appear.x <= 0.01 {
            self.hide();
            return false;
        }
        let open = self.appear.x.clamp(0., 1.05);
        for (i, s) in self.sectors.iter_mut().enumerate() {
            let active = target == Some(i as u32);
            let hovered = hot == Some(Hit::Sector(i as u32));
            let reveal_dt = if motion {
                (self.open_time - i as f32 * PETAL_DELAY).clamp(0., dt)
            } else {
                dt
            };
            if reveal_dt > 0. && !self.closing {
                dirty |= s.reveal.step_with_bounce(1., reveal_dt, 18., 1.55);
            }
            dirty |= s.fill.step(f32::from(active || hovered), dt, 23.);
            dirty |= s
                .lift
                .step_with_bounce(f32::from(active || hovered), dt, 20., 1.8);
            dirty |= s.dim.step(f32::from(target.is_some() && !active), dt, 24.);
        }
        for f in &mut self.fans {
            dirty |= ease_to(&mut f.progress, f32::from(Some(f.page) == target), dt, 20.);
            for (j, g) in f.glow.iter_mut().enumerate() {
                dirty |= ease_to(g, f32::from(hot == Some(Hit::Child(f.page, j))), dt, 24.);
            }
        }
        self.fans
            .retain(|f| Some(f.page) == self.page || f.progress > 0.);
        let sectors = &self.ring;

        let image = self.image.as_mut().unwrap();
        let side = image.size[0] as usize;
        let center = side as f32 * 0.5;
        let scale = self.scale;
        let zoom = scale * (0.16 + 0.84 * open);
        let alpha = open.clamp(0., 1.);
        if dirty {
            let mut canvas = PixmapMut::from_bytes(
                bytemuck::cast_slice_mut(image.pixels()),
                side as u32,
                side as u32,
            )
            .unwrap();
            canvas.fill(tiny_skia::Color::TRANSPARENT);
            // Zero-alpha pixels on layered Win32 windows pass input through.
            let fixed = transform(center, center, scale);
            let hit = PathBuilder::from_circle(0., 0., SECTOR_EDGE).unwrap();
            fill(&mut canvas, &hit, fixed, 0, 1. / 255.);
            if let Some(page) = self.page {
                for j in 0..sectors[page as usize].1.len() {
                    let (offset, w) = fan_slot(j, &sectors[page as usize].1);
                    if sectors[page as usize].1[j].1 == MUTE {
                        // Only the two curved halves capture the pointer.
                        continue;
                    }
                    fill(
                        &mut canvas,
                        &annulus_sector(
                            SECTOR_EDGE,
                            FAN_HIT_EDGE,
                            page as f32 * 60. + offset,
                            w + 1.,
                        ),
                        fixed,
                        0,
                        1. / 255.,
                    );
                }
            }
            for (i, s) in self.sectors.iter().enumerate() {
                let reveal = s.reveal.x.clamp(0., 1.14);
                if reveal <= 0. {
                    continue;
                }
                let a = i as f32 * 60.;
                let closing_scale = if self.closing { zoom } else { scale };
                let petal_zoom = closing_scale * (0.23 + 0.77 * reveal);
                let tr = transform(center, center, petal_zoom);
                let opacity = (2.6 * reveal).min(1.) * (1. - 0.14 * s.dim.x.clamp(0., 1.));
                let fraction = s.fill.x.clamp(0., 1.);
                let lift = s.lift.x * 10.;
                let outer = 178. + lift;
                fill(&mut canvas, &wedge(35., outer, a, 27.), tr, BASE, opacity);
                fill(
                    &mut canvas,
                    &wedge(35., 76. + (outer - 76.) * fraction, a, 27.),
                    tr,
                    CREAM,
                    opacity,
                );
                let (u, v) = polar((57. + 0.12 * lift) * petal_zoom, a);
                let icon_transform = transform(center + u, center + v, petal_zoom);
                let name = &sectors[i].0.0;
                layout::draw_icon(&mut canvas, sectors[i].0.2, icon_transform, BASE, opacity);
                let (u, v) = polar((126. + 0.65 * lift) * petal_zoom, a);
                let parts = if name.chars().count() > 11 {
                    name.split_once(' ')
                } else {
                    None
                };
                let mut draw = |line: &str, dy: f32| {
                    self.labels.draw(
                        &mut canvas,
                        line,
                        15.,
                        101,
                        scale,
                        petal_zoom,
                        center + u,
                        center + v + dy * petal_zoom,
                        None,
                        opacity,
                    )
                };
                if let Some((a, b)) = parts {
                    draw(a, -9.);
                    draw(b, 9.)
                } else {
                    draw(name, 0.)
                }
            }
            if let Some(answer) = &self.answer {
                // Keep the entire line on one shallow arc, with controls opposite it.
                fill(&mut canvas, &wedge(196., 266., 0., 56.), fixed, BASE, alpha);
                answer.text.curved(&mut canvas, scale, alpha);
                for (j, &(label, cmd)) in answer.actions.iter().enumerate() {
                    let a = answer.angle(j);
                    let hover = hot == Some(Hit::Result(cmd));
                    let (bg, fg) = if hover { (CREAM, BASE) } else { (BASE, CREAM) };
                    fill(&mut canvas, &wedge(196., 266., a, 18.), fixed, bg, alpha);
                    let (u, v) = polar(231. * scale, a);
                    self.labels.draw(
                        &mut canvas,
                        label,
                        16.,
                        101,
                        scale,
                        scale,
                        center + u,
                        center + v,
                        Some(fg),
                        alpha,
                    );
                }
            }
            let current_fan = self.fans.iter().find(|f| Some(f.page) == target);
            for f in self
                .fans
                .iter()
                .filter(|f| Some(f.page) != target)
                .chain(current_fan)
            {
                let t = f.progress;
                let fan_zoom = if self.closing { zoom } else { scale };
                let tr = transform(center, center, fan_zoom);
                for (j, Item(label, command, symbol)) in
                    sectors[f.page as usize].1.iter().enumerate()
                {
                    let (offset, w) = fan_slot(j, &sectors[f.page as usize].1);
                    let a = f.page as f32 * 60. + offset;
                    if *command == MUTE {
                        if let Some(voice) = self.voice {
                            media::draw(&mut canvas, center, fan_zoom, a, voice, hot, alpha * t);
                        }
                        continue;
                    }
                    let hover = f.glow[j];
                    let lift = 4. * hover - 17. * (1. - t);
                    let inner = FAN_INNER + lift;
                    let outer = FAN_OUTER + lift;
                    let opacity = alpha * t;
                    let bg = mix(BASE, CREAM, hover);
                    let fg = if (bg & 255) >= 119 { BASE } else { 0xf2f0ed };
                    fill(&mut canvas, &wedge(inner, outer, a, w), tr, bg, opacity);
                    let (u, v) = polar((inner + outer) * 0.5 * fan_zoom, a);
                    let content_opacity = opacity;
                    let content_zoom = fan_zoom;
                    let x = center + u;
                    let y = center + v;
                    if content_opacity <= 0.05 {
                        continue;
                    }
                    let lines = if label.chars().count() > 10 {
                        label.split_once(' ')
                    } else {
                        None
                    };
                    let icon_y = if lines.is_some() { -21. } else { -15. };
                    let label_width = if a.to_radians().sin().abs() > 0.9 {
                        104
                    } else {
                        108
                    };
                    layout::draw_icon(
                        &mut canvas,
                        *symbol,
                        transform(x, y + icon_y * content_zoom, content_zoom),
                        fg,
                        content_opacity,
                    );
                    let mut draw_line = |label: &str, offset| {
                        self.labels.draw(
                            &mut canvas,
                            label,
                            18.,
                            label_width,
                            scale,
                            content_zoom,
                            x,
                            y + offset * content_zoom,
                            Some(fg),
                            content_opacity,
                        );
                    };
                    if let Some((first, second)) = lines {
                        draw_line(first, 4.);
                        draw_line(second, 23.);
                    } else {
                        draw_line(label, 12.);
                    }
                }
            }
        }
        let gaze = match hot {
            Some(Hit::Sector(i)) => Some(i as f32 * 60.),
            Some(Hit::Child(p, j)) => Some(p as f32 * 60. + fan_slot(j, &sectors[p as usize].1).0),
            Some(Hit::Result(cmd)) => Some(if cmd == 0 { 0. } else { 180. }),
            Some(Hit::Media(_)) => Some(
                ((cursor.x - self.anchor.x) as f32)
                    .atan2((self.anchor.y - cursor.y) as f32)
                    .to_degrees(),
            ),
            Some(Hit::Core) => None,
            None => target.map(|i| i as f32 * 60.),
        }
        .map_or([0., 0.], |a| {
            let (x, y) = polar(1., a);
            [x, y]
        });
        let size = ((36. * scale).ceil() as usize * 2).min(side);
        self.face.resize(size * size, 0);
        let pressed =
            self.down == Some(Hit::Core) && unsafe { GetAsyncKeyState(VK_LBUTTON as i32) < 0 };
        bloom.menu_frame(
            size,
            29. * scale * (0.76 + 0.24 * open),
            elapsed,
            gaze,
            hot == Some(Hit::Core),
            pressed,
            self.selected,
            self.closing.then_some(open),
            &mut self.face,
            motion,
        );
        let start = (side - size) / 2;
        let pixels = image.pixels();
        for (y, row) in self.face.chunks_exact(size).enumerate() {
            let offset = (start + y) * side + start;
            for (x, &color) in row.iter().enumerate() {
                let dx = x as f32 + 0.5 - size as f32 * 0.5;
                let dy = y as f32 + 0.5 - size as f32 * 0.5;
                if dx * dx + dy * dy < (34.5 * scale).powi(2) {
                    pixels[offset + x] = if color == 0 { 0x01000000 } else { color };
                }
            }
        }
        let opacity = if self.closing {
            (255. * (open * 4.).min(1.)) as u8
        } else {
            255
        };
        image.present(self.hwnd, self.pos, opacity);
        if unsafe { IsWindowVisible(self.hwnd) } == 0 {
            unsafe {
                ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
        true
    }
}

// Keep the chosen fan while moving sideways across its four options.
fn hover_page(current: Option<u32>, dx: f32, dy: f32) -> Option<u32> {
    let r = dx.hypot(dy);
    if r < 116. || r > 330. {
        return None;
    }
    if r >= SECTOR_EDGE && current.is_some() {
        return current;
    }
    if r < 137. {
        return current;
    }
    let angle = dx.atan2(-dy).to_degrees().rem_euclid(360.);
    let sector = ((angle + 30.) / 60.) as u32 % 6;
    if ((angle + 30.) % 60. - 30.).abs() > 28. {
        current
    } else {
        Some(sector)
    }
}

#[test]
fn centered_fan() {
    for count in 1..=4 {
        for j in 0..count {
            assert_eq!(fan(j, count).0, -fan(count - 1 - j, count).0);
        }
    }
}
#[test]
fn late_selection_updates_the_ring_without_retargeting_a_click() {
    let mut menu = Palette::new().unwrap();
    menu.context(false);
    assert_eq!(menu.ring[1].0.1, panel::EDITOR);
    menu.navigate(Some(1));
    menu.down = Some(Hit::Child(1, 0));
    menu.context(true);
    assert_eq!(menu.ring[1].0.1, quick::NATURAL);
    assert!(menu.down.is_none() && menu.page.is_none() && menu.fans.is_empty());
    menu.context(false);
    assert_eq!(menu.ring[1].0.1, quick::NATURAL);
}

#[test]
fn native_radial_clicks() {
    let mut menu = Palette::new().unwrap();
    menu.visible = true;
    for scale in [1., 1.25, 1.5, 2.] {
        menu.scale = scale;
        let click = |menu: &mut Palette, r: f32, a: f32, cmd: u32| {
            let (x, y) = polar(r * scale, a);
            let mut msg = MSG {
                hwnd: menu.hwnd,
                pt: POINT {
                    x: x.round() as i32,
                    y: y.round() as i32,
                },
                message: WM_LBUTTONDOWN,
                ..Default::default()
            };
            assert_eq!(menu.input(&msg), Some(0));
            msg.message = WM_LBUTTONUP;
            assert_eq!(menu.input(&msg), Some(cmd));
        };
        click(&mut menu, 0., 0., quick::ASK);
        for (i, (Item(_, action, _), children)) in menu.ring.clone().iter().enumerate() {
            let angle = i as f32 * 60.;
            menu.navigate(Some(i as u32));
            click(&mut menu, 126., angle, *action);
            for (j, Item(_, cmd, _)) in children.iter().enumerate() {
                click(&mut menu, 250., angle + fan_slot(j, children).0, *cmd);
            }
        }
    }
}

#[test]
fn live_controls_stay_visible_after_confirmation_and_do_not_end_the_call() {
    let mut menu = Palette::new().unwrap();
    menu.visible = true;
    menu.scale = 1.;
    let state = VoiceState {
        active: true,
        ..Default::default()
    };
    menu.update_voice(Some(state));
    menu.navigate(Some(3));
    for (x, cmd) in [(-30, MUTE), (30, SOUND)] {
        let mut msg = MSG {
            hwnd: menu.hwnd,
            pt: POINT { x, y: 234 },
            message: WM_LBUTTONDOWN,
            ..Default::default()
        };
        assert_eq!(menu.input(&msg), Some(0));
        msg.message = WM_LBUTTONUP;
        assert_eq!(menu.input(&msg), Some(cmd));
        menu.update_voice(Some(VoiceState {
            mic_off: true,
            sound_off: cmd == SOUND,
            ..state
        }));
        assert_eq!(menu.page, Some(3));
        assert_eq!(menu.ring[3].0.1, VOICE);
    }
    menu.update_voice(Some(VoiceState::default()));
    assert_eq!(menu.page, None);
    assert!(menu.items(3).is_empty());
}

#[test]
fn media_controls_render_distinct_states_offscreen() {
    let mut menu = Palette::new().unwrap();
    let mut bloom = Bloom::new(
        std::env::temp_dir().join("iris-test-no-adaptation.json"),
        false,
        false,
    );
    menu.image = Some(Bitmap::new([636; 2]).unwrap());
    menu.visible = true;
    menu.pos = POINT {
        x: -31000,
        y: -31000,
    };
    menu.anchor = menu.pos;
    menu.context(true);
    menu.open_time = 1.;
    bloom.menu_open();
    let mut previous = None;
    for (mic_off, sound_off) in [(false, false), (true, false), (true, true)] {
        menu.update_voice(Some(VoiceState {
            active: true,
            mic_off,
            sound_off,
        }));
        menu.navigate(Some(3));
        menu.down = Some(Hit::Sector(3));
        assert!(menu.frame(&mut bloom, false));
        let pixels = menu.image.as_mut().unwrap().pixels();
        let tile = |x: usize| pixels[552 * 636 + x - 20];
        let current = (tile(288), tile(348));
        assert!(current.0 >> 24 > 245 && current.1 >> 24 > 245);
        if let Some((left, right)) = previous {
            assert_eq!(current.0 == left, sound_off);
            assert_eq!(current.1 == right, !sound_off);
        }
        previous = Some(current);
        if let Ok(folder) = std::env::var("BLOOM_TEST_RENDER_DIR") {
            std::fs::write(
                std::path::Path::new(&folder).join(format!("media-{mic_off}-{sound_off}.bgra")),
                bytemuck::cast_slice(pixels),
            )
            .unwrap();
        }
    }
    menu.hide();
}
