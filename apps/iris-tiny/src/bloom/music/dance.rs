use super::{super::Life, Music};
use std::f32::consts::TAU;
use std::time::Instant;

const CORE_RESPONSE: f32 = 16.;

#[derive(Clone, Copy, Default)]
pub(in crate::bloom) struct Pose {
    pub shift: [f32; 3],
    pub roll: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub squash: f32,
    pub body: f32,
    pub content: f32,
    pub ease: f32,
    pub delight: f32,
    pub focus: f32,
    pub flourish: f32,
}

impl Pose {
    pub fn scaled(self, amount: f32) -> Self {
        Self::default().blend(self, amount)
    }

    fn blend(self, next: Self, t: f32) -> Self {
        let lerp = |a, b| a + (b - a) * t;
        Self {
            shift: std::array::from_fn(|i| lerp(self.shift[i], next.shift[i])),
            roll: lerp(self.roll, next.roll),
            yaw: lerp(self.yaw, next.yaw),
            pitch: lerp(self.pitch, next.pitch),
            squash: lerp(self.squash, next.squash),
            body: lerp(self.body, next.body),
            content: lerp(self.content, next.content),
            ease: lerp(self.ease, next.ease),
            delight: lerp(self.delight, next.delight),
            focus: lerp(self.focus, next.focus),
            flourish: lerp(self.flourish, next.flourish),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Motif {
    Arc,
    Weight,
    Answer,
    Wave,
    Spring,
    Step,
}

#[derive(Clone, Copy)]
struct Phrase {
    motif: Motif,
    start: f64,
    grid_start: f64,
    length: u8,
    involvement: f32,
    direction: f32,
    rest: bool,
    savor: bool,
}

#[derive(Clone, Copy)]
struct Feel {
    accent: f32,
    response: f32,
    color: f32,
    momentum: f32,
    drive: f32,
    rhythm: f32,
    bass: f32,
    grid: f64,
    period: f32,
}

impl Phrase {
    fn pose(self, clock: f64, feel: Feel) -> Pose {
        let elapsed = (clock - self.start).max(0.) as f32;
        let grid_age = (feel.grid - self.grid_start) as f32;
        let angle = elapsed * (TAU / 4.);
        let side = self.direction;
        let lateral = side * angle.sin();
        let delay = side * (angle - 0.62).sin();
        let return_arc = (angle - 1.15).cos();
        let phrase_time = elapsed / f32::from(self.length);
        let release = curve((phrase_time - 0.64) / 0.15);
        let retreat = if self.rest { 1. - 0.55 * release } else { 1. };
        let savor = if self.savor {
            curve((phrase_time - 0.32) / 0.20) * (1. - curve((phrase_time - 0.79) / 0.18))
        } else {
            0.
        };
        let phrasing = (elapsed * (TAU / 8.) - 0.8).sin();
        let weight = self.involvement
            * retreat
            * (1. - 0.35 * savor)
            * (0.95 + 0.07 * phrasing + 0.19 * feel.momentum);
        let emphasis = 0.79 + 0.21 * feel.accent;
        let grounding = 0.46 + 0.54 * curve((feel.bass - 0.12) / 0.46);
        let pulse = |shape: Stroke, offset, pattern: fn(i32) -> f32| {
            shape.at(grid_age - offset, feel.period, feel.rhythm, pattern) * feel.rhythm
        };
        let mut pose = match self.motif {
            Motif::Arc => {
                let nod = pulse(Stroke::NOD, 0., |b| f32::from(b.rem_euclid(2) == 0)) * emphasis;
                Pose {
                    shift: [
                        0.135 * lateral,
                        -0.035 * return_arc + 0.055 * nod,
                        -0.025 * nod,
                    ],
                    roll: 0.13 * lateral,
                    yaw: 0.10 * delay,
                    pitch: 0.075 * nod + 0.028 * return_arc,
                    body: 0.021 * return_arc,
                    ..Pose::default()
                }
            }
            Motif::Weight => {
                let settle = pulse(Stroke::PRESS, 0., |b| {
                    if b.rem_euclid(2) == 0 {
                        1.
                    } else if b.rem_euclid(8) == 5 {
                        0.5
                    } else {
                        0.
                    }
                }) * emphasis
                    * grounding;
                let rebound = pulse(Stroke::RETURN, 0.42, |b| {
                    f32::from(b.rem_euclid(2) == 0 || b.rem_euclid(8) == 5)
                }) * grounding;
                let transfer = lateral * (1.5 - 0.5 * lateral * lateral);
                Pose {
                    shift: [
                        0.11 * transfer,
                        0.095 * settle - 0.045 * rebound,
                        -0.028 * settle,
                    ],
                    roll: 0.11 * delay + 0.035 * side * settle,
                    yaw: 0.065 * delay,
                    pitch: 0.105 * settle - 0.043 * rebound,
                    squash: 0.08 * settle - 0.035 * rebound,
                    body: -0.085 * settle + 0.05 * rebound,
                    ..Pose::default()
                }
            }
            Motif::Answer => {
                let lead = pulse(Stroke::NOD, 0., |b| f32::from(b.rem_euclid(4) != 2)) * emphasis;
                let echo = pulse(Stroke::ECHO, 0.5, |b| {
                    f32::from(b.rem_euclid(8) == 5 || b.rem_euclid(4) == 3)
                });
                Pose {
                    shift: [0.048 * delay, 0.065 * lead + 0.04 * echo, -0.045 * lead],
                    roll: 0.060 * lateral,
                    yaw: 0.115 * delay + side * 0.055 * echo,
                    pitch: 0.145 * lead + 0.09 * echo,
                    ..Pose::default()
                }
            }
            Motif::Wave => {
                // A slow ellipse opens into a shallow figure eight as the phrase develops.
                let arc = return_arc * (0.64 - 0.23 * phrasing) + 0.36 * (2. * angle - 0.55).sin();
                Pose {
                    shift: [0.145 * delay, 0.078 * arc, 0.060 * (angle + 0.7).sin()],
                    roll: 0.11 * lateral - 0.035 * side * arc,
                    yaw: 0.16 * delay,
                    pitch: 0.085 * arc,
                    squash: -0.036 * arc,
                    body: -0.033 * arc,
                    ..Pose::default()
                }
            }
            Motif::Spring => {
                let kick = |b: i32| f32::from(b.rem_euclid(4) != 3);
                let compress = pulse(Stroke::PRESS, 0., kick) * emphasis * grounding;
                let rise = pulse(Stroke::RETURN, 0.43, kick) * emphasis * grounding;
                Pose {
                    shift: [
                        0.073 * delay,
                        0.123 * compress - 0.076 * rise,
                        -0.040 * compress,
                    ],
                    roll: 0.085 * lateral,
                    yaw: 0.052 * delay,
                    pitch: 0.13 * compress - 0.060 * rise,
                    squash: 0.11 * compress - 0.06 * rise,
                    body: -0.11 * compress + 0.075 * rise,
                    ..Pose::default()
                }
            }
            Motif::Step => {
                // Trade the lead between the two shoulders every beat.
                // Through the crossover the face rises and turns first.
                let stride = side * (angle * 2.).cos();
                let tap = pulse(Stroke::NOD, 0., |_| 1.) * emphasis;
                let lift = pulse(Stroke::RETURN, 0.46, |_| 1.);
                Pose {
                    shift: [0.085 * stride, 0.060 * tap - 0.055 * lift, 0.022 * lift],
                    roll: 0.145 * stride,
                    yaw: 0.105 * side * (angle * 2. + 0.58).cos(),
                    pitch: 0.105 * tap - 0.053 * lift,
                    flourish: 0.65 * stride,
                    ..Pose::default()
                }
            }
        };
        let mut listening = Pose::default();
        listening.add_listening_arc(clock * 0.5, 0.82);
        pose = pose.blend(listening, 0.56 * (1. - feel.rhythm));
        // Answer an observed attack with the part of the body that carries
        // this motif. Petals pick up the resulting motion from Life's springs.
        pose.answer_attack(self.motif, side, feel.response, feel.color);
        // Let sustained bass move the body, while brighter counterbeats
        // only lift one side. Keep the face and cushions round on loud hits.
        let drive = feel.drive * feel.rhythm * (1. - savor);
        let down = pulse(Stroke::PRESS, 0., |_| 1.) * grounding;
        let up = pulse(Stroke::RETURN, 0.45, |_| 1.);
        pose.roll += 0.082 * lateral * drive;
        pose.shift[0] += 0.046 * delay * drive;
        pose.shift[1] += (0.045 * down - 0.055 * up) * drive;
        pose.pitch += (0.057 * down - 0.041 * up) * drive;
        pose.flourish +=
            drive * (0.56 * lateral + 0.50 * side * feel.response * feel.color.max(0.));
        pose.squash = pose.squash.clamp(-0.055, 0.077);
        pose.body = pose.body.clamp(-0.082, 0.067);
        pose = Pose::default().blend(pose, weight);
        // A listening phrase still carries the beat in a small rolling arc.
        pose.add_listening_arc(clock, 0.68 * (1. - retreat) + 0.26 * savor);
        pose.ease = savor;
        pose.focus = match self.motif {
            Motif::Answer => 0.62,
            Motif::Weight => 0.41,
            _ => 0.18,
        } * (1. - savor)
            * (0.55 + weight * 0.45);
        pose.delight = (0.13
            + weight * 0.31
            + drive * 0.23
            + savor * 0.49
            + if self.motif == Motif::Spring {
                0.09
            } else {
                0.
            })
        .min(1.);
        pose
    }
}

#[derive(Clone, Copy)]
struct Stroke {
    preparation: f32,
    recovery: f32,
    late_peak: f32,
    landing: f32,
}

impl Stroke {
    const NOD: Self = Self {
        preparation: 0.24,
        recovery: 0.39,
        late_peak: 0.28,
        landing: 0.08,
    };
    const PRESS: Self = Self {
        preparation: 0.31,
        recovery: 0.34,
        late_peak: 0.30,
        landing: 0.12,
    };
    const RETURN: Self = Self {
        preparation: 0.17,
        recovery: 0.31,
        late_peak: 0.12,
        landing: 0.10,
    };
    const ECHO: Self = Self {
        preparation: 0.15,
        recovery: 0.25,
        late_peak: 0.20,
        landing: 0.09,
    };

    fn at(self, phase: f32, period: f32, trust: f32, pattern: fn(i32) -> f32) -> f32 {
        // The soft pose filter delays broad crests more than brief touches.
        // Estimate that fraction of this beat from the stroke's own width.
        let width = (self.preparation + self.recovery) * 0.5;
        let response = (CORE_RESPONSE * period).recip();
        let filter_lag = response * width / (width + response);
        let peak = self.late_peak + ((self.landing - filter_lag) - self.late_peak) * trust;
        let beat = phase.floor() as i32;
        // Include the previous tail and the next preparation. Beat masks
        // apply to the target event even when its motion crosses an integer.
        [beat - 1, beat, beat + 1]
            .into_iter()
            .filter(|&target| target >= 0)
            .map(|target| {
                let age = phase - target as f32 - peak;
                let weight = if age < 0. {
                    curve(1. + age / self.preparation)
                } else {
                    curve(1. - age / self.recovery)
                };
                pattern(target) * weight
            })
            .fold(0., f32::max)
    }
}

#[derive(Default)]
pub(in crate::bloom) struct Dance {
    pose: Pose,
    phrase: Option<Phrase>,
    previous: Option<Phrase>,
    phrases_since_rest: u8,
    beat: Option<Instant>,
    beat_index: u64,
    count: u32,
    clock: f64,
    speed: f32,
    grid_offset: f64,
    presence: f32,
    rhythm: f32,
    attack_mix: f32,
    accent: f32,
    density: f32,
    bass: f32,
    bright: f32,
    lift: f32,
    energy_reference: f32,
    drive: f32,
    momentum: f32,
    attack: Option<Instant>,
    attack_age: f32,
    attack_strength: f32,
    attack_color: f32,
    release: Option<(f64, f64)>,
    jump_wait: f32,
}

fn approach(value: &mut f32, target: f32, rate: f32, dt: f32) {
    *value += (target - *value) * (1. - (-dt * rate).exp());
}

fn curve(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

fn response(age: f32) -> f32 {
    curve(age / 0.063) * (1. - curve((age - 0.063) / 0.18))
}

impl Pose {
    fn add_listening_arc(&mut self, clock: f64, amount: f32) {
        let (sway, lift) = ((clock.rem_euclid(4.) as f32) * (TAU / 4.)).sin_cos();
        self.shift[0] += 0.055 * sway * amount;
        self.shift[1] -= 0.034 * lift * amount;
        self.roll += 0.062 * sway * amount;
        self.yaw += 0.047 * lift * amount;
    }

    fn answer_attack(&mut self, motif: Motif, side: f32, amount: f32, color: f32) {
        let soft = 0.5 + 0.5 * color;
        match motif {
            Motif::Arc | Motif::Wave => {
                self.shift[0] += 0.032 * side * amount;
                self.yaw += 0.049 * side * amount * (0.5 + 0.5 * soft);
            }
            Motif::Answer | Motif::Step => {
                self.yaw += 0.058 * side * amount * soft;
                self.pitch += 0.062 * amount;
            }
            Motif::Weight | Motif::Spring => {
                let weight = amount * (1. - 0.64 * soft);
                self.shift[1] += 0.049 * weight;
                self.squash += 0.054 * weight;
                self.body -= 0.050 * weight;
            }
        }
    }
}

impl Dance {
    pub fn active(&self) -> bool {
        self.presence > 0.025 || self.pose.content > 0.02
    }

    fn next_phrase(
        &mut self,
        start: f64,
        grid_start: f64,
        life: &mut Life,
        traits: crate::bloom::habits::Traits,
    ) -> Phrase {
        let bass = (self.bass * 1.30).clamp(0., 1.);
        let bright = (self.bright * 2.65).clamp(0., 1.);
        let density = (self.density * 1.30).clamp(0., 1.);
        let lift = self.lift.clamp(0., 1.);
        let motion = (0.52 * density + 0.27 * bass + 0.21 * lift).clamp(0., 1.);
        let prior = self.phrase;
        let mut winner = (f32::NEG_INFINITY, Motif::Arc);
        for (motif, score) in [
            (
                Motif::Arc,
                0.55 + 0.38 * (1. - density) + 0.10 * traits.calm,
            ),
            (Motif::Weight, 0.39 + 0.64 * bass + 0.16 * density),
            (
                Motif::Answer,
                0.39 + 0.61 * bright + 0.18 * density + 0.09 * traits.curious,
            ),
            (
                Motif::Wave,
                0.44 + 0.31 * bright + 0.32 * (1. - motion) + 0.13 * (1. - self.rhythm),
            ),
            (
                Motif::Spring,
                0.22 + 0.42 * bass + 0.48 * motion + 0.35 * lift + 0.10 * traits.playful,
            ),
            (
                Motif::Step,
                0.16 + 0.44 * bright
                    + 0.31 * density
                    + 0.36 * self.drive
                    + 0.21 * self.rhythm
                    + 0.09 * traits.playful,
            ),
        ] {
            let recent = if prior.is_some_and(|p| p.motif == motif) {
                0.12
            } else {
                0.
            };
            let score = score - recent + 0.27 * life.rand();
            if score > winner.0 {
                winner = (score, motif);
            }
        }

        let rest = self.phrases_since_rest >= 2
            && (self.phrases_since_rest >= 5 || life.rand() < 0.22 + 0.34 * (1. - motion));
        self.phrases_since_rest = if rest { 0 } else { self.phrases_since_rest + 1 };
        let savor = rest || (matches!(winner.1, Motif::Arc | Motif::Wave) && life.rand() < 0.22);
        let scale = (0.43 + 0.38 * motion + 0.20 * self.drive + 0.18 * life.rand()).clamp(0.4, 1.);
        let involvement = if let Some(prior) = prior {
            0.24 * prior.involvement + 0.76 * scale
        } else {
            scale
        };
        let length =
            if rest || matches!(winner.1, Motif::Spring | Motif::Step) || life.rand() < 0.72 {
                8
            } else {
                16
            };
        let direction =
            prior.map_or(1., |p| p.direction) * if life.rand() < 0.39 { -1. } else { 1. };
        Phrase {
            motif: winner.1,
            start,
            grid_start,
            length,
            involvement,
            direction,
            rest,
            savor,
        }
    }

    pub fn update(
        &mut self,
        now: Instant,
        dt: f32,
        music: Music,
        life: &mut Life,
        floor: bool,
        traits: crate::bloom::habits::Traits,
    ) -> (Pose, f32) {
        let beat = music.beat.filter(|beat| {
            now.saturating_duration_since(beat.at).as_secs_f32() < beat.period + 0.42
        });
        // Keep a recently established pulse through a short tracking gap as
        // long as the capture thread still reports audible frames.
        let coasting = beat.is_none()
            && self.phrase.is_some()
            && self
                .beat
                .is_some_and(|at| now.saturating_duration_since(at).as_secs_f32() < 4.)
            && music
                .audible_at
                .is_some_and(|at| now.saturating_duration_since(at).as_secs_f32() < 0.30);
        let playing = beat.is_some() || coasting;
        if playing {
            self.release = None;
            approach(&mut self.presence, 1., 4.2, dt);
            approach(&mut self.density, music.density, 1.25, dt);
            approach(&mut self.bass, music.bass, 1.3, dt);
            approach(&mut self.bright, music.bright, 1.3, dt);
            approach(&mut self.lift, music.lift, 2.0, dt);
        }
        self.jump_wait = (self.jump_wait - dt).max(0.);
        self.attack_age += dt;
        let mut jump = 0.;
        let mut confidence = 0.;
        let mut at_boundary = false;
        let mut heard_attack = false;

        if playing {
            if let Some(attack) = music.attack.filter(|attack| {
                self.attack != Some(attack.at)
                    && now.saturating_duration_since(attack.at).as_secs_f32() < 0.16
            }) {
                self.attack = Some(attack.at);
                self.attack_age = now.saturating_duration_since(attack.at).as_secs_f32();
                self.attack_strength = attack.strength;
                self.attack_color = attack.color;
                let on_grid = beat.is_some_and(|beat| {
                    let period = f64::from(beat.period);
                    let age = now.saturating_duration_since(beat.at).as_secs_f64()
                        - f64::from(self.attack_age);
                    ((age + 0.5 * period).rem_euclid(period) - 0.5 * period).abs() < 0.16 * period
                });
                self.attack_mix = if on_grid { 1. - 0.80 * self.rhythm } else { 1. };
                heard_attack = attack.strength > 0.57 && (on_grid || self.rhythm < 0.6);
            }
        }

        if let Some(beat) = beat {
            approach(&mut self.accent, beat.accent, 7., dt);

            let age = now.saturating_duration_since(beat.at).as_secs_f32();
            let phase = age / beat.period;
            let fresh = self.beat != Some(beat.at);
            if fresh {
                let advance = beat.index.saturating_sub(self.beat_index).clamp(1, 4) as u32;
                self.count = if self.beat.is_some_and(|at| {
                    beat.index < self.beat_index
                        || beat.at.saturating_duration_since(at).as_secs_f32() > 1.5 * beat.period
                }) {
                    // A reacquired grid may start its beat numbering over.
                    (self.clock - f64::from(phase)).round().max(0.) as u32
                } else {
                    self.count.wrapping_add(advance)
                };
                self.beat = Some(beat.at);
                self.beat_index = beat.index;
            }
            let speed = beat.period.recip();
            if self.speed == 0. {
                self.speed = speed;
                self.clock = f64::from(self.count % 4) + f64::from(phase - dt * speed);
                self.grid_offset = 0.;
                self.bass = music.bass;
                self.bright = music.bright;
                self.density = music.density;
                self.energy_reference = music.energy;
                self.momentum = 0.;
            }
            approach(&mut self.energy_reference, music.energy, 0.36, dt);
            let contrast = ((music.energy - self.energy_reference)
                / (self.energy_reference + 0.06))
                .clamp(-1., 1.);
            approach(&mut self.momentum, contrast, 2.8, dt);
            approach(&mut self.speed, speed, 1.8, dt);
            // The body follows the tempo without chasing phase errors. Only
            // the accent layer aligns with the grid and can re-anchor quietly.
            let grid = self.clock + self.grid_offset + f64::from(dt * self.speed);
            let error = (f64::from(phase) - grid + 0.5).rem_euclid(1.) - 0.5;
            confidence = curve((beat.confidence - 0.09) / 0.53);
            if self.rhythm < 0.12 {
                self.grid_offset += error;
            } else {
                let max_step = f64::from(dt * 0.34);
                self.grid_offset += (error * f64::from(4. * dt)).clamp(-max_step, max_step);
                confidence *= 1. - curve(((error.abs() as f32) - 0.09) / 0.25);
            }
            at_boundary = beat.confidence > 0.30 && phase.rem_euclid(1.) > 0.89;

            // The desktop still owns collision checks, takeoff and landing.
            if fresh
                && floor
                && self.jump_wait <= 0.
                && self.presence > 0.85
                && self.rhythm > 0.55
                && phase < 0.22
                && self.lift > 0.16
                && self.count.is_multiple_of(4)
                && self
                    .phrase
                    .is_some_and(|p| p.motif == Motif::Spring && !p.rest && p.involvement > 0.65)
                && (beat.accent > 0.69
                    || (self.attack_age < 0.10
                        && self.attack_color < -0.20
                        && self.attack_strength > 0.65))
            {
                jump = 0.46 + 0.27 * self.bass;
                self.jump_wait = 12. + life.rand() * 12.;
            }
        } else if !playing && self.phrase.is_some() && self.release.is_none() {
            // Complete the current arc while easing out across the rest of the beat.
            let remaining = (self.clock.ceil() - self.clock).clamp(0.42, 1.0);
            self.release = Some((self.clock, self.clock + remaining));
        }

        let change = if confidence > self.rhythm { 2.3 } else { 4.2 };
        approach(&mut self.rhythm, confidence, change, dt);
        // Respond within a phrase to builds and breaks. Absolute volume has
        // little influence so a quiet but steady groove can still lead.
        let tempo = curve((self.speed - 1.25) / 1.25);
        let intensity = (0.26 * tempo
            + 0.42 * self.density * 1.8
            + 0.23 * self.bass
            + 0.34 * self.lift
            + 0.19 * music.energy
            + 0.35 * self.momentum)
            .clamp(0., 1.);
        approach(&mut self.drive, intensity * confidence, 3.2, dt);
        self.clock += f64::from(dt * self.speed);
        let grid = self.clock + self.grid_offset;
        if playing {
            let switch = self.phrase.is_none_or(|p| {
                let late = self.clock - p.start - f64::from(p.length);
                let musical_cue = at_boundary || heard_attack;
                (late >= -0.22 && musical_cue) || late >= 0.9
            });
            if switch {
                self.previous = self.phrase;
                self.phrase = Some(self.next_phrase(self.clock, grid.round(), life, traits));
            }
        }

        let mut target = Pose::default();
        if let Some(phrase) = self.phrase {
            let feel = Feel {
                accent: self.accent,
                response: self.attack_strength * self.attack_mix * response(self.attack_age),
                color: self.attack_color,
                momentum: self.momentum,
                drive: self.drive,
                rhythm: self.rhythm,
                bass: self.bass,
                grid,
                period: self.speed.recip(),
            };
            let mut pose = phrase.pose(self.clock, feel);
            if let Some(previous) = self.previous {
                let elapsed = (self.clock - phrase.start) as f32;
                let settle = curve(elapsed / 0.68);
                let enter = curve((elapsed - 0.56) / 0.71);
                if enter >= 1. {
                    self.previous = None;
                } else {
                    let outgoing = previous.pose(
                        self.clock,
                        Feel {
                            rhythm: feel.rhythm * (1. - settle),
                            ..feel
                        },
                    );
                    let mut bridge = Pose::default();
                    bridge.add_listening_arc(self.clock, 0.83);
                    pose = Pose {
                        // Expression can flow independently of the physical
                        // handoff, even while the kernel changes direction.
                        ease: outgoing.ease + (pose.ease - outgoing.ease) * enter,
                        delight: outgoing.delight + (pose.delight - outgoing.delight) * enter,
                        focus: outgoing.focus + (pose.focus - outgoing.focus) * enter,
                        ..outgoing.blend(bridge, settle).blend(pose, enter)
                    };
                }
            }
            if let Some((start, end)) = self.release {
                let t = ((self.clock - start) / (end - start)) as f32;
                approach(&mut self.presence, 0., if t >= 1. { 6.0 } else { 1.6 }, dt);
                pose = pose.blend(Pose::default(), curve(t));
            }

            target = Pose::default().blend(pose, self.presence);
            target.content = self.presence;
            if !playing && self.presence < 0.01 {
                self.phrase = None;
                self.previous = None;
                self.beat = None;
                self.speed = 0.;
                self.rhythm = 0.;
            }
        }
        self.pose = self.pose.blend(target, 1. - (-CORE_RESPONSE * dt).exp());
        (self.pose, jump)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bloom::music::analysis::Beat;
    use std::time::Duration;

    #[test]
    fn prepares_before_a_trusted_beat_and_lands_near_it_after_smoothing() {
        let every = |_: i32| 1.;
        for period in [0.32, 0.5, 0.9] {
            for stroke in [Stroke::NOD, Stroke::PRESS] {
                let mut filtered = 0.;
                let mut peak = (0., 0.);
                assert!(stroke.at(1.86, period, 1., every) > 0.10);
                assert_eq!(stroke.at(1.86, period, 0., every), 0.);
                for step in -150..=300 {
                    let phase = step as f32 * 0.002;
                    let target = stroke.at(2. + phase, period, 1., every);
                    approach(&mut filtered, target, CORE_RESPONSE, 0.002 * period);
                    if filtered > peak.0 {
                        peak = (filtered, phase);
                    }
                }
                assert!(
                    (-0.03..=0.20).contains(&peak.1),
                    "period {period}, peak {peak:?}"
                );
            }
        }
    }

    #[test]
    fn keeps_a_gentle_pulse_while_the_grid_is_missing() {
        let start = Instant::now();
        let mut life = Life::new();
        let mut dance = Dance::default();
        let dt = 1. / 60.;
        let mut last = Pose::default();
        let mut travel = 0.;
        for frame in 0..300 {
            let now = start + Duration::from_secs_f32(frame as f32 * dt);
            let music = Music {
                beat: (frame < 120 || frame >= 270).then(|| Beat {
                    at: start + Duration::from_secs_f32((frame / 30) as f32 * 0.5),
                    period: 0.5,
                    index: if frame < 120 { frame / 30 } else { 0 },
                    accent: 0.55,
                    confidence: 0.88,
                }),
                audible_at: Some(now),
                energy: 0.28,
                ..Music::default()
            };
            let (pose, jump) = dance.update(now, dt, music, &mut life, false, Default::default());
            if frame >= 120 {
                assert!(pose.content > 0.92);
                assert_eq!(jump, 0.);
                assert!((pose.shift[0] - last.shift[0]).abs() < 0.03);
                if frame < 270 {
                    travel += (pose.shift[0] - last.shift[0]).abs();
                }
            }
            if frame == 115 {
                assert!(dance.rhythm > 0.85);
            }
            if frame == 200 {
                assert!(dance.rhythm < 0.025 && (dance.speed - 2.).abs() < 0.01);
            }
            if frame == 270 {
                assert!(dance.rhythm < 0.12);
            }
            last = pose;
        }
        assert!(travel > 0.12, "the core held still during the tracking gap");
    }

    #[test]
    fn keeps_phase_across_phrases_and_finishes_a_gesture_after_stop() {
        let start = Instant::now();
        let mut life = Life::new();
        let mut dance = Dance::default();
        let mut last = Pose::default();
        let mut changed_phrase = false;
        let dt = 1. / 60.;
        for frame in 0..(60 * 18 + 11) {
            let index = frame / 30;
            let now = start + Duration::from_secs_f32(frame as f32 * dt);
            let music = Music {
                beat: Some(Beat {
                    at: start + Duration::from_secs_f32(index as f32 * 0.5),
                    period: 0.5,
                    index,
                    accent: 0.66,
                    confidence: 0.83,
                }),
                bass: if frame < 60 * 8 { 0.2 } else { 0.8 },
                bright: if frame < 60 * 8 { 0.38 } else { 0.04 },
                density: 0.5,
                ..Music::default()
            };
            let (pose, _) = dance.update(now, dt, music, &mut life, false, Default::default());
            changed_phrase |= dance.previous.is_some();
            assert!((pose.pitch - last.pitch).abs() < 0.05);
            assert!((pose.shift[0] - last.shift[0]).abs() < 0.03);
            last = pose;
        }
        assert!(changed_phrase);
        let stop = start + Duration::from_secs_f32(18. + 11. * dt);
        let (first, jump) = dance.update(
            stop,
            dt,
            Music::default(),
            &mut life,
            true,
            Default::default(),
        );
        assert_eq!(jump, 0.);
        assert!(first.content > 0.90 && dance.active());
        assert!((first.pitch - last.pitch).abs() < 0.05);
        for frame in 1..120 {
            let now = stop + Duration::from_secs_f32(frame as f32 * dt);
            last = dance
                .update(
                    now,
                    dt,
                    Music::default(),
                    &mut life,
                    true,
                    Default::default(),
                )
                .0;
        }
        assert!(!dance.active());
        assert!(last.pitch.abs() < 0.001 && last.shift[0].abs() < 0.001);
    }
}
