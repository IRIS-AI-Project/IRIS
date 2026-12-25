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
type Item = (&'static str, u32);
pub(super) const PROGRAMS: u32 = 2000;
pub(super) const VOICE: u32 = 2001;
pub(super) const MUTE: u32 = 2002;
pub(super) const GREET: u32 = 2003;
pub(super) const BUD: u32 = 2004;
const COMMANDS: [(Item, [Item; 4]); 6] = [
    (("Открыть Iris", super::panel::OPEN_IRIS), [("", 0); 4]),
    (("Программы", PROGRAMS), [("", 0); 4]),
    (("Разговор", VOICE), [("", 0); 4]),
    (("Микрофон", MUTE), [("", 0); 4]),
    (
        ("Bloom", GREET),
        [
            ("Привет", GREET),
            ("Бутон", BUD),
            ("Отдых", super::LIE),
            ("Встать", super::STAND),
        ],
    ),
    (
        ("Редактор", super::panel::EDITOR),
        [
            ("Файлы", super::panel::FILES),
            ("Часы", super::CLOCK),
            ("Календарь", super::CALENDAR),
            ("Память", super::MEMORY),
        ],
    ),
];
fn layer_items(commands: bool, page: u32) -> &'static [Item] {
    let items = if commands {
        &COMMANDS[page as usize].1
    } else {
        &SECTORS[page as usize].1
    };
    if commands && items[0].0.is_empty() {
        &[]
    } else {
        items
    }
}
const SECTORS: [(Item, [Item; 4]); 6] = {
    use quick::*;
    [
        (
            ("Перевести", TRANSLATE),
            [
                ("Русский", TO_RU),
                ("Английский", TO_EN),
                ("Разговорно", CASUAL),
                ("Другой язык", LANGUAGE),
            ],
        ),
        (
            ("Переписать", NATURAL),
            [
                ("Короче", SHORTEN),
                ("Проще", SIMPLIFY),
                ("Деловой", FORMAL),
                ("Дружелюбно", FRIENDLY),
            ],
        ),
        (
            ("Суть", SUMMARY),
            [
                ("Одной фразой", ONE_LINE),
                ("По пунктам", BULLETS),
                ("Что сделать", TASKS),
                ("Важное", IMPORTANT),
            ],
        ),
        (
            ("Объяснить", EXPLAIN),
            [
                ("На примере", EXAMPLE),
                ("Подробнее", DETAIL),
                ("По шагам", STEPS),
                ("Проверить", REVIEW),
            ],
        ),
        (
            ("Ответить", REPLY),
            [
                ("Кратко", BRIEF),
                ("Дружелюбно", REPLY_FRIENDLY),
                ("Официально", POLITE),
                ("Отказать", DECLINE),
            ],
        ),
        (
            ("Исправить", FIRST),
            [
                ("Опечатки", SPELLING),
                ("Пунктуация", GRAMMAR),
                ("Раскладка", LAYOUT),
                ("Очистить", CLEAN),
            ],
        ),
    ]
};
pub(super) fn action_title(cmd: u32) -> String {
    for ((title, action), children) in SECTORS {
        if action == cmd {
            return title.into();
        }
        if let Some((label, _)) = children.iter().find(|(_, id)| *id == cmd) {
            return format!("{title} · {label}");
        }
    }
    "Введите текст".into()
}
#[cfg(test)]
fn items(page: u32) -> &'static [Item] {
    &SECTORS[page as usize].1
}
fn fan(j: usize) -> (f32, f32) {
    ((j as f32 - 1.5) * 30., 13.5)
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Hit {
    Layer,
    Result(u32),
    Core,
    Sector(u32),
    Child(u32, usize),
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
    commands: bool,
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
            commands: false,
        })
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
            self.commands = false;
        }
        self.closing = false;
        self.visible = true;
        self.selected = false;
        self.dirty = true;
        Ok(())
    }
    pub fn answer(&mut self, feedback: &quick::Feedback) -> bool {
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
        if self.answer.is_none() && (150. ..=310.).contains(&dx) && (-310. ..=-267.).contains(&dy) {
            return Some(Hit::Layer);
        }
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
                let (offset, w) = fan(j);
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
    fn sectors(&self) -> &'static [(Item, [Item; 4]); 6] {
        if self.commands { &COMMANDS } else { &SECTORS }
    }
    fn items(&self, page: u32) -> &'static [Item] {
        layer_items(self.commands, page)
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
                    Hit::Layer => {
                        self.commands = !self.commands;
                        self.page = None;
                        self.fans.clear();
                        self.dirty = true;
                        Some(0)
                    }
                    Hit::Core => Some(if self.commands { panel::OPEN_IRIS } else { quick::ASK }),
                    Hit::Result(cmd) => Some(cmd),
                    Hit::Sector(i) => Some(self.sectors()[i as usize].0.1),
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
        if self.answer.is_none()
            && !self.closing
            && self.down.is_none()
            && self.hit(cursor) != Some(Hit::Layer)
        {
            let dx = (cursor.x - self.anchor.x) as f32 / self.scale;
            let dy = (cursor.y - self.anchor.y) as f32 / self.scale;
            let next = hover_page(self.page, dx, dy).filter(|p| !self.items(*p).is_empty());
            if next != self.page {
                self.navigate(next);
            }
        }
        let hot = self.hit(cursor);
        let target = self.page;
        if self.answer.is_some() && self.last_hot != hot {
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
        let sectors = self.sectors();
        let commands = self.commands;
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
                for j in 0..layer_items(commands, page).len() {
                    let (offset, w) = fan(j);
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
                if commands {
                    child_icon(&mut canvas, sectors[i].0.1, icon_transform, BASE, opacity);
                } else {
                    icon(&mut canvas, i, icon_transform, opacity);
                }
                let (u, v) = polar((126. + 0.65 * lift) * petal_zoom, a);
                self.labels.draw(
                    &mut canvas,
                    sectors[i].0.0,
                    15.,
                    101,
                    scale,
                    petal_zoom,
                    center + u,
                    center + v,
                    None,
                    opacity,
                );
            }
            if self.answer.is_none() {
                let tr = transform(center + 230. * scale, center - 288. * scale, scale);
                let mut box_path = PathBuilder::new();
                box_path.push_rect(tiny_skia::Rect::from_xywh(-78., -20., 156., 40.).unwrap());
                if let Some(path) = box_path.finish() {
                    fill(&mut canvas, &path, tr, BASE, 1.);
                }
                self.labels.draw(
                    &mut canvas,
                    if self.commands {
                        "Текст"
                    } else {
                        "Команды"
                    },
                    17.,
                    140,
                    scale,
                    scale,
                    center + 230. * scale,
                    center - 288. * scale,
                    Some(CREAM),
                    1.,
                );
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
                for (j, &(label, cmd)) in layer_items(commands, f.page).iter().enumerate() {
                    let (offset, w) = fan(j);
                    let a = f.page as f32 * 60. + offset;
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
                    let lines = match cmd {
                        quick::ONE_LINE => Some(("Одной", "фразой")),
                        _ => None,
                    };
                    let icon_y = if lines.is_some() { -21. } else { -15. };
                    let label_width = if a.to_radians().sin().abs() > 0.9 {
                        104
                    } else {
                        108
                    };
                    child_icon(
                        &mut canvas,
                        cmd,
                        transform(x, y + icon_y * content_zoom, content_zoom),
                        fg,
                        content_opacity,
                    );
                    let mut draw_line = |label, offset| {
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
            Some(Hit::Child(p, j)) => Some(p as f32 * 60. + fan(j).0),
            Some(Hit::Result(cmd)) => Some(if cmd == 0 { 0. } else { 180. }),
            Some(Hit::Core) => None,
            Some(Hit::Layer) => None,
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
fn radial_routes() {
    use quick::*;
    for (i, cmd) in [TRANSLATE, NATURAL, SUMMARY, EXPLAIN, REPLY, FIRST]
        .into_iter()
        .enumerate()
    {
        assert_eq!(SECTORS[i].0.1, cmd);
        let (x, y) = polar(170., i as f32 * 60.);
        let page = hover_page(None, x, y);
        assert_eq!(page, Some(i as u32));
        for (j, (_, child)) in items(i as u32).iter().enumerate() {
            assert!(is_action(*child));
            let (x, y) = polar(250., i as f32 * 60. + fan(j).0);
            assert_eq!(hover_page(page, x, y), page);
        }
        assert_eq!(hover_page(page, 0., 0.), None);
    }
}

#[test]
fn command_layer_routes_without_text_actions() {
    let mut menu = Palette::new().unwrap();
    menu.visible = true;
    let mut msg = MSG {
        hwnd: menu.hwnd,
        pt: POINT { x: 230, y: -288 },
        message: WM_LBUTTONDOWN,
        ..Default::default()
    };
    assert_eq!(menu.input(&msg), Some(0));
    msg.message = WM_LBUTTONUP;
    assert_eq!(menu.input(&msg), Some(0));
    assert!(menu.commands);
    msg.pt = menu.anchor;
    msg.message = WM_LBUTTONDOWN;
    assert_eq!(menu.input(&msg), Some(0));
    msg.message = WM_LBUTTONUP;
    let core_command = menu.input(&msg).unwrap();
    assert_eq!(core_command, super::panel::OPEN_IRIS);
    assert!(!quick::is_action(core_command));
    for (i, ((_, cmd), _)) in COMMANDS.iter().enumerate() {
        assert!(!quick::is_action(*cmd));
        let (x, y) = polar(126., i as f32 * 60.);
        msg.pt = POINT {
            x: x.round() as i32,
            y: y.round() as i32,
        };
        msg.message = WM_LBUTTONDOWN;
        assert_eq!(menu.input(&msg), Some(0));
        msg.message = WM_LBUTTONUP;
        assert_eq!(menu.input(&msg), Some(*cmd));
    }
    assert!(menu.items(0).is_empty());
    assert_eq!(menu.items(4)[1].1, BUD);
    assert_eq!(menu.items(5)[0].1, super::panel::FILES);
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
        for (i, ((_, action), children)) in SECTORS.iter().enumerate() {
            let angle = i as f32 * 60.;
            menu.navigate(Some(i as u32));
            click(&mut menu, 126., angle, *action);
            for (j, (_, cmd)) in children.iter().enumerate() {
                click(&mut menu, 250., angle + fan(j).0, *cmd);
            }
        }
    }
}
