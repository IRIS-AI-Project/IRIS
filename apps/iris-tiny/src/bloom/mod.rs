mod awareness;
pub mod clock;
mod cursor;
mod dialogue;
mod edges;
mod environment;
mod habits;
mod life;
mod meter;
mod music;
mod platform;
mod render;
mod roam;
pub(crate) mod test_panel;
mod turns;
mod window_events;

use crate::{panel::Bitmap, win};
use life::{Input, Life};
use platform::{Contact, Perch, footprint, work_fits};
use render::Renderer;
use std::{
    cell::Cell,
    io,
    ops::{Add, Mul, Sub},
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::*,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

#[derive(Default, Copy, Clone, Debug)]
struct V(f32, f32, f32);
impl Add for V {
    type Output = Self;
    fn add(self, b: Self) -> Self {
        Self(self.0 + b.0, self.1 + b.1, self.2 + b.2)
    }
}
impl Sub for V {
    type Output = Self;
    fn sub(self, b: Self) -> Self {
        Self(self.0 - b.0, self.1 - b.1, self.2 - b.2)
    }
}
impl Mul<f32> for V {
    type Output = Self;
    fn mul(self, b: f32) -> Self {
        Self(self.0 * b, self.1 * b, self.2 * b)
    }
}
impl V {
    fn dot(self, b: Self) -> f32 {
        self.0 * b.0 + self.1 * b.1 + self.2 * b.2
    }
    fn cross(self, b: Self) -> Self {
        Self(
            self.1 * b.2 - self.2 * b.1,
            self.2 * b.0 - self.0 * b.2,
            self.0 * b.1 - self.1 * b.0,
        )
    }
    fn len(self) -> f32 {
        self.dot(self).sqrt()
    }
    fn unit(self) -> Self {
        self * (1. / self.len().max(0.000001))
    }
    fn limit(self, max: f32) -> Self {
        if self.dot(self) > max * max {
            self.unit() * max
        } else {
            self
        }
    }
    fn rotate(self, (s, c): (f32, f32)) -> Self {
        Self(self.0 * c - self.1 * s, self.1 * c + self.0 * s, self.2)
    }
    fn yaw(self, (s, c): (f32, f32)) -> Self {
        Self(self.0 * c + self.2 * s, self.1, self.2 * c - self.0 * s)
    }
    fn point(self) -> POINT {
        POINT {
            x: self.0.round() as i32,
            y: self.1.round() as i32,
        }
    }
}
impl From<POINT> for V {
    fn from(p: POINT) -> Self {
        Self(p.x as f32, p.y as f32, 0.)
    }
}

const CLASS: windows_sys::core::PCWSTR = windows_sys::w!("IrisTiny.Bloom");
// Windows can send these directly to the procedure without a queued MSG.
thread_local! {
    static SYSTEM_MESSAGES: Cell<[Option<WPARAM>; 2]> = const { Cell::new([None; 2]) };
}
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_POWERBROADCAST | WM_WTSSESSION_CHANGE => {
            SYSTEM_MESSAGES.with(|pending| {
                let mut messages = pending.get();
                if msg == WM_WTSSESSION_CHANGE {
                    if matches!(w as u32, WTS_SESSION_LOCK | WTS_SESSION_UNLOCK) {
                        messages[0] = Some(w);
                    }
                } else if matches!(w as u32, PBT_APMPOWERSTATUSCHANGE | PBT_APMRESUMEAUTOMATIC) {
                    messages[1] = Some(w);
                }
                pending.set(messages);
            });
            1
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_CLOSE => 0,
        _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
}
struct Scene {
    bitmap: Bitmap,
    life: Life,
    renderer: Renderer,
    last: Instant,
    test: Option<(TestPose, f32)>,
    last_frame_sig: Option<([i32; 19], [[i32; 8]; 2])>,
}
enum TestPose {
    Curious,
    Shy,
    Rest(f32),
    Busy,
    Listen,
    Speak,
    Playful,
    Joy,
    Worried,
    Serious,
    Tired,
    Affection,
    Savor,
    Look(Option<(life::Look, f32)>),
}
impl Scene {
    fn new(size: i32) -> io::Result<Self> {
        Ok(Self {
            bitmap: Bitmap::new([size, size])?,
            life: Life::new(),
            renderer: Renderer::new(),
            last: Instant::now(),
            test: None,
            last_frame_sig: None,
        })
    }
    fn elapsed(&mut self) -> f32 {
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f32();
        self.last = now;
        dt.clamp(0.001, 0.16)
    }
    fn paint(
        &mut self,
        hwnd: HWND,
        center: V,
        radius: f32,
        dt: f32,
        mut input: Input,
        surface: Option<i32>,
    ) {
        if let Some((action, remaining)) = &mut self.test {
            *remaining -= dt;
            input.rest = 0.;
            match *action {
                TestPose::Look(ref mut pending) => {
                    input.ambient_rest = 0.;
                    input.huddle = false;
                    input.inspect_target = None;
                    input.iris = Default::default();
                    input.busy = false;
                    input.dance = Default::default();
                    if let Some((look, side)) = *pending
                        && self.life.prepare_look_preview()
                    {
                        self.life.start_look(look, side);
                        *pending = None;
                        *remaining = 1.3;
                    }
                }
                TestPose::Curious => {
                    input.near = 0.9;
                    input.motion = 0.34;
                    input.gaze = V(0.82, -0.28, 0.);
                    input.gesture.thought = 0.45;
                    input.gesture.stretch = 0.24;
                }
                TestPose::Shy => {
                    input.grip.get_or_insert(V(0.57, -0.31, 0.));
                }
                TestPose::Rest(rest) => input.rest = rest,
                TestPose::Busy => input.busy = true,
                TestPose::Listen => {
                    input.iris.phase = iris_ipc::IrisBloomPhase::Listening;
                    input.iris.user_speaking = true;
                }
                TestPose::Speak => {
                    input.iris.phase = iris_ipc::IrisBloomPhase::Speaking;
                    let t = 4. - *remaining;
                    input.voice = (0.32 + 0.41 * (t * 13.).sin() + 0.27 * (t * 19.).sin()).max(0.);
                }
                TestPose::Playful => {
                    input.iris.playful = 0.95;
                    input.iris.joy = 0.72;
                }
                TestPose::Joy => input.iris.joy = 0.95,
                TestPose::Worried => input.iris.worried = 0.95,
                TestPose::Serious => input.iris.serious = 0.95,
                TestPose::Tired => input.iris.tired = 0.95,
                TestPose::Affection => {
                    input.iris.tender = 0.92;
                    input.iris.joy = 0.56;
                }
                TestPose::Savor => {
                    let phase = (3. - *remaining) / 3.;
                    let ease = (phase * std::f32::consts::PI).sin().max(0.);
                    input.dance.ease = ease;
                    input.dance.delight = ease * 0.58;
                    input.dance.roll = (phase * std::f32::consts::TAU).sin() * 0.19 * ease;
                }
            }
            if *remaining <= 0. {
                self.test = None;
            }
        }
        self.life.update(dt, input);
        let size = self.bitmap.size[0];
        let pt = center.point();
        let on_ground = !input.airborne && input.grip.is_none();
        let clearance = surface.map_or(f32::INFINITY, |y| (y as f32 - center.1.round()) / radius);
        let q = |v: f32| (v * 2048.0).round() as i32;
        let sig = [
            pt.x,
            pt.y,
            q(radius),
            i32::from(on_ground),
            if clearance.is_finite() {
                q(clearance)
            } else {
                i32::MAX
            },
            q(self.life.turn),
            q(self.life.angle),
            q(self.life.pitch),
            q(self.life.height),
            q(self.life.core_squash),
            q(self.life.core_roll),
            q(self.life.bud_amount),
            q(self.life.core_offset.2),
            q(self.life.cradle),
            q(self.life.sleep_cover),
            q(self.life.blush),
            q(self.life.opening[0] + self.life.opening[2] + self.life.opening[5]),
            q(self.life.fold[0] + self.life.fold[3] + self.life.fold[5]),
            q(self.life.core_offset.0
                + self.life.core_offset.1
                + self.life.tint.0
                + self.life.heart),
        ];
        let sig = (sig, self.life.eyes.map(|eye| eye.signature()));
        if self.last_frame_sig == Some(sig) {
            return;
        }
        self.last_frame_sig = Some(sig);
        self.renderer.draw(
            &self.life,
            size as usize,
            radius,
            self.bitmap.pixels(),
            on_ground,
            clearance,
        );
        let half = size as f32 * 0.5;
        self.bitmap
            .present(hwnd, (center - V(half, half, 0.)).point(), 255);
    }
}
const R: f32 = 72.;
const GRAVITY: f32 = 2450.;
struct Drag {
    grip: V,
    last: V,
    time: Instant,
    caught_angle: f32,
    held_for: f32,
}
struct Desktop {
    hwnd: HWND,
    scene: Scene,
    center: V,
    velocity: V,
    drag: Option<Drag>,
    toss: turns::Toss,
    support: Option<Perch>,
    windows: window_events::Windows,
    surface: Option<i32>,
    grounded: bool,
    dirty: bool,
    roam: roam::Roam,
    dance: music::Dance,
    dance_scale: f32,
    music_airborne: bool,
    fullscreen: Option<(Instant, bool)>,
    environment: environment::Environment,
    awareness: awareness::Awareness,
}
impl Drop for Desktop {
    fn drop(&mut self) {
        self.environment.detach_session();
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
}
impl Desktop {
    fn new(saved: Option<[i32; 2]>) -> io::Result<Self> {
        win::register(CLASS, Some(proc))?;
        let scene = Scene::new(252)?;
        let work = win::work_area(win::cursor());
        let [x, y] = saved.unwrap_or([work.right - 160, work.bottom - 184]);
        let p = POINT { x, y };
        let a = win::work_area(p);
        let center = V(
            (x as f32).clamp(
                a.left as f32 + R,
                (a.right as f32 - R).max(a.left as f32 + R),
            ),
            (y as f32).clamp(
                a.top as f32 + R,
                (a.bottom as f32 - R).max(a.top as f32 + R),
            ),
            0.,
        );
        let hwnd = win::popup(
            CLASS,
            "Bloom",
            WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
        )?;
        SYSTEM_MESSAGES.with(|pending| pending.set([None; 2]));
        Ok(Self {
            hwnd,
            scene,
            center,
            velocity: V::default(),
            drag: None,
            toss: Default::default(),
            support: None,
            windows: window_events::Windows::new(),
            surface: None,
            grounded: false,
            dirty: false,
            roam: Default::default(),
            dance: Default::default(),
            dance_scale: 1.,
            music_airborne: false,
            fullscreen: None,
            environment: environment::Environment::new(hwnd),
            awareness: awareness::Awareness::default(),
        })
    }
    fn grab(&mut self, returning_angle: f32) {
        let caught_angle = turns::caught_angle(self.toss.angle() + returning_angle);
        self.toss = Default::default();
        self.music_airborne = false;
        self.roam = Default::default();
        let cursor = V::from(win::cursor());
        self.drag = Some(Drag {
            grip: cursor - self.center,
            last: cursor,
            time: Instant::now(),
            caught_angle,
            held_for: 0.,
        });
        self.velocity = V::default();
        self.support = None;
        self.grounded = false;
        self.dirty = true;
        self.scene.life.wake();
        self.scene.last = Instant::now();
        unsafe {
            SetCapture(self.hwnd);
        }
    }
    fn drag_to(&mut self, p: POINT) {
        let Some(d) = self.drag.as_mut() else { return };
        let now = Instant::now();
        let dt = now.duration_since(d.time).as_secs_f32().max(0.001);
        let cursor = V::from(p);
        let weight = 1. - (-dt * 23.).exp();
        self.velocity =
            self.velocity * (1. - weight) + (cursor - d.last).limit(2400. * dt) * (weight / dt);
        self.center = cursor - d.grip;
        d.last = cursor;
        d.time = now;
    }
    fn release(&mut self, thrown: bool) {
        if let Some(d) = self.drag.take() {
            self.velocity = self.velocity * (-d.time.elapsed().as_secs_f32() * 24.).exp();
            if thrown {
                self.toss = turns::Toss::from_release(self.velocity);
            }
            if unsafe { GetCapture() } == self.hwnd {
                unsafe {
                    ReleaseCapture();
                }
            }
        }
    }
    fn can_perch(&self, hwnd: HWND, center: V, contact_width: f32) -> bool {
        let body = footprint(center, 7.);
        self.windows
            .exposed(hwnd, center.point().x, (R * contact_width) as i32)
            .is_some()
            && self.windows.clear_above(hwnd, body)
            && work_fits(body)
    }

    fn landing(
        &self,
        from: V,
        to: V,
        frame_start: f32,
        frame_end: f32,
        refreshed: bool,
        released: HWND,
    ) -> Option<(window_events::Platform, f32, f32)> {
        let start = from.1 + R;
        let end = to.1 + R;
        self.windows
            .platforms()
            .filter_map(|platform| {
                let r = platform.rect;
                if platform.hwnd == released
                    || from.0.min(to.0) > r.right as f32
                    || from.0.max(to.0) < r.left as f32
                {
                    return None;
                }
                let top = r.top as f32;
                let travel = (r.top - platform.previous.top) as f32;
                let travel = if refreshed && platform.interval > 0. && travel.abs() < 2.45 * R {
                    travel
                } else {
                    0.
                };
                let relative_start = start - (top - travel * (1. - frame_start));
                let relative_end = end - (top - travel * (1. - frame_end));
                if relative_start > 0.1 || relative_end < 0. || relative_end <= relative_start {
                    return None;
                }
                let t = (-relative_start / (relative_end - relative_start)).clamp(0., 1.);
                let x = from.0 + (to.0 - from.0) * t;
                let at = V(x, top - R, 0.);
                // Leave room above the ledge and support the central part of the bud.
                self.can_perch(platform.hwnd, at, 0.60)
                    .then_some((platform, x, t))
            })
            .min_by(|a, b| a.2.total_cmp(&b.2))
    }

    fn advance(&mut self, dt: f32, mut input: Input, refreshed: bool) -> Input {
        if self.drag.is_some()
            && (unsafe { GetCapture() } != self.hwnd
                || unsafe { GetAsyncKeyState(VK_LBUTTON as i32) } >= 0)
        {
            self.release(unsafe { GetCapture() } == self.hwnd);
        }
        if input.reduced {
            self.toss = Default::default();
        }
        if let Some(d) = &mut self.drag {
            d.held_for += dt;
            let t = (d.held_for / 0.19).min(1.);
            input.spin = d.caught_angle * (1. - t).powi(2) * (1. + 2. * t);
            let floor = win::work_area(d.last.point()).bottom;
            self.surface = Some(floor);
            self.center.1 = self.center.1.min(floor as f32 - 0.84 * R);
            input.grip = Some(d.grip * (1. / R));
            input.velocity = self.velocity * ((-24. * d.time.elapsed().as_secs_f32()).exp() / R);
        } else {
            let now = Instant::now();
            let before = self.center;
            let mut released = std::ptr::null_mut();
            if let Some(mut perch) = self.support.take() {
                let contact = self
                    .windows
                    .platform(perch.hwnd)
                    .map(|rect| (rect, perch.follow(before, rect, now, dt)));
                match contact {
                    Some((
                        bounds,
                        Contact::Hold {
                            center,
                            acceleration,
                        },
                    )) if (!refreshed && (center - before).len() == 0.)
                        || self.can_perch(perch.hwnd, center, 0.57) =>
                    {
                        self.surface = Some((center.1 + R).round() as i32);
                        self.center = center;
                        self.velocity = V::default();
                        input.acceleration = acceleration * (1. / R);
                        let left = center.0 - bounds.left as f32;
                        let right = bounds.right as f32 - center.0;
                        let bias = |distance: f32| (1. - distance / (1.13 * R)).max(0.);
                        input.balance = (-acceleration.0 / 3000.
                            + 0.43 * (bias(left) - bias(right)))
                        .clamp(-1., 1.);
                        self.support = Some(perch);
                    }
                    Some((_, Contact::Release { center, velocity })) => {
                        released = perch.hwnd;
                        self.center = center;
                        self.velocity = velocity;
                        self.grounded = false;
                    }
                    _ => {
                        released = perch.hwnd;
                        self.velocity = perch.carry();
                        self.grounded = false;
                    }
                }
            }

            if self.support.is_none() {
                let mut area = win::work_area(self.center.point());
                self.surface = Some(area.bottom);
                if self.center.1 < area.bottom as f32 - R - 0.5 {
                    self.grounded = false;
                }
                let steps = (dt * 100.).ceil() as usize;
                let h = dt / steps as f32;
                for step in 0..steps {
                    let from = self.center;
                    self.center = self.center + self.velocity * h;
                    if !self.grounded {
                        self.center.1 += 0.5 * GRAVITY * h * h;
                        self.velocity.1 += GRAVITY * h;
                    }
                    let clamped = self.center.0.clamp(
                        area.left as f32 + R,
                        (area.right as f32 - R).max(area.left as f32 + R),
                    );
                    if clamped != self.center.0 {
                        if work_fits(footprint(self.center, 0.)) {
                            area = win::work_area(self.center.point());
                            self.surface = Some(area.bottom);
                        } else {
                            input.impact.0 = (self.velocity.0 / 1100.).clamp(-1., 1.);
                            self.velocity.0 *= -0.49;
                            self.center.0 = clamped;
                        }
                    }
                    if self.center.1 < area.top as f32 + R {
                        input.impact.1 = (self.velocity.1 / 1100.).clamp(-1., 0.);
                        self.center.1 = area.top as f32 + R;
                        self.velocity.1 = self.velocity.1.abs() * 0.32;
                    }
                    let floor = area.bottom as f32 - R;
                    if !self.grounded
                        && let Some((platform, x, t)) = self.landing(
                            from,
                            self.center,
                            step as f32 / steps as f32,
                            (step + 1) as f32 / steps as f32,
                            refreshed,
                            released,
                        )
                        && from.1 + (self.center.1 - from.1) * t <= floor + 0.1
                    {
                        let top = platform.rect.top;
                        let surface_v = if refreshed
                            && platform.interval > 0.012
                            && platform.interval <= 0.15
                        {
                            (top - platform.previous.top) as f32 / platform.interval
                        } else {
                            0.
                        };
                        input.impact.1 = ((self.velocity.1 - surface_v) / 1050.).clamp(0.13, 1.);
                        self.center = V(x, top as f32 - R, 0.);
                        self.surface = Some(top);
                        self.toss = Default::default();
                        self.velocity = V::default();
                        self.grounded = true;
                        self.support = Some(Perch::new(platform.hwnd, platform.rect, now));
                        break;
                    }
                    if self.center.1 >= floor {
                        self.center.1 = floor;
                        if self.velocity.1 > 90. {
                            input.impact.1 = input.impact.1.max((self.velocity.1 / 1050.).min(1.));
                        }
                        if self.velocity.1 > 430. && !input.reduced && !self.roam.flying {
                            self.velocity.1 *= -0.29;
                        } else {
                            self.velocity.1 = 0.;
                            self.grounded = true;
                        }
                    }
                    if self.grounded
                        && let Some(side) = self.toss.floor_step(h, &mut self.velocity.0)
                    {
                        self.scene.life.finish_roll(side);
                    }
                }
                // Compress reaching petals against an exposed ledge just
                // before the center crosses the plane of contact.
                if !self.grounded
                    && self.velocity.1 > 0.
                    && let Some((platform, _, _)) = self.landing(
                        self.center,
                        self.center + V(0., R * 0.65, 0.),
                        1.,
                        1.,
                        false,
                        released,
                    )
                {
                    self.surface = Some(
                        self.surface
                            .map_or(platform.rect.top, |y| y.min(platform.rect.top)),
                    );
                }
                if self.roam.flying {
                    if self.grounded {
                        self.velocity = V::default();
                        self.roam.flying = false;
                        self.scene.life.settle();
                    }
                }
            }
            input.velocity = self.velocity * (1. / R);
            input.spin = self.toss.angle();
        }
        input.airborne = !self.grounded && self.drag.is_none();
        input.velocity = input.velocity.limit(7.);
        input
    }
}

pub struct Bloom {
    memory: habits::Memory,
    desktop: Option<Desktop>,
    menu: Option<MenuScene>,
    menu_active: bool,
    menu_selected: bool,
    menu_turn: turns::MenuTurn,
    returning: Option<Instant>,
    handoff: Option<Instant>,
    meter: Option<meter::Meter>,
    music: music::Listener,
    music_enabled: bool,
    speech_tail_until: Option<Instant>,
    rest: f32,
}
struct MenuScene {
    life: Life,
    renderer: Renderer,
}
impl Bloom {
    pub(crate) fn show_test_panel(&self, owner: HWND) -> io::Result<()> {
        test_panel::show(owner)
    }

    pub(crate) fn test_action(&mut self, action: usize) {
        let Some(desktop) = &mut self.desktop else {
            return;
        };
        let scene = &mut desktop.scene;
        scene.test = None;
        scene.life.end_preview();
        if let Some(look) = test_panel::look_for(action) {
            scene.test = Some((TestPose::Look(Some(look)), 4.));
            return;
        }
        match action {
            0 | 1 => {}
            3 => scene.test = Some((TestPose::Curious, 1.1)),
            4 => scene.life.answer(),
            5 => scene.life.wake(),
            6 => scene.test = Some((TestPose::Shy, 3.)),
            7 => scene.test = Some((TestPose::Rest(0.48), 6.)),
            8 => scene.life.curl_bud(8.),
            9 => {
                scene.life.wake();
                scene.test = Some((TestPose::Rest(0.), 3.));
            }
            10 => scene.life.preview_heart(),
            11 => scene.test = Some((TestPose::Busy, 4.)),
            12 if desktop.grounded && desktop.drag.is_none() => {
                desktop.support = None;
                desktop.center.1 -= R * 0.7;
                desktop.velocity = V(0., -80., 0.);
                desktop.grounded = false;
            }
            13 => scene.test = Some((TestPose::Rest(1.), 8.)),
            14 => scene.test = Some((TestPose::Listen, 4.)),
            15 => scene.test = Some((TestPose::Speak, 4.)),
            16 => scene.test = Some((TestPose::Playful, 3.)),
            17 => scene.test = Some((TestPose::Joy, 3.)),
            18 => scene.test = Some((TestPose::Affection, 3.)),
            19 => scene.test = Some((TestPose::Worried, 3.)),
            20 => scene.test = Some((TestPose::Serious, 3.)),
            21 => scene.test = Some((TestPose::Tired, 3.)),
            22 => scene.test = Some((TestPose::Savor, 3.)),
            _ => {}
        }
    }

    pub fn new(path: std::path::PathBuf, enabled: bool, music_enabled: bool) -> Self {
        Self {
            memory: habits::Memory::new(path, enabled),
            desktop: None,
            menu: None,
            menu_active: false,
            menu_selected: false,
            menu_turn: Default::default(),
            returning: None,
            handoff: None,
            meter: None,
            music: Default::default(),
            music_enabled,
            speech_tail_until: None,
            rest: 0.,
        }
    }
    pub fn set_music(&mut self, enabled: bool) {
        self.music_enabled = enabled;
        if !enabled {
            self.music.stop();
        }
    }

    /// Play a short, reversible bud pose on the desktop.
    pub fn curl_bud(&mut self, seconds: f32) {
        if let Some(d) = &mut self.desktop {
            d.scene.life.curl_bud(seconds);
        }
    }

    /// Respond warmly to an explicit user interaction.
    pub fn greet(&mut self) {
        if let Some(d) = &mut self.desktop {
            d.scene.life.preview_heart();
        }
    }
    pub fn set_adaptation(&mut self, enabled: bool) -> io::Result<()> {
        self.memory.enable(enabled)?;
        if let Some(d) = &mut self.desktop {
            d.roam.reconsider();
        }
        Ok(())
    }
    pub fn reset_habits(&mut self) -> io::Result<()> {
        self.memory.reset()?;
        if let Some(d) = &mut self.desktop {
            d.roam.reconsider();
        }
        Ok(())
    }
    pub fn desktop(&mut self, show: bool, position: Option<[i32; 2]>) -> io::Result<()> {
        if show && self.desktop.is_none() {
            self.desktop = Some(Desktop::new(position)?);
            self.menu = None;
            if self.menu_active {
                if let Some(d) = &self.desktop {
                    unsafe {
                        ShowWindow(d.hwnd, SW_HIDE);
                    }
                }
            }
        }
        if !show {
            self.music.stop();
            self.memory.clear_session();
            self.desktop = None;
            if self.menu_active {
                self.menu.get_or_insert_with(|| MenuScene {
                    life: Life::new(),
                    renderer: Renderer::new(),
                });
            }
        }
        Ok(())
    }
    /// Move the existing scene into the menu. The desktop scene remains owned
    /// here, so its pose and physics survive the handoff.
    pub fn menu_open(&mut self) {
        if self.menu_active {
            return;
        }
        self.menu_active = true;
        self.menu_selected = false;
        self.returning = None;
        self.music.stop();
        self.meter = None;
        if let Some(d) = &mut self.desktop {
            d.release(false);
            d.toss = Default::default();
            d.roam.suspend();
            d.awareness.clear_reaction();
            d.dance = Default::default();
            self.handoff = Some(Instant::now());
        } else {
            self.menu.get_or_insert_with(|| MenuScene {
                life: Life::new(),
                renderer: Renderer::new(),
            });
        }
    }
    /// Call after the menu's closing transition has finished.
    pub fn menu_close(&mut self) {
        if !self.menu_active {
            return;
        }
        self.menu_active = false;
        self.handoff = None;
        self.menu_selected = false;
        if let Some(d) = &mut self.desktop {
            d.scene.last = Instant::now();
            d.scene.last_frame_sig = None;
            self.returning = Some(Instant::now());
        } else {
            self.menu_turn = Default::default();
        }
    }
    /// Draw a transparent, premultiplied BGRA square into the caller's buffer.
    /// Gaze uses screen coordinates, with each axis in the range -1 to 1.
    pub fn menu_frame(
        &mut self,
        size: usize,
        radius: f32,
        dt: f32,
        gaze: [f32; 2],
        hover: bool,
        pressed: bool,
        selected: bool,
        closing: Option<f32>,
        pixels: &mut [u32],
        motion: bool,
    ) {
        if !self.menu_active || size == 0 || pixels.len() < size * size {
            return;
        }
        // The sectors already accept input while the desktop body contracts.
        // Swap the visible surface before drawing the first central frame.
        if let Some(start) = self.handoff
            && let Some(d) = &mut self.desktop
        {
            let t = start.elapsed().as_secs_f32() / 0.032;
            if motion && t < 1. && !pressed && !selected {
                let scene = &mut d.scene;
                let side = scene.bitmap.size[0] as usize;
                let radius = R * (0.94 - 0.32 * t);
                scene.renderer.draw(
                    &scene.life,
                    side,
                    radius,
                    scene.bitmap.pixels(),
                    d.grounded,
                    d.surface
                        .map_or(f32::INFINITY, |y| (y as f32 - d.center.1.round()) / radius),
                );
                let half = side as f32 * 0.5;
                scene.bitmap.present(
                    d.hwnd,
                    (d.center - V(half, half, 0.)).point(),
                    (255. * (1. - t * t)) as u8,
                );
                pixels.fill(0);
                return;
            }
            unsafe {
                ShowWindow(d.hwnd, SW_HIDE);
            }
            self.handoff = None;
        }
        if selected && !self.menu_selected {
            if let Some(d) = &mut self.desktop {
                d.scene.life.answer();
            } else if let Some(scene) = &mut self.menu {
                scene.life.answer();
            }
        }
        self.menu_selected = selected;
        // Continue the reverse turn on the desktop after the palette hides.
        // With no desktop body the shrinking palette is the entire exit.
        let spin = if let Some(scale) = closing
            && self.desktop.is_none()
        {
            self.menu_turn.close_in_place(scale, motion)
        } else {
            self.menu_turn.step(dt.min(0.05), closing.is_none(), motion)
        };
        let input = Input {
            menu: true,
            spin,
            traits: self.memory.traits(),
            gaze: V(gaze[0], gaze[1], 0.).limit(1.),
            near: if hover { 1. } else { 0. },
            motion: if hover { 0.4 } else { 0. },
            explore: if hover { 0.3 } else { 0. },
            crouch: if pressed { 1. } else { 0. },
            reduced: !motion,
            initiative: 0.,
            ..Default::default()
        };
        let (life, renderer) = if let Some(d) = &mut self.desktop {
            (&mut d.scene.life, &mut d.scene.renderer)
        } else if let Some(scene) = &mut self.menu {
            (&mut scene.life, &mut scene.renderer)
        } else {
            return;
        };
        life.update(dt.clamp(0.001, 0.05), input);
        renderer.draw(life, size, radius.max(0.), pixels, false, f32::INFINITY);
    }
    pub fn rest(&mut self, level: f32) {
        self.rest = level;
        if let Some(d) = &mut self.desktop {
            d.awareness.clear_reaction();
            if level == 0. {
                d.scene.life.wake();
            }
        }
    }
    pub fn input(&mut self, msg: &MSG) -> bool {
        if self.menu_active {
            return false;
        }
        let Some(d) = self.desktop.as_mut().filter(|d| msg.hwnd == d.hwnd) else {
            return false;
        };
        match msg.message {
            WM_LBUTTONDOWN => {
                self.rest = 0.;
                self.memory.grab(d);
                d.grab(self.menu_turn.angle());
                self.menu_turn = Default::default();
                self.returning = None;
            }
            WM_MOUSEMOVE if d.drag.is_some() => d.drag_to(msg.pt),
            WM_LBUTTONUP => {
                d.drag_to(msg.pt);
                d.release(true);
            }
            _ => return false,
        }
        true
    }
    pub fn owns(&self, hwnd: HWND) -> bool {
        self.desktop.as_ref().is_some_and(|d| d.hwnd == hwnd)
    }
    pub fn desktop_anchor(&self) -> Option<(POINT, f32, u32)> {
        if self.menu_active {
            return None;
        }
        let d = self.desktop.as_ref()?;
        if unsafe { IsWindowVisible(d.hwnd) } == 0 {
            return None;
        }
        let dpi = unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForWindow(d.hwnd) }.max(96);
        Some((d.center.point(), R, dpi))
    }
    pub fn tick(
        &mut self,
        motion: bool,
        listen: bool,
        busy: bool,
        autonomy: crate::config::Autonomy,
        iris_state: Option<&iris_ipc::IrisBloomState>,
    ) -> (u32, Option<[i32; 2]>) {
        let mut delay = 0;
        let mut save = None;
        if self.menu_active {
            return (0, None);
        }
        if !motion {
            self.returning = None;
        }
        if self.desktop.is_none() {
            self.meter = None;
            return (0, None);
        }
        if let Some(d) = &mut self.desktop {
            let now = Instant::now();
            let messages = SYSTEM_MESSAGES.with(|pending| pending.replace([None; 2]));
            for (msg, wparam) in [WM_WTSSESSION_CHANGE, WM_POWERBROADCAST]
                .into_iter()
                .zip(messages)
            {
                if let Some(wparam) = wparam
                    && let Some(event) = d.environment.handle_message(msg, wparam)
                {
                    d.awareness.event(now, event);
                }
            }
            for event in d.environment.poll(now).into_iter().flatten() {
                d.awareness.event(now, event);
            }
            if d.fullscreen
                .is_none_or(|(last, _)| now.duration_since(last).as_millis() >= 350)
            {
                d.fullscreen = Some((now, edges::fullscreen_at(d.center.point())));
            }
            if d.awareness.locked()
                || (d.drag.is_none() && d.fullscreen.is_some_and(|(_, fullscreen)| fullscreen))
            {
                self.music.stop();
                self.meter = None;
                d.release(false);
                d.toss = Default::default();
                self.menu_turn = Default::default();
                self.returning = None;
                d.roam.suspend();
                d.dance = Default::default();
                d.awareness.clear_reaction();
                if unsafe { IsWindowVisible(d.hwnd) } != 0 {
                    unsafe { ShowWindow(d.hwnd, SW_HIDE) };
                }
                d.scene.last = now;
                return (if d.awareness.locked() { 500 } else { 350 }, None);
            }
        }
        use iris_ipc::IrisBloomPhase as Phase;
        let iris = dialogue::Cue::from_state(iris_state);
        let iris_speaking = iris.phase == Phase::Speaking;
        let iris_sleeping = iris.phase == Phase::Sleeping;
        let engaged = busy || iris.engaged();
        let music_suppressed =
            engaged || self.speech_tail_until.is_some_and(|t| Instant::now() < t);
        if iris_speaking {
            self.speech_tail_until = Some(Instant::now() + std::time::Duration::from_millis(600));
        }
        let music = if self.music_enabled
            && motion
            && self.rest == 0.
            && !music_suppressed
            && !iris_sleeping
            && self
                .desktop
                .as_ref()
                .is_some_and(|d| !d.awareness.resting())
        {
            self.music.poll()
        } else {
            self.music.stop();
            Default::default()
        };
        let voice = if iris_speaking {
            self.meter = None;
            let rms = iris_state.map_or(0., |s| s.speech_energy);
            (rms * 5.5).clamp(0., 1.)
        } else if listen {
            self.meter.get_or_insert_with(meter::Meter::new).peak()
        } else {
            self.meter = None;
            0.
        };
        let input = Input {
            traits: self.memory.traits(),
            initiative: match autonomy {
                crate::config::Autonomy::Off => 0.,
                crate::config::Autonomy::Calm => 0.62,
                crate::config::Autonomy::Normal => 0.87,
                crate::config::Autonomy::Active => 1.,
            },
            busy: busy || iris.phase == Phase::Processing,
            iris,
            voice,
            reduced: !motion,
            rest: if engaged || voice > 0.15 {
                0.
            } else if iris_sleeping {
                self.rest.max(0.95)
            } else {
                self.rest
            },
            ..Default::default()
        };
        if let Some(d) = &mut self.desktop {
            let dt = d.scene.elapsed();
            let refreshed = d.windows.update();
            let now = Instant::now();
            d.awareness
                .sample(now, d.center.point(), d.windows.foreground());
            let was_flying = d.roam.flying;
            let mut frame = d.advance(dt, input, refreshed);
            if self.menu_turn.active() {
                frame.spin = self.menu_turn.step(dt, false, motion);
            }
            d.awareness
                .context(now, &mut frame, d.environment.battery_low());
            d.music_airborne &= !d.grounded;
            let turning = self.menu_turn.active() || d.toss.active();
            let music_allowed = motion
                && !turning
                && !engaged
                && !iris_sleeping
                && voice < 0.08
                && self.rest == 0.
                && frame.ambient_rest == 0.
                && !frame.returning_user
                && !d.roam.flying
                && (!d.roam.acting() || d.dance.active())
                && (d.grounded || d.music_airborne)
                && d.drag.is_none()
                && d.scene.test.is_none();
            if music_allowed
                && music.beat.is_some_and(|b| {
                    b.confidence > 0.55
                        && now.saturating_duration_since(b.at).as_secs_f32() < b.period + 0.15
                })
            {
                d.scene.life.hear_rhythm();
            }
            let can_dance = music_allowed && d.scene.life.awake_for_music();
            let stable_floor = can_dance
                && !frame.low_battery
                && frame.work_load < 0.62
                && !frame.ambient_reaction
                && !d.roam.cursor_nearby()
                && d.support.is_none()
                && (d.music_airborne || d.velocity.len() < 1.);
            let (pose, jump) = d.dance.update(
                now,
                dt,
                if can_dance { music } else { Default::default() },
                &mut d.scene.life,
                stable_floor,
                frame.traits,
            );
            if !turning {
                d.consider(dt, autonomy, &mut frame, &self.memory);
            }
            let interaction = frame.inspect_target.is_some() || d.roam.cursor_nearby();
            let balance = frame
                .balance
                .abs()
                .max(frame.acceleration.len() / 26.)
                .min(1.);
            let restraint = 1. - 0.50 * frame.work_load.max(balance);
            let restraint = if engaged || d.drag.is_some() {
                0.
            } else if interaction || frame.low_battery {
                restraint * 0.57
            } else {
                restraint
            };
            let rate = if engaged || d.drag.is_some() { 14. } else { 6. };
            d.dance_scale += (restraint - d.dance_scale) * (1. - (-dt * rate).exp());
            frame.dance = pose.scaled(d.dance_scale);
            let can_react = motion
                && !turning
                && autonomy != crate::config::Autonomy::Off
                && !engaged
                && !iris_sleeping
                && voice < 0.08
                && self.rest == 0.
                && frame.ambient_rest == 0.
                && !frame.airborne
                && d.drag.is_none()
                && frame.impact.len() < 0.15
                && balance < 0.35
                && !interaction
                && !d.roam.acting()
                && d.scene.test.is_none()
                && d.scene.life.awake_for_music();
            d.awareness
                .express(now, dt, can_react, &mut frame, &mut d.scene.life);
            if can_dance && !interaction && !d.awareness.reacting() {
                d.music_jump(jump, &mut frame);
            }
            if d.roam.flying
                && let Some(origin) = d.roam.last_place
            {
                // Ease the compression out as the body lifts off its perch.
                frame.lift = ((d.center.1 - origin.1).abs() / (R * 0.36)).min(1.);
            } else {
                frame.lift = 1.;
            }
            let radius = if let Some(start) = self.returning.filter(|_| motion) {
                let t = (start.elapsed().as_secs_f32() / 0.16).min(1.);
                if t >= 1. {
                    self.returning = None;
                }
                R * (0.78 + 0.22 * (1. - (1. - t).powi(3)))
            } else {
                R
            };
            d.scene
                .paint(d.hwnd, d.center, radius, dt, frame, d.surface);
            if unsafe { IsWindowVisible(d.hwnd) } == 0 {
                unsafe {
                    ShowWindow(d.hwnd, SW_SHOWNOACTIVATE);
                }
            }
            if was_flying && d.grounded {
                self.memory.hop();
            }
            self.memory
                .observe(d, dt, frame.working, d.awareness.away());
            let moving = d.drag.is_some()
                || d.toss.active()
                || self.menu_turn.active()
                || d.scene.test.is_some()
                || !d.grounded
                || d.support.as_ref().is_some_and(|p| p.moving())
                || d.velocity.len() > 1.
                || self.returning.is_some();
            delay = if moving || d.dance.active() || d.roam.acting() {
                16
            } else {
                let cap = if d.support.is_some() || listen || engaged || d.roam.cursor_nearby() {
                    32
                } else {
                    125
                };
                d.scene.life.interval(motion).min(cap)
            };
            if !moving && d.dirty {
                let p = d.center.point();
                save = Some([p.x, p.y]);
                d.dirty = false;
            }
        }
        (delay, save)
    }
}
