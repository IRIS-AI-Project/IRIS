//! Occasional decisions on the current ledge. Flight uses the existing
//! desktop integrator, so a moving or disappearing window is still physical.
use super::{
    Desktop, GRAVITY, Input, R, V,
    cursor::{Cursor, Response},
    edges,
    life::Life,
    platform::{footprint, work_fits},
    win,
};
use crate::config::Autonomy;
use std::{ptr::null_mut, time::Instant};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::ClientToScreen,
    UI::WindowsAndMessaging::{GUITHREADINFO, GetGUIThreadInfo},
};

#[derive(Default)]
pub(super) struct Roam {
    wait: f32,
    action: Option<Action>,
    cursor: Cursor,
    cursor_wait: f32,
    pet_wait: f32,
    last_idle: Option<Idle>,
    pub last_place: Option<V>,
    pub flying: bool,
    mode: Option<Autonomy>,
    deferred: bool,
    transfer_wait: f32,
    return_wait: f32,
    previous_perch: Option<HWND>,
    focus: HWND,
    considered_focus: bool,
}
enum Action {
    Jump(Plan),
    Pose(Pose),
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(super) enum Idle {
    Petal,
    Stretch,
    Shift,
    Edge,
    Observe,
}

#[derive(Clone, Copy)]
enum Activity {
    Idle(Idle),
    Cursor(Response),
}

struct Pose {
    activity: Activity,
    gaze: V,
    side: f32,
    elapsed: f32,
    duration: f32,
    strength: f32,
    wobble: f32,
}

impl Pose {
    fn new(activity: Activity, gaze: V, life: &mut Life) -> Self {
        let duration = match activity {
            Activity::Cursor(Response::Flinch) => 0.63,
            Activity::Cursor(Response::Follow) => 0.89,
            Activity::Cursor(Response::Reach) => 1.26,
            Activity::Cursor(Response::Watch) => 1.8,
            Activity::Cursor(Response::Pet) => 1.32,
            Activity::Idle(Idle::Observe) => 2.45,
            Activity::Idle(_) => 1.72,
        };
        let side = if gaze.0.abs() > 0.05 {
            gaze.0.signum()
        } else if life.rand() < 0.5 {
            -1.
        } else {
            1.
        };
        Self {
            activity,
            gaze,
            side,
            elapsed: 0.,
            duration: duration * (0.79 + life.rand() * 0.68),
            strength: 0.72 + life.rand() * 0.28,
            wobble: if life.rand() < 0.18 { 0.13 } else { 0.038 },
        }
    }

    fn apply(&mut self, dt: f32, cursor: &Cursor, input: &mut Input) -> bool {
        self.elapsed += dt;
        if self.elapsed >= self.duration {
            return false;
        }
        let phase = self.elapsed / self.duration;
        let ease = |x: f32| {
            let x = x.clamp(0., 1.);
            x * x * (3. - 2. * x)
        };
        let amount = self.strength * ease(phase * 5.) * ease((1. - phase) * 3.8);
        let side = self.side;
        let g = &mut input.gesture;
        let target = match self.activity {
            Activity::Cursor(response) => {
                if cursor.nearby() && matches!(response, Response::Watch | Response::Reach) {
                    self.gaze = cursor.gaze;
                }
                match response {
                    Response::Flinch => {
                        g.lean = -side * amount * 0.32;
                        input.crouch = amount * 0.35;
                    }
                    Response::Reach if cursor.nearby() => {
                        let reach = amount * ease((phase - 0.17) * 3.5);
                        g.lean = side * reach * 0.19;
                        g.petal = side * reach * 0.91;
                    }
                    Response::Pet => {
                        // Follow the stroke, then nestle into the hand.
                        let settle = ease((phase - 0.22) * 3.6);
                        g.relief = amount * (0.55 + 0.45 * settle);
                        g.lean = side * amount * (0.20 - 0.11 * settle);
                        g.petal = side * amount * (1. - settle) * 0.45;
                        input.crouch = amount * settle * 0.11;
                    }
                    _ => {}
                }
                self.gaze
            }
            Activity::Idle(Idle::Petal) => {
                g.petal = side * amount * ease((phase - 0.13) * 4.);
                g.thought = amount * 0.62;
                V(side * 0.66, -0.51 + 0.69 * phase, 0.)
            }
            Activity::Idle(Idle::Stretch) => {
                g.stretch = amount * 0.89;
                g.lean = side * amount * 0.14;
                input.crouch = 0.21 * ease(phase * 12.) * ease((0.23 - phase) * 9.);
                V(-side * 0.26, -0.62, 0.)
            }
            Activity::Idle(Idle::Shift) => {
                let rocking = (phase * std::f32::consts::TAU).sin();
                g.lean = side * amount * (0.20 + 0.18 * rocking);
                input.crouch = amount * 0.25;
                V(side * 0.39, 0.38, 0.)
            }
            Activity::Idle(Idle::Edge) => {
                // Look first, then shift weight. The counter-lean keeps the
                // center on the same live support even when a jump is declined.
                let look_down = ease((phase - 0.15) * 3.8);
                let settle = ease((phase - 0.63) * 4.);
                g.lean = side
                    * amount
                    * (0.20 * look_down - 0.35 * settle
                        + self.wobble * (phase * 21.).sin() * look_down);
                g.thought = amount * 0.68;
                input.crouch = amount * look_down * 0.23;
                V(side * 0.64, look_down * 0.92, 0.)
            }
            Activity::Idle(Idle::Observe) => {
                g.thought = amount * 0.45;
                self.gaze
            }
        };
        input.inspect_target = Some(target * (0.45 + 0.55 * amount));
        true
    }
}
#[derive(Clone, Copy)]
struct Plan {
    origin: V,
    route: Route,
    duration: f32,
    elapsed: f32,
    reconsider: bool,
    focus: HWND,
}

#[derive(Clone, Copy)]
struct Route {
    goal: V,
    target: Option<HWND>,
    velocity: V,
    flight: f32,
}

impl Route {
    fn new(origin: V, goal: V, target: Option<HWND>, apex: f32) -> Self {
        let up = (2. * GRAVITY * apex).sqrt();
        let down = (2. * GRAVITY * (apex + goal.1 - origin.1)).max(0.).sqrt();
        let flight = (up + down) / GRAVITY;
        Self {
            goal,
            target,
            velocity: V((goal.0 - origin.0) / flight, -up, 0.),
            flight,
        }
    }

    fn at(self, origin: V, t: f32) -> V {
        origin + self.velocity * t + V(0., 0.5 * GRAVITY * t * t, 0.)
    }
}

impl Roam {
    pub(super) fn idle_style(&self) -> Option<(Idle, f32)> {
        match &self.action {
            Some(Action::Pose(Pose {
                activity: Activity::Idle(kind),
                elapsed,
                duration,
                ..
            })) => Some((*kind, (*elapsed / *duration).clamp(0., 1.))),
            _ => None,
        }
    }

    pub fn reconsider(&mut self) {
        self.suspend();
        self.mode = None;
    }
    pub fn suspend(&mut self) {
        self.action = None;
        self.cursor = Cursor::default();
        self.cursor_wait = self.cursor_wait.max(1.2);
    }
    pub fn acting(&self) -> bool {
        self.action.is_some()
    }
    pub fn cursor_nearby(&self) -> bool {
        self.cursor.nearby()
    }
    fn idle_pose(&mut self, kind: Idle, gaze: V, life: &mut Life) {
        self.last_idle = Some(kind);
        self.action = Some(Action::Pose(Pose::new(Activity::Idle(kind), gaze, life)));
    }
}
impl Desktop {
    pub(super) fn music_jump(&mut self, strength: f32, input: &mut Input) {
        if strength <= 0. || !self.grounded || self.support.is_some() {
            return;
        }
        let apex = 3. + 5. * strength;
        let route = Route::new(self.center, self.center, None, apex);
        if self.room(route) {
            self.velocity = route.velocity;
            self.grounded = false;
            self.music_airborne = true;
            input.airborne = true;
            input.velocity = self.velocity * (1. / R);
        }
    }

    fn ledge(&self) -> Option<HWND> {
        self.support.as_ref().map(|perch| perch.hwnd)
    }

    fn edge_proximity(&self, area: RECT, support: Option<HWND>, x: f32) -> (f32, f32) {
        let bounds = support
            .and_then(|hwnd| self.windows.platform(hwnd))
            .unwrap_or(area);
        let left = x - bounds.left.max(area.left) as f32;
        let right = bounds.right.min(area.right) as f32 - x;
        (if left < right { -1. } else { 1. }, left.min(right))
    }

    fn safe_goal(&self, route: Route) -> bool {
        if let Some(hwnd) = route.target {
            let at = route.goal.point();
            let width = if self.ledge() == Some(hwnd) {
                (R * 0.68) as i32
            } else {
                (R + 9.) as i32
            };
            return self.windows.stable(hwnd, 0.65)
                && self
                    .windows
                    .exposed(hwnd, at.x, width)
                    .is_some_and(|r| r.top == (route.goal.1 + R).round() as i32);
        }
        let area = win::work_area(self.center.point());
        (route.goal.1 + R - area.bottom as f32).abs() < 0.5
    }

    /// Check the swept footprint only at decision and takeoff. The final
    /// landing is resolved against the live windows by the integrator.
    fn room(&self, route: Route) -> bool {
        if !self.safe_goal(route) {
            return false;
        }
        let from = self.center;
        let to = route.goal;
        let active = self.roam.focus;
        let mut except = null_mut();
        if self.ledge().is_none() && route.target.is_none() {
            if let Some(r) = edges::visible_rect(active)
                && r.left < from.0 as i32
                && (from.0 as i32) < r.right
                && r.top < from.1 as i32
                && (from.1 as i32) < r.bottom
            {
                // Short hops along the desktop's existing floor line can
                // stay inside the app already behind Bloom.
                except = active;
            }
        }
        let apex = route.at(from, -route.velocity.1 / GRAVITY);
        let zone = RECT {
            left: (from.0.min(to.0) - R).floor() as i32,
            right: (from.0.max(to.0) + R).ceil() as i32,
            top: (apex.1 - R).floor() as i32,
            bottom: (from.1.max(to.1) + R).ceil() as i32,
        };
        let near = |p: POINT, x: i32, y: i32| {
            p.x > zone.left - x
                && p.x < zone.right + x
                && p.y > zone.top - y
                && p.y < zone.bottom + y
        };
        if near(win::cursor(), 108, 78) {
            return false;
        }
        let mut gui = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetGUIThreadInfo(0, &mut gui) } != 0 {
            if !gui.hwndCapture.is_null()
                || !gui.hwndMenuOwner.is_null()
                || !gui.hwndMoveSize.is_null()
            {
                return false;
            }
            let mut caret = POINT {
                x: gui.rcCaret.left,
                y: gui.rcCaret.top,
            };
            if !gui.hwndCaret.is_null()
                && unsafe { ClientToScreen(gui.hwndCaret, &mut caret) } != 0
                && near(caret, 95, 55)
            {
                return false;
            }
        }
        let n = (route.flight / 0.039).ceil() as usize;
        let mut previous = footprint(from, 7.);
        for k in 1..=n {
            let at = if k == n {
                to
            } else {
                route.at(from, route.flight * k as f32 / n as f32)
            };
            let current = footprint(at, 7.);
            let swept = RECT {
                left: previous.left.min(current.left),
                top: previous.top.min(current.top),
                right: previous.right.max(current.right),
                bottom: previous.bottom.max(current.bottom),
            };
            if !work_fits(swept) || !self.windows.clear(swept, except) {
                return false;
            }
            previous = current;
        }
        true
    }

    fn transfer(&self, range: f32, idle: f32, memory: &super::habits::Memory) -> Option<Route> {
        let origin = self.center;
        let source = self.ledge();
        let focus_ready =
            self.windows.foreground_age() >= 16. && idle < 25. && !self.roam.considered_focus;
        let reach = range * 1.8;
        let mut best = Vec::new();
        for platform in self.windows.platforms() {
            let hwnd = platform.hwnd;
            let active = self.roam.focus == hwnd;
            if source == Some(hwnd)
                || (active && !focus_ready)
                || (self.roam.return_wait > 0. && self.roam.previous_perch == Some(hwnd))
                || !self.windows.stable(hwnd, 0.8)
            {
                continue;
            }
            let r = platform.rect;
            let inset = R + 13.;
            let lo = r.left as f32 + inset;
            let hi = r.right as f32 - inset;
            let y = r.top as f32 - R;
            let rise = origin.1 - y;
            if lo > hi
                || rise > range
                || rise < -range * 0.7
                || (lo > origin.0 + reach || hi < origin.0 - reach)
            {
                continue;
            }
            let nearest = origin.0.clamp(lo, hi);
            for (i, x) in [nearest, lo, hi].into_iter().enumerate() {
                let dx = x - origin.0;
                if (i > 0 && (x - nearest).abs() < 1.) || dx.abs() > reach || dx.abs() < R * 0.66 {
                    continue;
                }
                let goal = V(x, y, 0.);
                // Allow the whole bud to clear a higher window's side
                // before approaching its ledge on the way down.
                let route = Route::new(origin, goal, Some(hwnd), 45. + rise.max(0.) * 1.18);
                if route.velocity.0.abs() > 610. || route.flight > 0.83 || !self.safe_goal(route) {
                    continue;
                }
                let affinity = memory.affinity(goal, win::work_area(goal.point()), true);
                let score = if active { 0.62 } else { 0. } + affinity * 0.52
                    - dx.abs() / (range * 2.4)
                    - rise.abs() / (range * 4.);
                let index = best.partition_point(|(rank, _)| *rank > score);
                if index < 6 {
                    best.insert(index, (score, route));
                    best.truncate(6);
                }
            }
        }
        best.into_iter()
            .map(|(_, route)| route)
            .find(|route| self.room(*route))
    }

    pub(super) fn consider(
        &mut self,
        dt: f32,
        mode: Autonomy,
        input: &mut Input,
        memory: &super::habits::Memory,
    ) {
        let source = self.ledge();
        let now_focus = self.windows.foreground();
        let (pause, first, range, rise): (f32, f32, f32, f32) = match mode {
            Autonomy::Off => (0., 0., 0., 0.),
            Autonomy::Calm => (39., 10., 82., 105.),
            Autonomy::Normal => (21., 5., 119., 153.),
            Autonomy::Active => (10., 2., 151., 204.),
        };
        let r = &mut self.roam;
        if r.mode != Some(mode) {
            r.mode = Some(mode);
            r.wait = first * (1. + 0.45 * self.scene.life.rand());
            r.suspend();
            r.deferred = true;
        }
        if r.focus != now_focus {
            r.focus = now_focus;
            r.considered_focus = false;
        }
        r.transfer_wait = (r.transfer_wait - dt).max(0.);
        r.return_wait = (r.return_wait - dt).max(0.);
        r.cursor_wait = (r.cursor_wait - dt).max(0.);
        r.pet_wait = (r.pet_wait - dt).max(0.);
        if r.flying {
            return;
        }
        let pace = (if !input.working {
            1.
        } else {
            match mode {
                Autonomy::Active => 0.62,
                Autonomy::Normal => 0.43,
                _ => 0.24,
            }
        }) * (1. - 0.54 * input.work_load)
            * if input.low_battery { 0.55 } else { 1. };
        let traits = input.traits;
        let tempo = (1. + 0.19 * traits.independent + 0.09 * traits.curious
            - 0.16 * traits.calm
            - 0.24 * traits.comfort
            - 0.10 * traits.rest)
            .clamp(0.62, 1.3);
        r.wait = (r.wait - dt * pace * tempo).max(0.);
        if mode == Autonomy::Off
            || input.reduced
            || self.drag.is_some()
            || !self.grounded
            || self.velocity.len() > 1.
            || self.support.as_ref().is_some_and(|p| p.moving())
            || input.busy
            || input.iris.engaged()
            || input.rest > 0.
            || input.ambient_rest > 0.
            || input.returning_user
            || input.voice > 0.08
            || input.impact.len() > 0.18
            || self.scene.test.is_some()
            || memory.placing()
            || !self.scene.life.ready()
        {
            r.suspend();
            r.wait = r.wait.max(0.35);
            return;
        }

        let dancing = self.dance.active();
        let life = &mut self.scene.life;
        r.cursor.sample(Instant::now(), self.center, life.angle);
        let response = r
            .cursor
            .response(life.inquisitive(), 1.65 + 1.1 * (1. - pace));
        let action = r.action.take();
        let watching = matches!(
            &action,
            Some(Action::Pose(Pose {
                activity: Activity::Cursor(Response::Watch | Response::Reach),
                ..
            }))
        );
        let response = response.filter(|response| match response {
            Response::Pet => r.pet_wait == 0. && (action.is_none() || watching),
            Response::Follow => watching || (action.is_none() && r.cursor_wait == 0.),
            Response::Reach => {
                !dancing && action.is_none() && r.cursor_wait == 0. && !input.working
            }
            Response::Flinch if dancing => false,
            _ => action.is_none() && r.cursor_wait == 0.,
        });
        let action = if let Some(response) = response {
            let gaze = r.cursor.departure.unwrap_or(r.cursor.gaze);
            r.cursor.consume(response);
            if response == Response::Pet {
                r.pet_wait = 12. + life.rand() * 8.;
            }
            r.cursor_wait = 5. + life.rand() * 5. + if input.working { 3. } else { 0. };
            r.wait = r.wait.max(1.6);
            Some(Action::Pose(Pose::new(
                Activity::Cursor(response),
                gaze,
                life,
            )))
        } else {
            action
        };
        let plan = match action {
            Some(Action::Pose(mut pose)) => {
                if pose.apply(dt, &r.cursor, input) {
                    r.action = Some(Action::Pose(pose));
                } else if matches!(pose.activity, Activity::Idle(Idle::Shift))
                    && pose.wobble > 0.1
                    && source.is_none()
                    && !r.cursor.nearby()
                {
                    // Finish a rare weight shift with a short roll on the
                    // floor. The regular integrator applies friction and contact.
                    let goal = self.center + V(pose.side * 10., 0., 0.);
                    if self.room(Route::new(self.center, goal, None, 2.)) {
                        self.velocity.0 = pose.side * 49.;
                    }
                }
                return;
            }
            Some(Action::Jump(plan)) => Some(plan),
            None => None,
        };
        if let Some(mut plan) = plan {
            plan.elapsed += dt;
            let phase = (plan.elapsed / plan.duration).min(1.);
            if (self.center - plan.origin).len() > 2.
                || (!plan.focus.is_null() && plan.focus != now_focus)
                || r.cursor.nearby()
                || !self.safe_goal(plan.route)
            {
                return;
            }
            let direction = plan.route.goal - self.center;
            input.explore = direction.0.signum();
            input.inspect_target = Some((direction + V(0., R * 0.44, 0.)).unit());
            input.crouch = ((phase - 0.48) / 0.52).clamp(0., 1.);
            if plan.reconsider && phase > 0.67 {
                input.crouch = 0.;
                let area = win::work_area(self.center.point());
                let (side, space) = self.edge_proximity(area, source, self.center.0);
                let (kind, gaze) = if source.is_some() && space < 2.1 * R {
                    (Idle::Edge, V(side * 0.65, 0.7, 0.))
                } else {
                    (Idle::Observe, input.inspect_target.unwrap_or_default())
                };
                self.roam.idle_pose(kind, gaze, &mut self.scene.life);
                return;
            }
            if phase < 1. {
                self.roam.action = Some(Action::Jump(plan));
                return;
            }
            if !self.room(plan.route) {
                input.crouch = 0.;
                return;
            }
            if plan.route.target != source {
                self.roam.previous_perch = source;
                self.roam.return_wait = 100.;
                self.roam.transfer_wait = (pause * 1.7).max(22.);
            }
            self.velocity = plan.route.velocity;
            self.support = None;
            self.grounded = false;
            self.surface = None;
            self.roam.flying = true;
            self.roam.deferred = false;
            self.roam.last_place = Some(self.center);
            input.airborne = true;
            input.crouch = 0.;
            self.scene.life.takeoff();
            return;
        }
        if r.wait > 0. || dancing || input.ambient_reaction {
            return;
        }
        let area = win::work_area(self.center.point());
        let (edge, space) = self.edge_proximity(area, source, self.center.0);
        let r = &mut self.roam;
        let rng = &mut self.scene.life;
        let energy = rng.energy();
        let curiosity = rng.inquisitive();
        let comfort = (space / (1.85 * R)).clamp(0., 1.);
        let delay = pause * (0.68 + 0.98 * rng.rand()) * (1.24 - energy * 0.4);
        r.wait = delay;
        let urge = 0.23 + 0.13 * traits.independent - 0.18 * traits.comfort
            + 0.08 * traits.playful
            + 0.32 * energy
            + 0.38 * curiosity
            + 0.42 * (1. - comfort);
        let direction = if comfort < 0.88 {
            -edge
        } else if rng.rand() < 0.63 + 0.13 * traits.turn * edge {
            edge
        } else {
            -edge
        };
        let linger = traits.comfort.max(0.) * (0.43 + 0.22 * (1. - energy))
            + 0.43 * input.work_load
            + 0.18 * f32::from(input.low_battery);
        if rng.rand() < linger
            || rng.rand() > urge * if r.deferred { 1. } else { 0.84 }
            || energy < 0.24
            || r.cursor.nearby()
        {
            r.deferred = true;
            let candidates = [
                (Idle::Petal, 0.32 + curiosity * 0.37),
                (
                    Idle::Stretch,
                    0.30 + energy * 0.44 + (input.idle_seconds / 75.).min(0.37),
                ),
                (Idle::Shift, 0.63 + traits.playful * 0.27),
                (
                    Idle::Edge,
                    if source.is_some() && space < 2.1 * R {
                        1.07
                    } else {
                        0.
                    },
                ),
                (
                    Idle::Observe,
                    0.57 + traits.calm * 0.31 + (1. - energy) * 0.32,
                ),
            ];
            let kind = candidates
                .into_iter()
                .map(|(kind, weight)| {
                    let novelty = if Some(kind) == r.last_idle { 0.12 } else { 1. };
                    let preference = (1. + 0.45 * memory.idle_affinity(kind)).clamp(0.65, 1.35);
                    (kind, weight * novelty * preference * rng.rand())
                })
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map_or(Idle::Observe, |(kind, _)| kind);
            let side = if kind == Idle::Edge || (kind == Idle::Shift && comfort < 0.33) {
                edge
            } else if rng.rand() < 0.5 + 0.18 * traits.turn {
                -1.
            } else {
                1.
            };
            let gaze = V(
                side * (0.32 + 0.51 * rng.rand()),
                rng.rand() * 0.75 - 0.34,
                0.,
            );
            r.idle_pose(kind, gaze, rng);
            return;
        }
        // Long dwell can spark one inspection per foreground session. A
        // separate cooldown keeps transfers rare even in the active mode.
        let try_transfer = r.transfer_wait <= 0. && energy >= 0.37 && !input.low_battery;
        let idle = input.idle_seconds;
        let duration =
            (0.44 + rng.rand() * 0.43) * (1. + 0.12 * traits.calm - 0.09 * traits.playful);
        let reconsider = rng.rand() < 0.09 + 0.14 * traits.calm.max(0.);
        if try_transfer && let Some(route) = self.transfer(rise, idle, memory) {
            let focus = if route.target == Some(now_focus) {
                now_focus
            } else {
                null_mut()
            };
            self.roam.considered_focus |= !focus.is_null();
            self.roam.transfer_wait = pause.max(13.);
            self.roam.action = Some(Action::Jump(Plan {
                origin: self.center,
                route,
                duration: duration + 0.22,
                elapsed: 0.,
                reconsider,
                focus,
            }));
            return;
        }
        let rng = &mut self.scene.life;
        let distance = range * (0.55 + 0.45 * rng.rand()) * (1. + 0.19 * traits.stride);
        let height = (17. + energy * 18. + rng.rand() * if input.working { 4. } else { 14. })
            * (1. + 0.18 * traits.playful - 0.12 * traits.calm);
        let ledge = source.is_some();
        let here = memory.affinity(self.center, area, ledge);
        let variation = 0.16 * rng.rand();
        let mut routes = [
            direction * distance,
            -direction * distance,
            -edge * distance * 0.57,
            edge * distance * 0.57,
        ]
        .map(|dx| {
            let target = self.center + V(dx, 0., 0.);
            let dest = memory.affinity(target, area, ledge);
            let (_, target_space) = self.edge_proximity(area, source, target.0);
            let shelter = (target_space / (1.85 * R)).clamp(0., 1.) - comfort;
            (
                dx,
                (dest - here) * (1.05 + 0.55 * (1. - energy))
                    + 0.15 * dest.min(0.)
                    + shelter * (0.25 + 0.48 * (1. - energy)),
            )
        });
        for (route, bias) in routes.iter_mut().zip([0.06 + variation, 0., -0.12, -0.14]) {
            route.1 += bias;
        }
        routes.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));
        for (dx, score) in routes {
            if score < -0.25 && variation < 0.145 {
                continue;
            }
            let target = self.center + V(dx, 0., 0.);
            let route = Route::new(self.center, target, source, height);
            if self
                .roam
                .last_place
                .is_some_and(|p| !self.roam.deferred && (target - p).len() < 35.)
                || !self.room(route)
            {
                continue;
            }
            self.roam.action = Some(Action::Jump(Plan {
                origin: self.center,
                route,
                duration,
                elapsed: 0.,
                reconsider,
                focus: null_mut(),
            }));
            return;
        }
        let kind = if ledge && space < 2.1 * R && self.roam.last_idle != Some(Idle::Edge) {
            Idle::Edge
        } else {
            Idle::Observe
        };
        self.roam
            .idle_pose(kind, V(edge * 0.62, 0.36, 0.), &mut self.scene.life);
        self.roam.deferred = true;
    }
}
