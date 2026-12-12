//! 2D motion and support contacts in physical desktop pixels.
use super::Rect;
use std::{
    collections::VecDeque,
    f64::consts::{PI, TAU},
};

const GRAVITY: f64 = 2100.;
const MAX_THROW_SPEED: f64 = 3800.;
const WALL_TUMBLE_SPEED: f64 = 850.;
const WALL_RESTITUTION: f64 = 0.39;
const SIDE_REBOUND: f64 = 0.24;
const SAMPLE_WINDOW: f64 = 0.108;
const SIT_PULL: f64 = 22.;
const SIT_HOLD_TIME: f64 = 0.10;
const SIT_RELEASE_SPEED: f64 = 360.;
const PASS_PULL: f64 = 74.;
const SUPPORT_RADIUS: f64 = 10.;
const WINDOW_LAUNCH_SPEED: f64 = 610.;
const WINDOW_MAX_IMPULSE: f64 = 820.;
const WINDOW_SAMPLE_WINDOW: f64 = 0.15;
const WINDOW_SPEED_SAMPLE_INTERVAL: f64 = 0.012;
const SIT_SEAT_FRACTION: f64 = (144. - 85.) / 144.;
const LIE_ANCHOR_FRACTION: f64 = (144. - 137.) / 144.;
const MAX_SPIN: f64 = 15.;
const TORSO_GRIP_FRACTION: f64 = 0.23;
const SWING_SPEED: f64 = 650.;
const SWING_TIMEOUT: f64 = 0.34;

type Point = (f64, f64);
type Samples = VecDeque<(f64, Point)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceId {
    Floor(usize),
    Window(usize),
}

#[derive(Clone, Copy, Debug)]
pub struct Surface {
    pub id: SurfaceId,
    pub left: f64,
    pub right: f64,
    pub y: f64,
    pub origin_x: f64,
    pub can_sit: bool,
}

impl Surface {
    fn supports(self, x: f64) -> bool {
        x + SUPPORT_RADIUS > self.left && x - SUPPORT_RADIUS < self.right
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Pose {
    Standing,
    Held,
    Falling,
    Settling,
    Sitting,
    Lying,
}

struct DragContact {
    surface: SurfaceId,
    cursor_y: f64,
    since: f64,
}

struct Drag {
    local_grip: Point,
    cursor: Point,
    filtered_velocity: Point,
    samples: Samples,
    contact: Option<DragContact>,
    torso_swing: Option<TorsoSwing>,
}

#[derive(Default)]
struct TorsoSwing {
    direction: f64,
    distance: f64,
    updates: u8,
    counted: bool,
    strokes: u8,
    last_direction: f64,
    last_stroke: f64,
}

impl TorsoSwing {
    fn update(&mut self, time: f64, dt: f64, dx: f64, width: f64) -> bool {
        if time - self.last_stroke > SWING_TIMEOUT {
            self.strokes = 0;
            self.last_direction = 0.;
        }
        let strong = dx.abs() >= SWING_SPEED * dt;
        if !strong || dx.signum() != self.direction {
            self.direction = if strong { dx.signum() } else { 0. };
            self.distance = 0.;
            self.updates = 0;
            self.counted = false;
        }
        if strong && !self.counted {
            // A cursor jump contributes at most one update's worth of travel.
            self.distance += dx.abs().min(width * 0.20);
            self.updates += 1;
            if self.updates >= 3 && self.distance >= width * 0.38 {
                self.counted = true;
                if self.direction != self.last_direction {
                    self.strokes = (self.strokes + 1).min(3);
                    self.last_direction = self.direction;
                    self.last_stroke = time;
                }
            }
        }
        self.strokes >= 3
    }
}

struct Support {
    edge: Surface,
    local_x: f64,
    samples: Samples,
}

pub struct Body {
    center: Point,
    width: f64,
    height: f64,
    pub angle: f64,
    spin: f64,
    pub pose: Pose,
    pub facing_left: bool,
    velocity: Point,
    drag: Option<Drag>,
    support: Option<Support>,
    ignored_edge: Option<SurfaceId>,
    launch_edge: Option<SurfaceId>,
    reacted_to_ground: bool,
    upright_throw: bool,
    settle_left: f64,
    pub needs_commit: bool,
}

fn plus(a: Point, b: Point) -> Point {
    (a.0 + b.0, a.1 + b.1)
}
fn minus(a: Point, b: Point) -> Point {
    (a.0 - b.0, a.1 - b.1)
}
fn times(p: Point, k: f64) -> Point {
    (p.0 * k, p.1 * k)
}

fn rotate(p: Point, angle: f64) -> Point {
    let (sin, cos) = angle.sin_cos();
    (p.0 * cos - p.1 * sin, p.0 * sin + p.1 * cos)
}

fn wrap(angle: f64) -> f64 {
    (angle + PI).rem_euclid(TAU) - PI
}

fn sample(samples: &mut Samples, time: f64, point: Point, horizon: f64) {
    samples.push_back((time, point));
    while samples.front().is_some_and(|(t, _)| time - t > horizon) {
        samples.pop_front();
    }
}

fn interval_at(screens: &[Rect], value: f64, cross: f64, vertical: bool) -> Option<(f64, f64)> {
    let mut spans: Vec<_> = screens
        .iter()
        .filter_map(|r| {
            let (start, size, other, depth) = if vertical {
                (r.y, r.height, r.x, r.width)
            } else {
                (r.x, r.width, r.y, r.height)
            };
            (cross >= other && cross < other + depth).then_some((start, start + size))
        })
        .collect();
    spans.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let mut merged: Option<(f64, f64)> = None;
    for (start, end) in spans {
        if let Some((left, right)) = merged {
            if start <= right {
                merged = Some((left, right.max(end)));
                continue;
            }
            if value >= left && value <= right {
                return merged;
            }
        }
        merged = Some((start, end));
    }
    merged.filter(|(left, right)| value >= *left && value <= *right)
}

fn crossed(surfaces: impl Iterator<Item = Surface>, from: Point, to: Point) -> Option<Surface> {
    let dy = to.1 - from.1;
    if dy <= 0. {
        return None;
    }
    surfaces
        .filter(|s| {
            if s.y < from.1 - 0.01 || s.y > to.1 {
                return false;
            }
            let t = ((s.y - from.1) / dy).clamp(0., 1.);
            s.supports(from.0 + (to.0 - from.0) * t)
        })
        .min_by(|a, b| a.y.total_cmp(&b.y))
}

fn hand_velocity(samples: &Samples) -> Point {
    if samples.len() < 4 {
        return (0., 0.);
    }
    // The median of pairwise slopes shrugs off a late cursor jump and does
    // not make the throw depend on the exact moment the button was released.
    let mut xs = Vec::new();
    let mut ys = Vec::new();
    for (i, (time, pos)) in samples.iter().enumerate() {
        for (later, next) in samples.iter().skip(i + 1) {
            let dt = later - time;
            if dt >= 0.020 {
                xs.push((next.0 - pos.0) / dt);
                ys.push((next.1 - pos.1) / dt);
            }
        }
    }
    if xs.len() < 4 {
        return (0., 0.);
    }
    xs.sort_unstable_by(f64::total_cmp);
    ys.sort_unstable_by(f64::total_cmp);
    let median = |list: &[f64]| (list[(list.len() - 1) / 2] + list[list.len() / 2]) * 0.5;
    let v = (median(&xs), median(&ys));
    let speed = v.0.hypot(v.1);
    if speed < 55. {
        return (0., 0.);
    }
    let scale = (MAX_THROW_SPEED / speed).min(1.);
    (v.0 * scale, v.1 * scale)
}

fn nearest_screen_point(screens: &[Rect], point: Point, margin: f64) -> Option<Point> {
    screens
        .iter()
        .map(|r| {
            let inset = margin.min(r.width / 2.);
            (
                point.0.clamp(r.x + inset, r.x + r.width - inset),
                point.1.clamp(r.y + 1., r.y + r.height),
            )
        })
        .min_by(|a, b| {
            let distance = |p: &Point| (p.0 - point.0).hypot(p.1 - point.1);
            distance(a).total_cmp(&distance(b))
        })
}

impl Body {
    pub fn new(foot: Point, width: f64, height: f64, surfaces: &[Surface]) -> Self {
        let mut body = Self {
            center: (foot.0, foot.1 - height / 2.),
            width,
            height,
            angle: 0.,
            spin: 0.,
            pose: Pose::Falling,
            facing_left: false,
            velocity: (0., 0.),
            drag: None,
            support: None,
            ignored_edge: None,
            launch_edge: None,
            reacted_to_ground: false,
            upright_throw: false,
            settle_left: 0.,
            needs_commit: false,
        };
        if let Some(edge) = surfaces
            .iter()
            .copied()
            .find(|s| (s.y - foot.1).abs() <= 1. && s.supports(foot.0))
        {
            body.attach(edge, foot.0, Pose::Standing);
        }
        body
    }

    pub fn center(&self) -> Point {
        self.center
    }

    pub fn foot(&self) -> Point {
        (self.center.0, self.center.1 + self.height / 2.)
    }

    pub fn tracked_window(&self) -> Option<usize> {
        match self.support.as_ref()?.edge.id {
            SurfaceId::Window(window) => Some(window),
            SurfaceId::Floor(_) => None,
        }
    }

    pub fn moving(&self) -> bool {
        matches!(self.pose, Pose::Held | Pose::Falling | Pose::Settling)
    }

    pub fn ground_offset(&self) -> f64 {
        if self.tracked_window().is_none() {
            return 0.;
        }
        match self.pose {
            Pose::Sitting => self.height * SIT_SEAT_FRACTION,
            Pose::Lying => self.height * LIE_ANCHOR_FRACTION,
            _ => 0.,
        }
    }

    pub fn rest(&mut self, pose: Pose) {
        let Some(support) = &self.support else {
            return;
        };
        if self.pose == Pose::Standing && pose == Pose::Sitting && !support.edge.can_sit {
            self.pose = Pose::Lying;
            return;
        }
        if matches!(
            (self.pose, pose),
            (Pose::Standing, Pose::Sitting)
                | (Pose::Sitting, Pose::Lying)
                | (Pose::Lying, Pose::Standing)
        ) {
            self.pose = pose;
        }
    }

    pub fn hit(&self, cursor: Point) -> bool {
        let visible_center = plus(self.center, (0., self.ground_offset()));
        let local = rotate(minus(cursor, visible_center), -self.angle);
        let top = if self.pose == Pose::Lying {
            0.
        } else {
            -self.height / 2.
        };
        local.0.abs() <= self.width / 2. && local.1 >= top && local.1 <= self.height / 2.
    }

    pub fn grab(&mut self, time: f64, cursor: Point, grip: Point, facing_left: Option<bool>) {
        let ground_offset = self.ground_offset();
        let contact = self
            .support
            .take()
            .filter(|_| ground_offset == 0.)
            .map(|support| DragContact {
                surface: support.edge.id,
                cursor_y: cursor.1,
                since: time,
            });
        // The click offset is measured in the displayed frame so even an
        // in-flight catch keeps the point of contact under the cursor.
        let local_grip = rotate(grip, -self.angle);
        self.center = minus(cursor, grip);
        self.drag = Some(Drag {
            local_grip,
            cursor,
            filtered_velocity: (0., 0.),
            samples: VecDeque::from([(time, cursor)]),
            contact,
            torso_swing: (local_grip.1.abs() <= self.height * TORSO_GRIP_FRACTION)
                .then(TorsoSwing::default),
        });
        if let Some(facing_left) = facing_left {
            self.facing_left = facing_left;
        }
        self.pose = Pose::Held;
        self.velocity = (0., 0.);
        self.ignored_edge = None;
        self.launch_edge = None;
        self.reacted_to_ground = false;
        self.upright_throw = false;
        self.needs_commit = false;
    }

    pub fn grab_offset(&self, cursor: Point) -> Point {
        minus(cursor, plus(self.center, (0., self.ground_offset())))
    }

    pub fn recover(&mut self, screens: &[Rect], fallback: &[Rect], margin: f64) {
        if self.drag.is_some()
            || self.tracked_window().is_some()
            || interval_at(screens, self.center.0, self.center.1, false).is_some()
        {
            return;
        }
        if let Some(center) = nearest_screen_point(fallback, self.center, margin) {
            self.center = center;
            self.support = None;
            self.velocity = (0., 0.);
            self.angle = 0.;
            self.spin = 0.;
            self.pose = Pose::Falling;
            // Keep the entire upright body above a working-area floor.
            if let Some(area) = fallback
                .iter()
                .find(|r| r.contains(center.0, center.1 - 0.5))
            {
                self.center.1 = self.center.1.min(area.y + area.height - self.height / 2.);
            }
        }
    }

    fn extent(&self, angle: f64, normal: Point, tie: f64) -> Point {
        // A rounded upright silhouette gives the head, feet and flank distinct
        // contacts without using individual opaque pixels as collision spikes.
        let radius = (self.width * 0.34).min(self.height / 2.);
        let axis = rotate((0., self.height / 2. - radius), angle);
        let projection = axis.0 * normal.0 + axis.1 * normal.1;
        let endpoint = if projection.abs() < 0.01 {
            tie
        } else {
            projection.signum()
        };
        plus(times(axis, endpoint), times(normal, radius))
    }

    fn bottom(&self) -> Point {
        plus(self.center, self.extent(self.angle, (0., 1.), 1.))
    }

    pub fn hand(
        &mut self,
        time: f64,
        elapsed: f64,
        cursor: Point,
        pressed: bool,
        surfaces: &[Surface],
    ) {
        let Some(mut drag) = self.drag.take() else {
            return;
        };
        let before = self.bottom();
        if pressed {
            let dt = elapsed.clamp(0.001, 0.05);
            let motion = times(minus(cursor, drag.cursor), 1. / dt);
            let blend = 1. - (-dt * 16.).exp();
            drag.filtered_velocity = plus(
                drag.filtered_velocity,
                times(minus(motion, drag.filtered_velocity), blend),
            );
            if let Some(swing) = drag.torso_swing.as_mut() {
                let spinning = swing.update(time, dt, cursor.0 - drag.cursor.0, self.width);
                if spinning {
                    let torque = (motion.0 * 0.072).clamp(-130., 130.);
                    self.spin =
                        ((self.spin + torque * dt) * (-2.4 * dt).exp()).clamp(-MAX_SPIN, MAX_SPIN);
                } else {
                    let lean = (drag.filtered_velocity.0 / 8500.).clamp(-0.15, 0.15);
                    self.spin = ((self.spin + 125. * wrap(lean - self.angle) * dt)
                        * (-15. * dt).exp())
                    .clamp(-MAX_SPIN, MAX_SPIN);
                }
            } else {
                let pull = (-drag.filtered_velocity.0 * 1.05).clamp(-1300., 1300.);
                // The center of mass hangs along effective gravity. Horizontal
                // hand motion deflects it, then the spring and damping settle it.
                let gravity_heading = pull.atan2(1600.);
                let grip_heading = (-drag.local_grip.0).atan2(-drag.local_grip.1);
                let target = grip_heading - gravity_heading;
                self.spin = ((self.spin + 38. * wrap(target - self.angle) * dt) * (-5. * dt).exp())
                    .clamp(-MAX_SPIN, MAX_SPIN);
            }
            self.angle = wrap(self.angle + self.spin * dt);
            self.center = minus(cursor, rotate(drag.local_grip, self.angle));
            drag.cursor = cursor;
            sample(&mut drag.samples, time, cursor, SAMPLE_WINDOW);
        } else {
            // The first sample with the button up can already include motion
            // after release. Preserve the last position that was actually held.
            while drag
                .samples
                .front()
                .is_some_and(|(t, _)| time - t > SAMPLE_WINDOW)
            {
                drag.samples.pop_front();
            }
        }

        let bottom = self.bottom();
        // Keep a small grace band against hand jitter. The pointer remains
        // pinned throughout the gesture instead of moving the body to the edge.
        let existing = drag.contact.as_ref().and_then(|c| {
            surfaces
                .iter()
                .copied()
                .find(|s| s.id == c.surface && s.supports(bottom.0) && bottom.1 >= s.y - 12.)
        });
        let eligible = surfaces
            .iter()
            .copied()
            .filter(|s| Some(s.id) != self.ignored_edge);
        let edge =
            existing.or_else(|| crossed(eligible, before, bottom).filter(|s| s.supports(bottom.0)));
        if let Some(edge) = edge {
            if drag.contact.as_ref().map(|c| c.surface) != Some(edge.id) {
                let overshoot = (bottom.1 - edge.y).max(0.);
                drag.contact = Some(DragContact {
                    surface: edge.id,
                    cursor_y: drag.cursor.1 - overshoot,
                    since: time,
                });
            }
            let pull = drag.cursor.1 - drag.contact.as_ref().unwrap().cursor_y;
            if matches!(edge.id, SurfaceId::Window(_)) && pull >= PASS_PULL {
                self.ignored_edge = Some(edge.id);
                drag.contact = None;
            }
        } else {
            drag.contact = None;
        }
        if pressed {
            self.drag = Some(drag);
            return;
        }

        let hand_speed = hand_velocity(&drag.samples);
        self.upright_throw =
            drag.torso_swing.is_some_and(|swing| swing.strokes < 3) && self.angle.abs() < 0.35;
        let arm = rotate(drag.local_grip, self.angle);
        self.velocity = plus(hand_speed, (self.spin * arm.1, -self.spin * arm.0));
        self.pose = Pose::Falling;
        self.needs_commit = true;
        if let (Some(s), Some(c)) = (edge, drag.contact) {
            let pull = drag.cursor.1 - c.cursor_y;
            let deliberate = pull >= SIT_PULL
                && time - c.since >= SIT_HOLD_TIME
                && hand_speed.0.hypot(hand_speed.1) <= SIT_RELEASE_SPEED;
            if deliberate {
                let pose = match s.id {
                    SurfaceId::Floor(_) => Pose::Lying,
                    SurfaceId::Window(_) => Pose::Sitting,
                };
                self.attach(s, bottom.0, pose);
            } else if bottom.1 >= s.y && self.velocity.1 >= -55. {
                self.impact(s, bottom.0, self.extent(self.angle, (0., 1.), 1.));
            }
        }
    }

    fn attach(&mut self, edge: Surface, x: f64, pose: Pose) {
        self.center = (x, edge.y - self.height / 2.);
        self.angle = 0.;
        self.spin = 0.;
        self.velocity = (0., 0.);
        self.pose = pose;
        self.support = Some(Support {
            edge,
            local_x: x - edge.origin_x,
            samples: VecDeque::new(),
        });
        self.launch_edge = None;
        self.ignored_edge = None;
        self.upright_throw = false;
    }

    fn follow(&mut self, time: f64, surfaces: &[Surface], screens: &[Rect]) -> bool {
        let Some(mut support) = self.support.take() else {
            return false;
        };
        let offset = match (self.pose, support.edge.id) {
            (Pose::Sitting, SurfaceId::Window(_)) => self.height * SIT_SEAT_FRACTION,
            (Pose::Lying, SurfaceId::Window(_)) => self.height * LIE_ANCHOR_FRACTION,
            _ => 0.,
        };
        let next = surfaces.iter().copied().find(|s| {
            let x = s.origin_x + support.local_x;
            s.id == support.edge.id
                && s.supports(x)
                && (matches!(s.id, SurfaceId::Window(_))
                    || interval_at(screens, x, s.y - 0.5, false).is_some())
        });
        let Some(edge) = next else {
            let before = self.bottom();
            self.center.1 += offset;
            self.pose = Pose::Falling;
            if let Some(edge) = crossed(surfaces.iter().copied(), before, self.bottom()) {
                self.attach(edge, self.center.0, Pose::Standing);
                return true;
            }
            return false;
        };

        self.center = (edge.origin_x + support.local_x, edge.y - self.height / 2.);
        if matches!(edge.id, SurfaceId::Window(_)) {
            // Reject a teleport even if there are enough stationary samples
            // around it. A launch needs several distinct upward updates.
            if edge.y > support.edge.y + 1. || support.edge.y - edge.y > 100. {
                support.samples.clear();
            }
            // Apply every new position, but keep bursty window notifications
            // from turning into tiny intervals in the launch estimate.
            if support.samples.back().map_or(true, |(last, _)| {
                time - last >= WINDOW_SPEED_SAMPLE_INTERVAL
            }) {
                sample(
                    &mut support.samples,
                    time,
                    (edge.origin_x, edge.y),
                    WINDOW_SAMPLE_WINDOW,
                );
            }
            let rising = support
                .samples
                .iter()
                .zip(support.samples.iter().skip(1))
                .filter(|((start, prev), (end, next))| {
                    let lift = prev.1 - next.1;
                    lift >= 4. && lift >= WINDOW_LAUNCH_SPEED * (end - start)
                })
                .count();
            let speed = hand_velocity(&support.samples);
            if rising >= 3 && speed.1 <= -WINDOW_LAUNCH_SPEED {
                self.pose = Pose::Falling;
                self.velocity = (
                    speed.0.clamp(-380., 380.),
                    (speed.1 * 0.68).clamp(-WINDOW_MAX_IMPULSE, -340.),
                );
                self.center.1 -= 0.5;
                self.spin = 0.;
                self.launch_edge = Some(edge.id);
                self.reacted_to_ground = false;
                return false;
            }
        }
        if self.pose == Pose::Sitting && !edge.can_sit {
            self.pose = Pose::Lying;
        }
        support.edge = edge;
        self.support = Some(support);
        true
    }

    pub fn step(
        &mut self,
        time: f64,
        elapsed: f64,
        screens: &[Rect],
        surfaces: &[Surface],
        margin: f64,
    ) {
        if self.pose == Pose::Held
            || screens.is_empty()
            || self.pose != Pose::Settling && self.follow(time, surfaces, screens)
        {
            return;
        }
        let mut remaining = elapsed.min(0.10);
        while remaining > 0.00001 {
            let dt = remaining.min(1. / 120.);
            if self.pose == Pose::Settling {
                if self.settle(dt, screens, surfaces) {
                    break;
                }
            } else {
                self.advance(dt, screens, surfaces, margin);
            }
            remaining -= dt;
        }
    }

    fn impact(&mut self, edge: Surface, contact_x: f64, arm: Point) {
        self.center = (contact_x - arm.0, edge.y - arm.1);
        let contact_fall_speed = self.velocity.1 + self.spin * arm.0;
        if self.angle.cos() < 0.78 && !self.reacted_to_ground && contact_fall_speed > 180. {
            self.reacted_to_ground = true;
            let lift = (contact_fall_speed * SIDE_REBOUND).clamp(72., 440.);
            self.velocity = (self.velocity.0 * 0.47, -lift);
            self.spin = (self.spin * 0.36
                - arm.0 * contact_fall_speed / (self.height * self.height * 0.55))
                .clamp(-5., 5.);
            self.center.1 -= 0.5;
            return;
        }
        self.pose = Pose::Settling;
        self.spin *= 0.16;
        let slide_speed = (self.velocity.0.abs() - 35.).max(0.) * self.velocity.0.signum();
        self.velocity = ((slide_speed * 0.46).clamp(-540., 540.), 0.);
        self.settle_left = if self.angle.cos() >= 0.78 { 0.18 } else { 0.26 };
        self.support = Some(Support {
            edge,
            local_x: self.center.0 - edge.origin_x,
            samples: VecDeque::new(),
        });
    }

    fn settle(&mut self, dt: f64, screens: &[Rect], surfaces: &[Surface]) -> bool {
        let Some(mut support) = self.support.take() else {
            self.pose = Pose::Falling;
            return false;
        };
        let new_local_x = support.local_x + self.velocity.0 * dt;
        let next = surfaces
            .iter()
            .copied()
            .find(|s| s.id == support.edge.id && s.supports(s.origin_x + new_local_x));
        let Some(edge) = next else {
            self.pose = Pose::Falling;
            return false;
        };
        self.settle_left -= dt;
        self.angle *= (-20. * dt).exp();
        self.velocity.0 *= (-11. * dt).exp();
        let arm = self.extent(self.angle, (0., 1.), 1.);
        let mut x = edge.origin_x + new_local_x;
        if let Some((left, right)) = interval_at(screens, self.center.0, edge.y - 0.5, false) {
            let inset = (self.width * 0.34).min((right - left) / 2.);
            x = x.clamp(left + inset, right - inset);
        }
        self.center = (x, edge.y - arm.1);
        if self.settle_left <= 0. {
            self.attach(edge, x, Pose::Standing);
            return true;
        }
        support.edge = edge;
        support.local_x = x - edge.origin_x;
        self.support = Some(support);
        false
    }

    fn advance(&mut self, dt: f64, screens: &[Rect], surfaces: &[Surface], margin: f64) {
        let previous = self.center;
        let from = self.bottom();
        if self.upright_throw {
            self.spin = (self.spin - 35. * self.angle * dt) * (-9. * dt).exp();
        } else if self.reacted_to_ground {
            self.spin += -14. * self.angle * dt;
        }
        self.spin *= (-(if self.reacted_to_ground { 7. } else { 1.55 }) * dt).exp();
        self.angle = wrap(self.angle + self.spin * dt);
        let y_speed = self.velocity.1;
        self.velocity.1 += GRAVITY * dt;
        self.center = plus(
            previous,
            (self.velocity.0 * dt, (y_speed + self.velocity.1) * 0.5 * dt),
        );

        let wall_side = self.velocity.0.signum();
        let arm = self.extent(
            self.angle,
            (wall_side, 0.),
            if y_speed >= 0. { 0.48 } else { -0.48 },
        );
        let wall_y = previous.1 + arm.1;
        if self.velocity.0 != 0. {
            if let Some((left, right)) = interval_at(screens, previous.0, wall_y, false) {
                let boundary = if wall_side < 0. { left } else { right };
                let limit = boundary - arm.0;
                if wall_side * (self.center.0 - limit) > 0. {
                    self.center.0 = limit;
                    let approach = self.velocity.0;
                    if approach.abs() >= WALL_TUMBLE_SPEED {
                        self.upright_throw = false;
                        self.velocity.0 = -approach * WALL_RESTITUTION;
                        let impulse = self.velocity.0 - approach;
                        self.spin = (self.spin
                            - arm.1 * impulse / (self.height * self.height * 0.15))
                            .clamp(-MAX_SPIN, MAX_SPIN);
                    } else {
                        self.velocity.0 = 0.;
                        self.spin *= 0.25;
                    }
                }
            }
        }

        if let Some((top, _)) = interval_at(screens, previous.1, self.center.0, true) {
            if self.center.1 < top + 8. && self.velocity.1 < 0. {
                self.center.1 = previous.1.min(top + 8.);
                self.velocity.1 = 0.;
            }
        }
        let to = self.bottom();
        let eligible = surfaces.iter().copied().filter(|s| {
            Some(s.id) != self.ignored_edge
                && !(Some(s.id) == self.launch_edge && self.velocity.1 < 0.)
        });
        if let Some(edge) = crossed(eligible, from, to) {
            let fraction = ((edge.y - from.1) / (to.1 - from.1)).clamp(0., 1.);
            let x = from.0 + (to.0 - from.0) * fraction;
            self.impact(edge, x, self.extent(self.angle, (0., 1.), 1.));
        }
        if self.velocity.1 >= 0. {
            self.launch_edge = None;
        }
        if self.ignored_edge.is_some_and(|id| {
            !surfaces
                .iter()
                .any(|s| s.id == id && self.center.1 - self.height / 2. <= s.y + 4.)
        }) {
            self.ignored_edge = None;
        }
        self.recover(screens, screens, margin);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SCREEN: Rect = Rect {
        x: 0.,
        y: 0.,
        width: 1400.,
        height: 900.,
    };
    const FLOOR: Surface = Surface {
        id: SurfaceId::Floor(0),
        left: 0.,
        right: 1400.,
        y: 900.,
        origin_x: 0.,
        can_sit: false,
    };
    const WINDOW: Surface = Surface {
        id: SurfaceId::Window(7),
        left: 250.,
        right: 950.,
        y: 500.,
        origin_x: 250.,
        can_sit: true,
    };
    const MARGIN: f64 = 70.;
    const DT: f64 = 0.016;

    fn body(foot: Point, surfaces: &[Surface]) -> Body {
        Body::new(foot, 192., 288., surfaces)
    }

    fn animate(body: &mut Body, start: f64, steps: usize, surfaces: &[Surface]) {
        for i in 1..=steps {
            body.step(start + i as f64 * DT, DT, &[SCREEN], surfaces, MARGIN);
        }
    }

    fn near(a: Point, b: Point) -> bool {
        (a.0 - b.0).abs() < 0.001 && (a.1 - b.1).abs() < 0.001
    }

    #[test]
    fn head_and_foot_stay_under_the_pointer_and_swing_with_inertia() {
        for (height, upside_down) in [(-104., false), (112., true)] {
            let mut iris = body((500., 590.), &[]);
            let grip = (0., height);
            let start = plus(iris.center(), grip);
            iris.grab(0., start, grip, Some(true));
            for i in 1..180 {
                iris.hand(i as f64 * DT, DT, start, true, &[FLOOR]);
                assert!(near(plus(iris.center(), rotate(grip, iris.angle)), start));
            }
            assert_eq!(iris.angle.cos() < -0.97, upside_down);
            let angle = iris.angle;
            for i in 180..192 {
                let cursor = (start.0 + (i - 179) as f64 * 8., start.1);
                iris.hand(i as f64 * DT, DT, cursor, true, &[FLOOR]);
                assert!(near(plus(iris.center(), rotate(grip, iris.angle)), cursor));
            }
            assert!(wrap(iris.angle - angle).abs() > 0.1);
            let (position, angle, spin) = (iris.center(), iris.angle, iris.spin);
            iris.hand(192. * DT, DT, (start.0 + 300., start.1), false, &[FLOOR]);
            assert_eq!(iris.pose, Pose::Falling);
            assert!(near(iris.center(), position));
            assert_eq!((iris.angle, iris.spin), (angle, spin));
            assert!(iris.velocity.0 > 100.);
        }
    }

    #[test]
    fn gentle_release_lands_on_feet_with_a_short_slide() {
        let mut iris = body((500., 700.), &[]);
        let start = plus(iris.center(), (0., -60.));
        iris.grab(0., start, (0., -60.), None);
        for i in 1..=8 {
            iris.hand(i as f64 * DT, DT, start, true, &[FLOOR]);
        }
        iris.hand(9. * DT, DT, (start.0 + 40., start.1), false, &[FLOOR]);
        assert_eq!(iris.velocity, (0., 0.));
        assert_eq!(iris.center().0, 500.);
        animate(&mut iris, 9. * DT, 90, &[FLOOR]);
        assert_eq!(iris.pose, Pose::Standing);
        assert!(near(iris.foot(), (500., 900.)));

        iris = body((500., 895.), &[]);
        iris.velocity = (500., 105.);
        iris.step(0.06, 0.06, &[SCREEN], &[FLOOR], MARGIN);
        let x_at_impact = iris.center().0;
        assert_eq!(iris.pose, Pose::Settling);
        animate(&mut iris, 0.06, 30, &[FLOOR]);
        assert_eq!(iris.pose, Pose::Standing);
        assert!(iris.center().0 > x_at_impact + 2. && iris.center().0 < x_at_impact + 30.);
    }

    #[test]
    fn torso_grip_stays_upright_until_three_strong_alternating_strokes() {
        let run = |deltas: &[f64]| {
            let mut iris = body((700., 540.), &[]);
            let grip = (32., 30.);
            let mut cursor = plus(iris.center(), grip);
            iris.grab(0., cursor, grip, None);
            for (i, dx) in deltas.iter().enumerate() {
                cursor.0 += dx;
                iris.hand((i + 1) as f64 * DT, DT, cursor, true, &[]);
                assert!(near(plus(iris.center(), rotate(grip, iris.angle)), cursor));
            }
            let (angle, spin) = (iris.angle, iris.spin);
            let release = (deltas.len() + 1) as f64 * DT;
            iris.hand(release, DT, cursor, false, &[]);
            assert_eq!((iris.angle, iris.spin), (angle, spin));
            (iris, release)
        };
        for deltas in [
            vec![28.; 8],
            vec![-28.; 8],
            vec![200.],
            [3., -3.].repeat(16),
        ] {
            let (mut iris, release) = run(&deltas);
            assert!(iris.upright_throw);
            assert!(iris.angle.abs() < 0.16);
            animate(&mut iris, release, 12, &[FLOOR]);
            assert!(iris.angle.abs() < 0.16);
        }
        for direction in [-1., 1.] {
            let deltas: Vec<_> = [30.; 9]
                .into_iter()
                .chain([-30.; 9])
                .chain([30.; 10])
                .map(|dx| dx * direction)
                .collect();
            let (iris, _) = run(&deltas);
            assert!(!iris.upright_throw);
            assert!(iris.angle.abs() > 0.5 && iris.spin.abs() > 4.);
        }
    }

    #[test]
    fn feet_first_slide_scales_with_speed_and_keeps_the_contact_height() {
        let slide = |speed| {
            let mut iris = body((600., 900.), &[]);
            iris.velocity = (speed, 250.);
            iris.impact(FLOOR, 600., iris.extent(0., (0., 1.), 1.));
            for i in 1..=16 {
                animate(&mut iris, (i - 1) as f64 * DT, 1, &[FLOOR]);
                assert_eq!(iris.bottom().1, FLOOR.y);
            }
            assert_eq!(iris.pose, Pose::Standing);
            iris.foot().0 - 600.
        };
        assert_eq!(slide(30.), 0.);
        assert!(slide(450.) > 12.);
        assert!((35. ..55.).contains(&slide(1600.)));
    }

    #[test]
    fn sideways_landing_rebounds_once_then_rights_itself() {
        let mut iris = body((540., 700.), &[]);
        iris.angle = PI / 2.;
        iris.velocity = (180., 330.);
        let mut rebounds = 0;
        for i in 1..400 {
            let down = iris.velocity.1 > 0.;
            iris.step(i as f64 * DT, DT, &[SCREEN], &[FLOOR], MARGIN);
            if down && iris.velocity.1 < 0. {
                rebounds += 1;
            }
        }
        assert_eq!(rebounds, 1);
        assert_eq!(iris.angle, 0.);
        assert_eq!(iris.pose, Pose::Standing);
    }

    #[test]
    fn weak_wall_contact_slides_and_strong_contact_spins_by_contact_side() {
        let mut weak = body((65., 350.), &[]);
        weak.velocity = (-300., 100.);
        weak.step(0.08, 0.08, &[SCREEN], &[], MARGIN);
        assert_eq!(weak.velocity.0, 0.);
        assert!(weak.velocity.1 > 100. && weak.angle.abs() < 0.001);

        let spin = |left: bool| {
            let mut iris = body((if left { 82. } else { 1318. }, 350.), &[]);
            iris.velocity = (if left { -1550. } else { 1550. }, 100.);
            iris.step(0.07, 0.07, &[SCREEN], &[], MARGIN);
            assert!(if left {
                iris.velocity.0 > 0.
            } else {
                iris.velocity.0 < 0.
            });
            assert!(iris.angle.abs() > 0.1);
            let cursor = iris.center();
            iris.grab(0.07, cursor, (0., 0.), None);
            assert_eq!(iris.pose, Pose::Held);
            iris.spin
        };
        assert!(spin(true) * spin(false) < 0.);
    }

    #[test]
    fn shared_offset_seam_is_open_and_external_edge_is_solid() {
        let left = Rect {
            x: -1200.,
            y: 110.,
            width: 1200.,
            height: 800.,
        };
        let screens = [left, SCREEN];
        let mut iris = body((-100., 500.), &[]);
        iris.velocity = (1500., 0.);
        iris.step(0.10, 0.10, &screens, &[], MARGIN);
        assert!(iris.center().0 > 0. && iris.velocity.0 > 0.);

        iris = body((90., 190.), &[]);
        iris.velocity = (-1500., 0.);
        iris.step(0.10, 0.10, &screens, &[], MARGIN);
        assert!(iris.center().0 > 0. && iris.velocity.0 > 0.);
    }

    #[test]
    fn seat_pull_and_pass_through_are_distinct() {
        let edges = [WINDOW, FLOOR];
        let apply_gesture = |pull| {
            let mut iris = body((550., WINDOW.y), &edges);
            let start = iris.center();
            iris.grab(0., start, (0., 0.), None);
            let cursor = (start.0, start.1 + pull);
            for i in 1..=15 {
                iris.hand(i as f64 * DT, DT, cursor, true, &edges);
            }
            iris.hand(16. * DT, DT, cursor, false, &edges);
            iris
        };
        let seated = apply_gesture(33.);
        assert_eq!(seated.pose, Pose::Sitting);
        assert_eq!(seated.tracked_window(), Some(7));
        let mut passes = apply_gesture(95.);
        assert_eq!(passes.pose, Pose::Falling);
        assert!(passes.bottom().1 > WINDOW.y + PASS_PULL);
        animate(&mut passes, 16. * DT, 110, &edges);
        assert_eq!(passes.pose, Pose::Standing);
        assert_eq!(passes.foot().1, FLOOR.y);
    }

    #[test]
    fn short_floor_press_lies_with_or_without_a_bottom_taskbar() {
        for (y, can_sit) in [(854., true), (900., false)] {
            let floor = Surface {
                y,
                can_sit,
                ..FLOOR
            };
            let mut iris = body((530., y), &[floor]);
            let start = iris.center();
            iris.grab(0., start, (0., 0.), None);
            let pressed = (start.0, start.1 + 28.);
            for i in 1..=7 {
                iris.hand(i as f64 * DT, DT, pressed, true, &[floor]);
            }
            iris.hand(8. * DT, DT, pressed, false, &[floor]);
            assert_eq!(iris.pose, Pose::Lying);
            assert_eq!(iris.foot().1, y);
        }

        let taskbar = Surface {
            y: 854.,
            can_sit: true,
            ..FLOOR
        };
        let mut released = body((530., taskbar.y), &[taskbar]);
        let start = released.center();
        released.grab(0., start, (0., 0.), None);
        released.hand(DT, DT, start, false, &[taskbar]);
        animate(&mut released, DT, 30, &[taskbar]);
        assert_eq!(released.pose, Pose::Standing);
    }

    #[test]
    fn every_supported_pose_tracks_the_window_and_loses_the_removed_edge() {
        let moved = Surface {
            left: 354.,
            right: 1054.,
            y: 487.,
            origin_x: 354.,
            ..WINDOW
        };
        for pose in [Pose::Standing, Pose::Sitting, Pose::Lying] {
            let mut iris = body((520., WINDOW.y), &[WINDOW, FLOOR]);
            if pose != Pose::Standing {
                iris.rest(Pose::Sitting);
            }
            if pose == Pose::Lying {
                iris.rest(Pose::Lying);
            }
            iris.step(DT, DT, &[SCREEN], &[moved, FLOOR], MARGIN);
            assert_eq!(iris.pose, pose);
            assert!(near(iris.foot(), (624., 487.)));
            let lowered = Surface { y: 529., ..moved };
            iris.step(2. * DT, DT, &[SCREEN], &[lowered, FLOOR], MARGIN);
            assert_eq!(iris.pose, pose);
            assert!(near(iris.foot(), (624., 529.)));
            if pose == Pose::Lying {
                iris.rest(Pose::Standing);
                assert_eq!(iris.pose, Pose::Standing);
                assert_eq!(iris.tracked_window(), Some(7));
            }
            iris.step(3. * DT, DT, &[SCREEN], &[FLOOR], MARGIN);
            assert_eq!(iris.pose, Pose::Falling);
            animate(&mut iris, 3. * DT, 90, &[FLOOR]);
            assert_eq!(iris.pose, Pose::Standing);
            assert_eq!(iris.foot().1, FLOOR.y);
        }
    }

    #[test]
    fn window_anchor_survives_when_the_avatar_center_leaves_the_screen() {
        let high = Surface { y: 80., ..WINDOW };
        let mut iris = body((520., high.y), &[high, FLOOR]);
        assert!(iris.center().1 < SCREEN.y);
        iris.recover(&[SCREEN], &[SCREEN], MARGIN);
        let lowered = Surface { y: 290., ..WINDOW };
        iris.step(DT, DT, &[SCREEN], &[lowered, FLOOR], MARGIN);
        assert_eq!(iris.pose, Pose::Standing);
        assert!(near(iris.foot(), (520., 290.)));
    }

    #[test]
    fn resting_on_the_floor_only_sits_above_a_bottom_taskbar() {
        for (y, can_sit) in [(854., true), (900., false)] {
            let floor = Surface {
                y,
                can_sit,
                ..FLOOR
            };
            let mut iris = body((530., y), &[floor]);
            iris.rest(Pose::Sitting);
            assert_eq!(iris.pose, if can_sit { Pose::Sitting } else { Pose::Lying });
            iris.rest(Pose::Lying);
            assert_eq!(iris.pose, Pose::Lying);
            iris.rest(Pose::Standing);
            assert_eq!(iris.pose, Pose::Standing);
            assert_eq!(iris.foot().1, y);
        }
    }

    #[test]
    fn window_only_launches_after_sustained_upward_motion() {
        let move_with = |delta: fn(usize) -> f64| {
            let mut iris = body((520., WINDOW.y), &[WINDOW, FLOOR]);
            let mut latest = WINDOW;
            for i in 1..=8 {
                latest.y = WINDOW.y + delta(i);
                iris.step(i as f64 * DT, DT, &[SCREEN], &[latest, FLOOR], MARGIN);
                if iris.pose == Pose::Falling {
                    break;
                }
            }
            (iris, latest)
        };
        assert_eq!(move_with(|i| -(i as f64) * 2.).0.pose, Pose::Standing);
        assert_eq!(
            move_with(|i| if i > 4 { -240. } else { 0. }).0.pose,
            Pose::Standing
        );
        assert_eq!(
            move_with(|i| if i > 4 { -80. } else { 0. }).0.pose,
            Pose::Standing
        );
        let (mut iris, lifted) = move_with(|i| -(i as f64) * 22.);
        assert_eq!(iris.pose, Pose::Falling);
        assert!(iris.velocity.1 < 0. && iris.velocity.1 >= -WINDOW_MAX_IMPULSE);
        animate(&mut iris, 0.14, 4, &[lifted, FLOOR]);
        assert_eq!(iris.pose, Pose::Falling);
        animate(&mut iris, 0.22, 100, &[lifted, FLOOR]);
        assert_eq!(iris.pose, Pose::Standing);
    }

    #[test]
    fn rapid_window_updates_move_anchor_before_the_next_speed_sample() {
        let run = |dy| {
            let mut iris = body((520., WINDOW.y), &[WINDOW, FLOOR]);
            for i in 1..=24 {
                let dx = f64::from(i) * 2.;
                let edge = Surface {
                    left: WINDOW.left + dx,
                    right: WINDOW.right + dx,
                    y: WINDOW.y + f64::from(i) * dy,
                    origin_x: WINDOW.origin_x + dx,
                    ..WINDOW
                };
                iris.step(f64::from(i) * 0.004, 0.004, &[SCREEN], &[edge, FLOOR], MARGIN);
                if iris.pose == Pose::Falling {
                    break;
                }
                assert!(near(iris.foot(), (520. + dx, edge.y)));
            }
            iris
        };
        assert_eq!(run(2.).pose, Pose::Standing);
        assert_eq!(run(-1.).pose, Pose::Standing);
        assert_eq!(run(-5.).pose, Pose::Falling);
    }
}
