use super::V;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Default, Clone, Copy)]
struct Spring {
    x: f32,
    v: f32,
}
impl Spring {
    fn seek(&mut self, goal: f32, w: f32, damping: f32, dt: f32) {
        self.v += ((goal - self.x) * w * w - 2. * damping * w * self.v) * dt;
        self.x += self.v * dt;
    }
}
#[derive(Default, Clone, Copy)]
struct Node {
    p: V,
    v: V,
}

mod eyelids;
mod face;
pub(super) use eyelids::Look;
pub(super) use face::Eye;

#[derive(Default)]
struct Expression {
    lift: Spring,
    lead: Spring,
    retreat: Spring,
    folds: [Spring; 6],
    heart: Spring,
    heart_time: f32,
    heart_cooldown: f32,
    gentle_release: f32,
}

#[derive(Default, Clone, Copy)]
pub(super) struct Gesture {
    pub lean: f32,
    pub stretch: f32,
    pub relief: f32,
    pub thought: f32,
    pub petal: f32,
}

#[derive(Default, Clone, Copy)]
pub struct Input {
    pub menu: bool,
    pub traits: super::habits::Traits,
    pub gaze: V,
    pub near: f32,
    pub motion: f32,
    pub grip: Option<V>,
    pub velocity: V,
    /// Platform acceleration in body radii per second squared, in screen coordinates.
    pub acceleration: V,
    pub impact: V,
    /// One-shot rotation in screen space, never a spring target.
    pub(super) spin: f32,
    pub airborne: bool,
    pub voice: f32,
    pub(super) iris: super::dialogue::Cue,
    pub busy: bool,
    pub reduced: bool,
    pub rest: f32,
    pub huddle: bool,
    pub explore: f32,
    pub inspect_target: Option<V>,
    pub balance: f32,
    pub crouch: f32,
    pub working: bool,
    pub idle_seconds: f32,
    pub work_load: f32,
    pub low_battery: bool,
    pub ambient_rest: f32,
    pub ambient_reaction: bool,
    pub returning_user: bool,
    pub(super) ambient_gaze: V,
    pub(super) ambient_lift: f32,
    pub lift: f32,
    pub initiative: f32,
    pub(super) gesture: Gesture,
    pub dance: super::music::Pose,
}

#[derive(Default)]
pub struct Life {
    seed: u64,
    energy: f32,
    comfort: f32,
    jostle: f32,
    stretch_out: Spring,
    warm: Spring,
    delight: Spring,
    shy: Spring,
    squint: Spring,
    pondering: Spring,
    wide: Spring,
    pub tint: V,
    expression: Expression,
    pub(super) eyes: [Eye; 2],
    pub(super) blush: f32,
    pub(super) core_offset: V,
    pub(super) core_squash: f32,
    pub(super) core_roll: f32,
    core_lag: [Spring; 2],
    dance_shift: V,
    dance_velocity: V,
    dance_rotation: V,
    dance_angular_velocity: V,
    pub(super) heart: f32,
    pub(super) fold: [f32; 6],
    pub cradle: f32,
    pub(super) sleep_cover: f32,
    pub launch_bias: f32,
    quiet: f32,
    doze_at: f32,
    stir_at: f32,
    curiosity: Spring,
    pull: V,
    pin: V,
    next: f32,
    look: V,
    bias: f32,
    interest: f32,
    pace: f32,
    breath: f32,
    period: f32,
    lids: eyelids::Eyelids,
    startle: f32,
    reward: f32,
    busy: bool,
    attention: f32,
    habituation: f32,
    distraction: f32,
    fixation: V,
    refocus: f32,
    nod: Spring,
    nest: f32,
    sleep_lean: Spring,
    cover: Spring,
    cover_target: f32,
    bud: Spring,
    bud_time: f32,
    pub(super) bud_amount: f32,
    stir: f32,
    twitch: Spring,
    active_for: f32,
    was_held: bool,
    gaze: [Spring; 2],
    sleep: Spring,
    nap: Spring,
    tilt: Spring,
    stretch: Spring,
    yaw: Spring,
    petals: [Spring; 6],
    tips: [Spring; 6],
    posture: Spring,
    intent: [f32; 6],
    pub bend: [f32; 6],
    nodes: [Node; 9],
    prev: V,
    carry: Spring,
    speech: Spring,
    dialogue: super::dialogue::Dialogue,
    engaged: bool,
    pub angle: f32,
    pub height: f32,
    pub turn: f32,
    pub pitch: f32,
    pub opening: [f32; 6],
}
impl Life {
    #[cfg(test)]
    pub(super) fn for_preview(right: bool) -> Self {
        let mut life = Self::new();
        life.seed = if right { 1 } else { 0xace5_d139_4672_925b };
        life
    }

    pub(super) fn end_preview(&mut self) {
        self.lids.cancel();
        self.bud_time = 0.;
        self.expression.heart_time = 0.;
        self.reward = 0.;
    }

    pub(super) fn preview_heart(&mut self) {
        self.answer();
        self.expression.heart_time = 0.52;
    }

    // Let the petals unfold before spending a short blink on closed eyes.
    pub(super) fn prepare_look_preview(&mut self) -> bool {
        self.quiet = 0.;
        self.awake() > 0.98
    }

    pub fn new() -> Self {
        Self {
            seed: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos() as u64
                | 1,
            energy: 0.84,
            comfort: 0.76,
            period: 4.2,
            pace: 1.,
            next: 1.5,
            height: 1.,
            stretch: Spring { x: 1., v: 0. },
            ..Self::default()
        }
    }
    pub(super) fn rand(&mut self) -> f32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        (self.seed >> 40) as f32 / 16777216.
    }
    pub fn wake(&mut self) {
        self.quiet = 0.;
        self.startle = 0.65;
        self.next = 0.18;
    }
    pub fn answer(&mut self) {
        self.reward = 1.;
        self.quiet = 0.;
    }

    /// Briefly curl into a bud, then unfold. Repeated requests extend the pose.
    pub(super) fn curl_bud(&mut self, seconds: f32) {
        self.bud_time = self.bud_time.max(seconds.clamp(0.5, 12.));
        self.active_for = self.active_for.max(0.5);
    }
    pub(super) fn energy(&self) -> f32 {
        self.energy
    }
    pub(super) fn sleep_side(&self) -> f32 {
        self.sleep_lean.x * self.sleep.x
    }
    pub(super) fn ready(&self) -> bool {
        self.awake_for_music() && self.quiet < self.doze_at + 1.
    }
    pub(super) fn awake_for_music(&self) -> bool {
        self.sleep.x < 0.08
            && self.nap.x < 0.08
            && self.jostle < 0.36
            && self.bud_time == 0.
            && self.bud_amount < 0.08
    }
    pub(super) fn hear_rhythm(&mut self) {
        // Music can catch her as she drifts off, without a startled wake.
        if self.sleep.x < 0.72 && self.bud_time == 0. && self.quiet > 0. {
            self.quiet = 0.;
        }
    }
    pub(super) fn inquisitive(&self) -> f32 {
        (self.curiosity.x * 0.68 + self.energy * 0.33 + 0.38 * (1. - self.comfort)).clamp(0., 1.)
    }
    pub(super) fn takeoff(&mut self) {
        self.energy = (self.energy - 0.106).max(0.);
        self.stretch.v += 1.36;
        self.active_for = 1.;
    }
    pub(super) fn settle(&mut self) {
        self.comfort = (self.comfort + 0.24).min(1.);
        self.reward = 0.36 + 0.44 * self.rand();
    }
    pub(super) fn finish_roll(&mut self, side: f32) {
        self.stretch.v -= 1.12;
        self.tilt.v += side * 0.97;
        self.active_for = 0.58;
        if !self.engaged && self.awake() > 0.8 {
            self.reward = self.reward.max(0.52);
            self.start_look(Look::Soft, side);
        }
    }
    pub fn interval(&self, motion: bool) -> u32 {
        if !motion {
            return 100;
        }
        if self.active_for > 0.
            || self.bud.v.abs() > 0.06
            || self.expression.heart_time > 0.
            || self.expression.heart.v.abs() > 0.1
            || self.delight.v.abs() > 0.16
            || self.lids.animating()
            || self.gaze.iter().any(|g| g.v.abs() > 0.13)
            || self.carry.v.abs() > 0.05
            || self.nap.v.abs() > 0.025
            || self.tilt.v.abs() > 0.12
            || self.stretch.v.abs() > 0.06
            || self.petals.iter().any(|p| p.v.abs() > 0.22)
        {
            return 16;
        }
        if self.sleep.x > 0.97 {
            return 125;
        }
        if self.quiet > 7. && self.next > 0.3 {
            64
        } else {
            36
        }
    }

    pub fn update(&mut self, dt: f32, i: Input) {
        let dt = dt.min(0.16);
        let engaged = i.busy || i.iris.engaged();
        if engaged && !self.engaged {
            self.wake();
            self.bud_time = 0.;
        }
        self.engaged = engaged;
        self.dialogue.update(dt, i.iris, i.voice);
        self.bud_time = (self.bud_time - dt).max(0.);
        let held = i.grip.is_some();
        let just_released = !held && self.was_held;
        if held {
            self.bud_time = 0.;
        }
        let bud = f32::from(i.huddle || self.bud_time > 0.);
        let contact = i.impact.len();
        let excite = (i.motion * i.near).min(1.);
        let nature = i.traits;
        let gesture = i.gesture;
        let agency = (i.initiative
            * (1. - i.work_load * 0.55)
            * if i.working { 0.45 } else { 1. }
            * (1. + 0.21 * nature.curious - 0.09 * nature.calm))
            .min(1.);
        let springiness = 1. + 0.15 * nature.playful - 0.1 * nature.calm;
        let stress = if held {
            (i.velocity - self.prev).len().min(2.) * 0.034
        } else {
            0.
        };
        self.jostle =
            (self.jostle * (-dt * 0.74).exp() + stress + 0.34 * (contact - 0.48).max(0.)).min(1.25);
        self.energy = (self.energy
            + dt * (self.sleep.x * 0.021 + (0.55 - self.energy) * 0.024 - 0.012 * self.jostle))
            .clamp(0.12, 1.);
        self.comfort = (self.comfort
            + dt * (self.sleep.x * 0.02 - 0.0024 + 0.075 * gesture.relief)
            - stress * 0.08)
            .clamp(0.1, 1.);
        if held && !self.was_held {
            self.reward = (0.44 + 0.16 * nature.playful) * self.comfort;
        }
        if just_released && self.prev.len() < 0.65 && self.shy.x > 0.45 {
            self.reward = self.reward.max(0.52 * self.comfort);
        }
        let expression = &mut self.expression;
        expression.heart_cooldown = (expression.heart_cooldown - dt).max(0.);
        expression.heart_time = (expression.heart_time - dt).max(0.);
        expression.gentle_release = (expression.gentle_release - dt).max(0.);
        if i.menu || i.reduced || held || engaged || contact > 0.55 {
            expression.gentle_release = 0.;
            expression.heart_time = 0.;
        } else {
            // Use the existing random state without consuming a habit or blink draw.
            if self.was_held
                && self.prev.len() < 0.42
                && self.shy.x > 0.56
                && self.comfort > 0.62
                && expression.heart_cooldown == 0.
                && (self.seed >> 32) & 7 == 0
            {
                expression.gentle_release = 0.65;
            }
            if !i.airborne && expression.gentle_release > 0. {
                expression.gentle_release = 0.;
                expression.heart_time = 0.52;
                expression.heart_cooldown = 120.;
            }
        }
        if i.explore != 0. {
            self.active_for = 0.6;
        }
        // Fixate briefly rather than following every mouse sample. Sustained
        // motion loses salience; a return after a pause renews interest.
        self.active_for = (self.active_for - dt).max(0.);
        self.distraction -= dt;
        self.refocus -= dt;
        self.habituation =
            (self.habituation + dt * if excite > 0.08 { 0.24 } else { -0.19 }).clamp(0., 1.);
        if self.distraction <= 0. && self.habituation > 0.72 && self.attention > 0.28 {
            self.distraction = 0.82 + self.rand() * 2.2;
            self.next = 0.;
        }
        let stimulus = if self.distraction > 0. {
            0.
        } else {
            (excite * 2.7).min(1.) * (1. - self.habituation * 0.81)
        };
        self.attention = (self.attention
            * (-dt
                * if self.distraction > 0. {
                    4.2
                } else {
                    0.95 - 0.22 * nature.curious
                })
            .exp())
        .max(stimulus);
        if held || (self.refocus <= 0. && stimulus > 0.07) {
            self.fixation = i.gaze;
            self.refocus = 0.048 + 0.12 * self.rand();
        }
        if stimulus > 0.1
            || contact > 0.05
            || held != self.was_held
            || i.busy != self.busy
            || i.voice > 0.08
        {
            self.active_for = 0.75;
        }
        if held != self.was_held
            || i.busy != self.busy
            || contact > 0.2
            || (excite > 0.6 && self.quiet > 4.)
        {
            self.wake();
        }
        if self.busy
            && !i.busy
            && !engaged
            && i.iris.tender == 0.
            && i.iris.serious == 0.
            && i.iris.worried == 0.
            && i.iris.tired == 0.
        {
            self.answer()
        }
        self.busy = i.busy;
        self.was_held = held;
        if held || engaged || i.airborne || excite > 0.08 || i.voice > 0.14 || i.returning_user {
            self.quiet = 0.
        } else if i.dance.content < 0.1 {
            self.quiet += dt
        }
        self.reward *= (-dt * 1.35).exp();
        self.startle *= (-dt * 3.2).exp();
        if self.stir_at == 0. || self.quiet >= self.stir_at {
            if self.stir_at > 0. {
                // Sometimes only half-open the eyes, then drift back off.
                self.quiet = 8. + self.rand() * 42.;
                self.next = 0.;
            }
            self.doze_at = 23. + self.energy * 26. + self.rand() * 42.;
            self.stir_at = self.doze_at + 58. + self.rand() * 155.;
        }
        self.next -= dt;
        // Correlated attention spans. Often keep watching the same place without moving.
        if self.next <= 0. {
            let linger = self.rand()
                < 0.42 + 0.12 * nature.calm + 0.09 * nature.comfort - 0.09 * nature.curious;
            let energy = (1. - self.quiet / (self.doze_at + 24.)).clamp(0.12, 1.)
                * (0.46 + 0.54 * self.energy);
            let span = self.rand();
            if !linger && agency > 0.3 && self.sleep.x < 0.65 {
                self.active_for = 0.7;
            }
            self.next = if linger {
                3. + span * 9.
            } else {
                0.45 + span * span * 5.
            };
            self.pace = (0.55 + self.rand() * 0.9) * springiness;
            let side = 2. * self.rand() - 1.;
            self.bias = (0.62 * self.bias + side * 0.48 + 0.065 * nature.lean).clamp(-1., 1.);
            self.interest = energy * self.rand() * if linger { 0.18 } else { 1. };
            // Keep a trace of the previous fold. Only a few lobes lead
            // each shift of attention, the others settle at their own rate.
            for k in 0..6 {
                if self.rand() < 0.38 {
                    let change = (self.rand() - 0.5) * 0.43;
                    self.intent[k] = (self.intent[k] * 0.55 + change).clamp(-0.25, 0.25);
                }
            }
            if !linger {
                let target = V(side, self.rand() * 1.25 - 0.8, 0.);
                self.look = self.look * 0.32 + target * 0.68;
            }
        }
        self.breath += dt * std::f32::consts::TAU / self.period;
        if self.breath > std::f32::consts::TAU {
            self.breath -= std::f32::consts::TAU;
            self.period = 3.1 + self.rand() * 1.9 + self.sleep.x * 1.8;
        }
        self.update_lids(dt, &i);
        let active = if i.reduced { 0. } else { 1. };
        // The tips follow the moving core with their own springs. Smooth and
        // bound the velocity so frame timing and pose changes cannot kick them.
        let shift = V(i.dance.shift[0], i.dance.shift[1], i.dance.shift[2]);
        let rotation = V(i.dance.roll, i.dance.yaw, i.dance.pitch);
        let blend = 1. - (-dt * 12.).exp();
        let inverse_dt = 1. / dt.max(0.001);
        let velocity = ((shift - self.dance_shift) * inverse_dt).limit(2.);
        let angular = ((rotation - self.dance_rotation) * inverse_dt).limit(2.);
        self.dance_velocity = self.dance_velocity + (velocity - self.dance_velocity) * blend;
        self.dance_angular_velocity =
            self.dance_angular_velocity + (angular - self.dance_angular_velocity) * blend;
        self.dance_shift = shift;
        self.dance_rotation = rotation;
        let dance_lag = if i.menu || held || i.airborne || engaged {
            0.
        } else {
            active
        };
        // Quiet stretches in familiar places and usually restful periods
        // encourage an earlier nap. A requested rest always takes precedence.
        let nap_at = self.doze_at
            * if i.low_battery { 0.66 } else { 1. }
            * (1. - 0.23 * nature.rest - 0.16 * nature.comfort - 0.09 * nature.calm)
                .clamp(0.65, 1.32);
        let ambient_rest = if held || engaged || i.voice > 0.14 {
            0.
        } else {
            i.ambient_rest
        };
        let tired = ((self.quiet - nap_at) / 36.)
            .clamp(0., 1.)
            .max(i.rest)
            .max(ambient_rest);
        let focus = if held {
            0.88
        } else {
            self.attention * (0.6 + 0.4 * i.near)
        };
        let mut target = self.look * (1. - focus) * self.interest * agency + self.fixation * focus;
        target = target + i.ambient_gaze * (0.54 * (1. - focus));
        if i.ambient_lift > 0.01 || i.returning_user {
            self.active_for = self.active_for.max(0.35);
        }
        // Pick a resting side once, with occasional unhurried shifts in sleep.
        if tired > 0.01 && self.nest == 0. {
            let side = if self.rand() < 0.5 { -1. } else { 1. };
            self.nest = side * (0.74 + 0.26 * self.rand());
            self.sleep_lean.x = self.nest;
            self.sleep_lean.v = 0.;
            self.cover_target = 1.9 + 0.10 * self.rand();
            self.stir = 24. + 32. * self.rand();
        } else if tired == 0. && self.sleep.x < 0.005 {
            self.nest = 0.;
        }
        if self.nap.x > 0.88 && tired > 0.88 && !i.huddle {
            self.stir -= dt;
            if self.stir <= 0. {
                let choice = self.rand();
                self.cover_target = if choice < 0.18 {
                    0.15 + 0.25 * self.rand()
                } else if choice < 0.45 {
                    1.78 + 0.22 * self.rand()
                } else {
                    0.84 + 0.32 * self.rand()
                };
                let side = self.nest.signum() * if self.rand() < 0.28 { -1. } else { 1. };
                self.nest = side * (0.74 + 0.26 * self.rand());
                self.twitch.v = (self.rand() - 0.5) * 0.85;
                self.stir = 30. + 42. * self.rand();
                self.active_for = 3.8;
            }
        }
        let dialogue = &self.dialogue;
        let present = if held || i.airborne || i.menu {
            0.
        } else {
            active
        };
        let attend = present * dialogue.listen;
        let speaking = present * dialogue.speak;
        let accent = present * dialogue.syllable;
        let attention = (attend + speaking).min(1.);
        if i.busy {
            target = target * 0.35 + V(self.bias * 0.5, -0.52, 0.)
        } else {
            target = target * (1. - 0.84 * attention)
                + V(
                    -0.15 * attend + 0.13 * dialogue.playful,
                    -0.22 * attend - 0.10 * speaking,
                    0.,
                );
        }
        if let Some(direction) = i.inspect_target {
            target = direction.limit(1.) * 0.76;
        } else if i.explore != 0. {
            target = V(0.68 * i.explore, 0.19 - i.crouch * 0.45, 0.);
        }
        if i.menu {
            target = i.gaze;
        }
        let bashful = if held && i.velocity.len() < 0.55 && self.jostle < 0.3 {
            0.84
        } else if self.habituation > 0.53 && i.near > 0.74 {
            0.56
        } else {
            0.
        };
        target =
            target * (1. - self.shy.x * 0.78) + V(-self.fixation.0 * 0.55, 0.51, 0.) * self.shy.x;
        let speed = i.velocity.limit(7.);
        let acceleration = (speed - self.prev).limit(if held || just_released { 1.35 } else { 3. });
        self.prev = speed;
        let platform_acceleration = i.acceleration.limit(80.) * active;
        let n = (dt * 120.).ceil().max(1.) as usize;
        let h = dt / n as f32;
        let breath = self.breath.sin() * active;
        let idle = active * (1. - self.sleep.x);
        // The core carries more mass than the tips. Give it a slower response
        // to changes in motion, with a small impulse at contact.
        self.core_lag[0].v -= active * (0.32 * acceleration.0 + 0.85 * i.impact.0);
        self.core_lag[1].v -= active * (0.32 * acceleration.1 + 0.85 * i.impact.1);
        // An impact travels from the nearest petal through the crown.
        for (k, tip) in self.tips.iter_mut().enumerate() {
            let side = [-0.8, 0.12, 0.85, -0.97, 0.78, -0.2][k];
            let top = if k < 3 { -1. } else { 1. };
            let impulse = (i.impact.0 * side + i.impact.1 * top).max(0.);
            tip.v -=
                active * (0.23 * acceleration.0 + side * (impulse * 1.65 + 0.12 * acceleration.1));
            self.petals[k].v += active * (impulse * 2.35 - acceleration.1 * 0.19 * top);
        }
        for _ in 0..n {
            self.carry.seek(f32::from(held), 17., 1., h);
            self.bud
                .seek(bud, if bud > self.bud.x { 4.8 } else { 3.4 }, 0.96, h);
            self.delight.seek(
                (self.reward * (1.52 + 0.26 * nature.playful))
                    .max(gesture.relief * 0.85)
                    .max(i.iris.joy * (0.32 + 0.58 * dialogue.smile_hold.min(1.))),
                10.,
                0.88,
                h,
            );
            self.shy.seek(
                (bashful + present * dialogue.tender * 0.45).min(1.),
                4.1,
                0.91,
                h,
            );
            self.squint.seek(
                (self.jostle - 0.2).max(dialogue.serious * 0.68),
                7.,
                0.83,
                h,
            );
            self.pondering
                .seek(if i.busy { 1. } else { gesture.thought }, 5.6, 0.87, h);
            self.wide.seek(
                (self.startle * 1.74
                    + i.voice * 0.24
                    + 0.42 * attend
                    + 0.60 * dialogue.response
                    + 0.75 * dialogue.pause)
                    .min(1.),
                16.,
                0.82,
                h,
            );
            self.warm.seek(
                (self.delight.x + 0.7 * self.shy.x + 0.23 * self.speech.x).min(1.),
                3.8,
                0.94,
                h,
            );
            self.stretch_out.seek(gesture.stretch, 5.2, 0.79, h);
            self.posture.seek(
                self.bias * agency * (1. - attention),
                2.4 * self.pace,
                0.91,
                h,
            );
            self.sleep
                .seek(tired, if tired > self.sleep.x { 2.1 } else { 8. }, 0.98, h);
            // A bud closes its lids independently of the slower sleep pose.
            let nap = tired * (1. - self.bud.x.clamp(0., 1.));
            self.nap
                .seek(nap, if nap > self.nap.x { 2.1 } else { 8. }, 0.98, h);
            self.sleep_lean.seek(self.nest, 1.9, 0.99, h);
            let settled = ((self.nap.x - 0.36) / 0.64).clamp(0., 1.);
            let settled = settled * settled * (3. - 2. * settled);
            self.cover.seek(self.cover_target * settled, 2.1, 0.98, h);
            self.curiosity.seek(
                (self.interest * agency
                    + focus * 0.6
                    + i.explore.abs() * 0.43
                    + 0.28 * f32::from(i.inspect_target.is_some()))
                .min(1.)
                    * idle,
                2.7 * self.pace,
                0.82,
                h,
            );
            self.speech.seek(i.voice, 19., 0.76, h);
            self.twitch.seek(0., 3.8, 0.64, h);
            let rate = if i.menu {
                38.
            } else if focus > 0.3 {
                24.
            } else {
                10. * self.pace
            };
            let gaze_motion = if i.menu { 1. } else { idle };
            self.gaze[0].seek(target.0 * gaze_motion, rate, 0.83, h);
            self.gaze[1].seek(target.1 * gaze_motion, rate * 0.86, 0.88, h);
            let x = self.gaze[0].x;
            let expression = &mut self.expression;
            let body_motion = if i.menu || i.airborne { 0. } else { active };
            expression.lead.seek(
                (x + 1.5 * gesture.lean).clamp(-1.5, 1.5) * body_motion,
                7.6,
                0.93,
                h,
            );
            expression.lift.seek(
                (0.32 * focus
                    + 0.24 * self.curiosity.x
                    + 0.54 * self.wide.x
                    + 0.31 * self.delight.x
                    + 0.38 * attend
                    + 0.26 * speaking
                    + 0.32 * accent
                    + i.ambient_lift
                    - 0.25 * self.gaze[1].x)
                    .clamp(-0.2, 1.)
                    * body_motion,
                7.1,
                0.89,
                h,
            );
            expression.retreat.seek(
                (0.38 * self.shy.x + 0.48 * f32::from(i.huddle)).clamp(0., 1.) * body_motion,
                if self.sleep.x > 0.5 { 3.9 } else { 6.2 },
                0.94,
                h,
            );
            expression.heart.seek(
                if expression.heart_time > 0.12 { 1. } else { 0. },
                10.5,
                1.,
                h,
            );
            self.nod.seek(
                self.gaze[1].x * 0.30 + 0.085 * self.shy.x + 0.09 * accent - 0.05 * speaking,
                8.5,
                0.84,
                h,
            );
            self.yaw
                .seek(x * 0.43 + self.posture.x * 0.082 * idle, 6.8, 0.81, h);
            self.tilt.seek(
                if i.menu {
                    if i.reduced { 0. } else { x * 0.075 }
                } else {
                    (x * 0.15
                        + self.posture.x * (0.14 + 0.16 * self.interest) * idle
                        // Lean into travel. Absolute turns would unwind when
                        // the sleep blend scales an accumulated angle to zero.
                        + speed.0 * (0.053 - 0.034 * self.carry.x)
                        + self.pondering.x * 0.13
                        + self.lids.motion.tilt * present
                        - 0.15 * attend
                        + 0.075 * speaking
                        + present * (0.17 * dialogue.playful - 0.14 * dialogue.pause)
                        - self.shy.x * 0.12
                        + i.explore * 0.09
                        + 0.12 * i.balance.clamp(-1., 1.)
                        + gesture.lean * idle)
                        * active
                        + self.twitch.x * 0.48
                },
                if i.menu { 13. } else { 5.6 },
                0.66,
                h,
            );
            self.core_lag[0].seek(-0.0013 * platform_acceleration.0, 7.4, 0.91, h);
            self.core_lag[1].seek(-0.0013 * platform_acceleration.1, 7.4, 0.91, h);
            let reach =
                self.carry.x * (0.023 + speed.len() * 0.004) + 0.046 * f32::from(i.airborne);
            let goal = 1.
                + active
                    * (reach
                        + 0.018 * breath
                        + 0.08 * self.startle
                        + 0.027 * self.speech.x
                        + 0.045 * self.interest * agency
                        + 0.31 * self.stretch_out.x
                        + i.dance.body
                        - 0.24 * i.crouch
                        - 0.055 * self.shy.x
                        - 0.055 * self.reward
                        - 0.074 * gesture.relief);
            self.stretch.seek(
                goal,
                12. * springiness,
                (0.66 + 0.23 * self.carry.x) / springiness,
                h,
            );
            for (k, p) in self.petals.iter_mut().enumerate() {
                let side = [-1., 0.25, 1., -0.87, 0.9, -0.17][k];
                let drift = (self.breath * 0.73 + k as f32 * 1.71).sin() * 0.034;
                let local_grip = i.grip.map_or(0., |g| {
                    let dy = g.1 - if k < 3 { -0.57 } else { 0.51 };
                    (-3. * ((g.0 - side * 0.7).powi(2) + dy * dy)).exp()
                });
                let fold = &mut expression.folds[k];
                // Shyness lifts the near cheek; a huddle draws both sides in.
                let cover = (expression.retreat.x * 0.54
                    + 0.26 * self.shy.x * (0.5 - 0.5 * side * self.fixation.0)
                    - 0.30 * expression.lift.x)
                    .clamp(0., 1.)
                    * body_motion
                    * (1. - 0.82 * local_grip);
                fold.seek(cover, 4.7 + 0.33 * k as f32, 0.86, h);
                let lag = -speed.0 * 0.021 + side * speed.1 * 0.009
                    - 0.0018 * platform_acceleration.0
                    + side * 0.0007 * platform_acceleration.1;
                let dance_lag = dance_lag
                    * (-0.034 * self.dance_velocity.0
                        + 0.025 * side * self.dance_velocity.1
                        + 0.012 * side * self.dance_velocity.2
                        - 0.018 * self.dance_angular_velocity.0
                        + 0.015 * side * self.dance_angular_velocity.1
                        - 0.012 * self.dance_angular_velocity.2);
                let tip = &mut self.tips[k];
                tip.seek(
                    active
                        * ((lag + dance_lag) * (1. - local_grip)
                            + idle
                                * (0.075 * x
                                    + 0.32 * self.intent[k] * agency
                                    + 0.024 * breath * side)),
                    7.5 + 0.82 * k as f32,
                    0.61,
                    h,
                );
                self.bend[k] = tip.x.clamp(-0.21, 0.21);
                let petal = if k < 3 { 0.56 } else { 0.20 }
                    * (side * (gesture.petal + 0.78 * i.dance.flourish)).max(0.);
                let open = 0.18
                    + self.twitch.x * side
                    + active
                        * (drift
                            + self.intent[k] * idle * agency
                            + self.stretch_out.x * 0.4
                            + petal
                            - 0.19 * gesture.relief
                            - self.shy.x * 0.28
                            - 0.18 * self.squint.x
                            - 0.21 * i.crouch
                            + local_grip * 0.12
                            + self.bend[k] * side * 0.53
                            + 0.24 * self.reward
                            + 0.23 * self.startle
                            + self.speech.x * 0.24
                            + if k < 3 {
                                0.20 * attend + 0.13 * accent
                            } else {
                                0.
                            }
                            + 0.28 * self.interest * idle * agency
                            + side
                                * (self.yaw.x * 0.56 + self.posture.x * 0.12 * idle
                                    - speed.0 * 0.024)
                            + if i.busy { 0.15 * side - 0.14 } else { 0. });
                p.seek(
                    open,
                    (6.2 + k as f32 * 0.91) * springiness,
                    0.51 / springiness,
                    h,
                );
                self.opening[k] = p.x;
            }
        }
        if contact > 0. {
            self.stretch.v -= i.impact.1.abs() * 2.45 * active;
        }
        // Blend the whole expression back to neutral before adding sleep motion.
        let nap = self.nap.x.clamp(0., 1.);
        let bud = self.bud.x.clamp(0., 1.);
        let expressive = (1. - nap) * (1. - bud);
        self.bud_amount = bud;
        let stretch = (self.stretch.x - 1.).clamp(-0.18, 0.25) * (1. - 0.65 * self.carry.x);
        self.height = 1. + expressive * stretch + nap * 0.009 * breath + 0.006 * bud * breath;
        // Let the rhythm lead while music is present. The presence envelope
        // also brings the ordinary head motion back gradually after playback.
        let idle_head = 1. - 0.55 * i.dance.content.clamp(0., 1.) * active;
        // The remaining roll below bends the core a little relative to the body.
        // A whole turn is an explicit gesture. Scaling it by sleep or bud
        // weights would replay it backwards every time those poses change.
        self.angle =
            expressive * (idle_head * self.tilt.x + active * i.dance.roll) + active * i.spin;
        self.turn = expressive
            * (idle_head * (self.yaw.x + self.curiosity.x * self.posture.x * 0.26)
                + active * i.dance.yaw);
        self.pitch = expressive * (idle_head * self.nod.x + active * i.dance.pitch);
        for (k, opening) in self.opening.iter_mut().enumerate() {
            *opening = 0.18 + expressive * (*opening - 0.18);
            self.bend[k] *= expressive;
        }
        self.update_face(&i, focus);
        let awake = self.awake();

        let expression = &self.expression;
        let retreat = expression.retreat.x.clamp(0., 1.);
        let lift = expression.lift.x * (1. - retreat);
        // Settle onto the cushions first. The face follows a little later.
        let weight = nap * nap * (3. - 2. * nap) * (1. - bud);
        let lean = self.sleep_lean.x;
        let nest = weight * lean;
        self.core_offset = V(
            0.069 * expression.lead.x + 0.032 * retreat * self.nest - 0.042 * attend,
            -0.101 * lift + 0.125 * retreat - 0.052 * accent,
            0.065 * lift - 0.135 * retreat + 0.055 * attend,
        ) * expressive
            + (V(self.core_lag[0].x, self.core_lag[1].x, 0.).limit(0.15) + shift * active)
                * expressive
            + V(0.155 * nest, weight * (0.112 - 0.012 * breath), 0.)
            + V(0.044, 0.004, 0.) * bud;
        self.core_squash = expressive * (0.045 * retreat - 0.095 * lift + active * i.dance.squash);
        self.core_roll = weight * (0.36 * lean + 0.016 * breath + 0.09 * self.twitch.x)
            + expressive * active * 0.25 * i.dance.roll;
        self.heart = expressive * expression.heart.x.clamp(0., 1.) * active;
        self.fold = expression
            .folds
            .map(|fold| expressive * fold.x.clamp(0., 1.));
        self.tint = V(9., 1.5, -4.) * (self.warm.x * awake);
        self.cradle = nap * (1. - bud);
        self.sleep_cover = self.cover.x.clamp(0., 2.);
        self.launch_bias = if i.airborne {
            1. - i.lift * i.lift * (3. - 2. * i.lift)
        } else {
            0.
        };
        self.integrate(i, acceleration * active, n, h);
        // Keep the grab point pinned even as the rest of the bud stretches.
        self.pin = self.pin * (-h * n as f32 * 15.).exp();
        self.pull = self.pull * (-dt * 11.).exp();
        if let Some(grip) = i.grip {
            self.pin = V::default();
            self.pull = grip;
            self.pin = (grip - self.deform(grip)).limit(0.085);
        }
    }
    // A damped lattice in camera space. Contact impulses spread through neighbours,
    // while the node under the finger stays close to the cursor.
    fn integrate(&mut self, i: Input, a: V, n: usize, h: f32) {
        let platform_acceleration = i.acceleration.limit(80.) * f32::from(!i.reduced);
        if i.grip.is_none()
            && a.dot(a) < 1e-8
            && platform_acceleration.dot(platform_acceleration) < 1e-8
            && i.impact.dot(i.impact) == 0.
            && self
                .nodes
                .iter()
                .all(|node| node.v.dot(node.v) + node.p.dot(node.p) < 1e-8)
        {
            return;
        }
        for step in 0..n {
            let old = self.nodes;
            for (k, node) in self.nodes.iter_mut().enumerate() {
                let (x, y) = (k % 3, k / 3);
                let pos = V(x as f32 - 1., y as f32 - 1., 0.);
                let weight = i.grip.map_or(0., |g| (-2.8 * (g - pos).dot(g - pos)).exp());
                let mut tension = V::default();
                for j in [k.wrapping_sub(1), k + 1, k.wrapping_sub(3), k + 3] {
                    if j < 9 && (j % 3 == x || j / 3 == y) {
                        tension = tension + old[j].p - node.p;
                    }
                }
                if step == 0 {
                    let local = V(i.impact.0 * pos.0, i.impact.1 * pos.1, 0.);
                    node.v = node.v
                        - a * ((0.43 - 0.24 * self.carry.x) * (1. - weight))
                        - i.impact * (local.0.max(local.1).max(0.) * 2.6);
                }
                let drag = if i.grip.is_some() && !i.reduced {
                    (V(0., 0.032, 0.) - i.velocity.limit(7.) * 0.009) * (1. - weight)
                } else {
                    V::default()
                };
                node.v = node.v
                    + ((drag - node.p) * 156. + tension * 54.
                        - node.v * (15. + 5. * self.carry.x)
                        - platform_acceleration * (0.65 * (1. - weight)))
                        * h;
                node.p = (node.p + node.v * h).limit(0.18 - 0.09 * self.carry.x);
            }
        }
    }
    pub fn deform(&self, p: V) -> V {
        let weights = |v: f32| {
            let t = (v * 0.5 + 0.5).clamp(0., 1.);
            [(1. - t) * (1. - t), 2. * t * (1. - t), t * t]
        };
        let mut d = V::default();
        let wx = weights(p.0);
        for (y, b) in weights(p.1).iter().enumerate() {
            let row = &self.nodes[3 * y..3 * y + 3];
            d = d + (row[0].p * wx[0] + row[1].p * wx[1] + row[2].p * wx[2]) * *b;
        }
        let offset = self.pull - V(p.0, p.1, 0.);
        d = d + self.pin * (1. / (1. + offset.dot(offset) * 3.1));
        let lean = self.curiosity.x * self.posture.x * (1. - p.1) * 0.105;
        let expressive = (1. - self.nap.x.clamp(0., 1.)) * (1. - self.bud_amount);
        V(
            p.0 / self.height.sqrt() + expressive * lean,
            p.1 * self.height,
            p.2,
        ) + d * expressive
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peek_opens_one_eye_first_and_yields_to_reduced_motion() {
        let mut life = Life::for_preview(false);
        life.start_look(Look::Peek, -1.);
        let mut input = Input::default();
        for _ in 0..30 {
            life.update(1. / 60., input);
        }
        assert!(life.eyes[0].lid < 0.01 && life.eyes[1].lid > 0.99);
        input.reduced = true;
        life.update(1. / 60., input);
        assert!(life.eyes.iter().all(|eye| eye.lid == 0.));
        assert!(!life.lids.animating());
    }

    #[test]
    fn a_smile_reopens_and_gives_way_to_sleep() {
        let mut life = Life::for_preview(false);
        let mut input = Input::default();
        input.iris.joy = 1.;
        let mut squeezes = 0;
        let mut closed = false;
        for _ in 0..54 {
            life.update(1. / 60., input);
            let squint = life.eyes[0].lid > 0.32;
            squeezes += usize::from(squint && !closed);
            closed = squint;
        }
        assert_eq!(squeezes, 2);
        let smiling = life.eyes[0];
        assert!(smiling.cheek > 0.9 && smiling.width > 0.07);
        for _ in 0..72 {
            life.update(1. / 60., input);
        }
        assert!(life.eyes[0].height + life.eyes[0].cap > 0.05);
        input.rest = 1.;
        for _ in 0..240 {
            life.update(1. / 60., input);
        }
        assert!(life.eyes.iter().all(|eye| eye.lid > 0.99));
        assert_eq!(life.blush, 0.);
    }

    #[test]
    fn carry_throw_and_rest_keep_the_silhouette_upright() {
        let mut life = Life::for_preview(false);
        for frame in 0..500 {
            let mut input = Input::default();
            if frame < 110 {
                input.grip = Some(V(0.55, -0.5, 0.));
                input.velocity = V(if frame % 28 < 14 { 7. } else { -7. }, 4., 0.);
            } else if frame < 230 {
                input.airborne = true;
                input.velocity = V(7., 1., 0.);
            } else if frame < 400 {
                input.rest = 1.;
            }
            let angle = life.angle;
            life.update(1. / 60., input);
            assert!(life.angle.abs() < 0.62 && (life.angle - angle).abs() < 0.08);
            if frame < 110 {
                assert!((life.height - 1.).abs() < 0.10);
            }
        }
        assert!(life.angle.abs() < 0.02);
    }

    #[test]
    fn bud_curls_and_unfolds_without_entering_sleep() {
        let mut life = Life::new();
        life.curl_bud(2.);
        for _ in 0..60 {
            life.update(1. / 60., Input::default());
        }
        assert!(life.bud.x > 0.9);
        assert!(life.bud_amount > 0.9 && life.cradle < 0.01);
        assert!(life.eyes[0].height + life.eyes[0].cap < 0.04);
        for _ in 0..240 {
            life.update(1. / 60., Input::default());
        }
        assert!(life.bud.x.abs() < 0.02);
        assert!(life.eyes[0].height + life.eyes[0].cap > 0.06);
    }

    #[test]
    fn sleep_and_bud_remain_finite_during_transitions() {
        let mut life = Life::new();
        let sleep = Input {
            rest: 1.,
            ..Input::default()
        };
        for _ in 0..360 {
            life.update(1. / 60., sleep);
        }
        assert!(life.cradle > 0.9);
        life.curl_bud(1.);
        for _ in 0..480 {
            life.update(1. / 60., sleep);
            assert!(life.height.is_finite());
            assert!(life.fold.iter().all(|v| v.is_finite()));
        }
        assert!(life.cradle > 0.9);
    }
}
