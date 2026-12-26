use super::{Input, Life, V, face::ease};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::bloom) enum Look {
    Blink,
    Quick,
    Soft,
    Double,
    Flutter,
    Drowsy,
    Wink,
    Bashful,
    Peek,
    Aside,
    Again,
    Ponder,
    Beam,
    Nestle,
}

#[derive(Default, Clone, Copy)]
pub(super) struct Motion {
    pub lids: [f32; 2],
    pub gaze: V,
    pub warmth: f32,
    pub tilt: f32,
}

// Attack, a still moment and a slower release. A blink has a short
// fully closed frame even when display ticks miss the exact midpoint.
fn pulse(t: f32, start: f32, down: f32, hold: f32, up: f32) -> f32 {
    let age = t - start;
    ease(age / down) * (1. - ease((age - down - hold) / up))
}

impl Look {
    fn is_glance(self) -> bool {
        matches!(self, Self::Aside | Self::Again | Self::Ponder)
    }

    fn sample(self, time: f32, side: f32) -> Motion {
        let mut m = Motion::default();
        let accent = pulse(time, 0., 0.21, 0.29, 0.35);
        match self {
            Self::Wink => {
                m.warmth = accent;
                m.tilt = 0.085 * side * accent;
            }
            Self::Bashful => {
                m.gaze = V(-0.049 * side, 0.032, 0.) * accent;
                m.warmth = accent;
                m.tilt = -0.10 * side * accent;
            }
            Self::Peek => {
                m.gaze = V(0.055 * side, -0.023, 0.) * pulse(time, 0.28, 0.15, 0.27, 0.29);
                m.tilt = side * 0.11 * accent;
            }
            Self::Aside | Self::Again => {
                let first = pulse(time, 0.02, 0.10, 0.20, 0.18);
                let second = if self == Self::Again {
                    pulse(time, 0.54, 0.11, 0.28, 0.23)
                } else {
                    0.
                };
                m.gaze = V(side * (0.070 * first + 0.081 * second), -0.022 * second, 0.);
                m.tilt = side * (0.06 * first + 0.11 * second);
            }
            Self::Ponder => {
                m.gaze = V(0.050 * side, -0.048, 0.) * pulse(time, 0.14, 0.12, 0.48, 0.25);
            }
            Self::Beam | Self::Nestle => {
                m.warmth = pulse(time, 0., 0.22, 0.42, 0.33);
                m.tilt = side * 0.075 * m.warmth;
            }
            _ => {}
        }
        for (k, lid) in m.lids.iter_mut().enumerate() {
            let lead = (k == 1) == (side > 0.);
            let t = time - if lead { 0. } else { 0.013 };
            *lid = match self {
                Self::Blink => pulse(t, 0., 0.067, 0.028, 0.105),
                Self::Quick => pulse(t, 0., 0.045, 0.021, 0.073),
                Self::Soft => pulse(t, 0., 0.12, 0.073, 0.21),
                Self::Double => {
                    pulse(t, 0., 0.06, 0.03, 0.095) + pulse(t, 0.255, 0.064, 0.033, 0.136)
                }
                Self::Flutter => {
                    0.60 * pulse(t, 0., 0.066, 0.01, 0.08) + pulse(t, 0.19, 0.057, 0.028, 0.13)
                }
                Self::Drowsy => {
                    pulse(t, 0., 0.25, 0.19, 0.32) + 0.45 * pulse(t, 0.79, 0.095, 0.04, 0.21)
                }
                Self::Wink if lead => pulse(t, 0.22, 0.085, 0.16, 0.16),
                Self::Wink => 0.10 * accent,
                Self::Bashful if lead => pulse(t, 0.13, 0.14, 0.24, 0.22),
                Self::Bashful => 0.42 * pulse(t, 0.04, 0.15, 0.05, 0.20),
                Self::Peek => pulse(t, 0., 0.11, if lead { 0.17 } else { 0.51 }, 0.18),
                Self::Aside => 0.42 * pulse(t, 0.32, 0.065, 0.02, 0.13),
                Self::Again => pulse(t, 0.36, 0.063, 0.022, 0.10),
                Self::Ponder if lead => 0.32 * accent,
                Self::Ponder => pulse(t, 0.025, 0.07, 0.024, 0.125),
                Self::Beam => {
                    0.67 * pulse(t, 0.13, 0.10, 0.08, 0.18)
                        + 0.43 * pulse(t, 0.53, 0.08, 0.04, 0.20)
                }
                Self::Nestle => pulse(t, 0.06, 0.14, if lead { 0.23 } else { 0.32 }, 0.28),
            };
        }
        m
    }

    fn duration(self) -> f32 {
        match self {
            Self::Blink | Self::Quick => 0.23,
            Self::Soft | Self::Double | Self::Flutter => 0.54,
            Self::Aside => 0.57,
            Self::Wink | Self::Bashful => 0.88,
            Self::Peek | Self::Ponder | Self::Beam | Self::Nestle => 1.03,
            Self::Again | Self::Drowsy => 1.20,
        }
    }
}

pub(super) struct Eyelids {
    playing: Option<Look>,
    elapsed: f32,
    speed: f32,
    side: f32,
    wait: f32,
    triggers: u8,
    pub motion: Motion,
}

impl Default for Eyelids {
    fn default() -> Self {
        Self {
            playing: None,
            elapsed: 0.,
            speed: 1.,
            side: 1.,
            wait: 2.4,
            triggers: 0,
            motion: Motion::default(),
        }
    }
}

impl Eyelids {
    pub fn animating(&self) -> bool {
        self.playing.is_some() || self.wait < 0.09
    }

    pub fn cancel(&mut self) {
        self.playing = None;
        self.motion = Motion::default();
        self.wait = self.wait.max(1.2);
    }
}

impl Life {
    pub(in crate::bloom) fn start_look(&mut self, look: Look, side: f32) {
        self.lids.playing = Some(look);
        self.lids.speed = 1.;
        self.lids.side = side;
        self.lids.elapsed = 0.;
        self.lids.wait = 3.5;
    }

    pub(super) fn update_lids(&mut self, dt: f32, i: &Input) {
        // A sustained emotion, even over multiple speech segments, is one cue.
        const PLAYFUL: u8 = 1;
        const COMFORT: u8 = 2;
        const JOY: u8 = 4;
        const THOUGHT: u8 = 8;
        const TIRED: u8 = 16;
        let triggers = (u8::from(i.iris.playful > 0.55) * PLAYFUL)
            | (u8::from(i.gesture.relief > 0.32) * COMFORT)
            | (u8::from(i.iris.joy > 0.74) * JOY)
            | (u8::from(i.busy) * THOUGHT)
            | (u8::from(i.iris.tired > 0.60) * TIRED);
        let onset = triggers & !self.lids.triggers;
        self.lids.triggers = triggers;
        if i.reduced || self.awake() < 0.15 || i.huddle {
            self.lids.cancel();
            return;
        }
        self.lids.wait -= dt;
        let free = !i.menu && i.grip.is_none() && !i.airborne && i.rest == 0.;
        // A new focus takes precedence over an idle sideways glance.
        if self.lids.playing.is_some_and(Look::is_glance)
            && (!free
                || i.inspect_target.is_some()
                || i.iris.user_speaking
                || i.iris.phase == iris_ipc::IrisBloomPhase::Speaking)
        {
            self.lids.cancel();
        }
        let cue = if !free || onset == 0 {
            None
        } else if onset & PLAYFUL != 0 {
            Some(if self.rand() < 0.38 {
                Look::Bashful
            } else {
                Look::Wink
            })
        } else if onset & COMFORT != 0 {
            Some(if self.rand() < 0.34 {
                Look::Peek
            } else {
                Look::Nestle
            })
        } else if onset & JOY != 0 {
            Some(Look::Beam)
        } else if onset & THOUGHT != 0 && self.rand() < 0.54 {
            Some(Look::Ponder)
        } else if onset & TIRED != 0 {
            Some(Look::Drowsy)
        } else {
            None
        };
        if let Some(look) = cue {
            let side = if self.rand() < 0.5 { -1. } else { 1. };
            self.start_look(look, side);
        } else if self.lids.wait <= 0. && self.lids.playing.is_none() {
            let choice = self.rand();
            let calm = free && !self.engaged && i.voice < 0.08 && i.dance.content < 0.1;
            let look = if calm && self.shy.x > 0.44 && choice < 0.35 {
                Look::Peek
            } else if calm
                && i.initiative > 0.
                && i.inspect_target.is_none()
                && !i.working
                && self.attention < 0.2
                && choice < 0.13 * i.initiative
            {
                if choice < 0.035 {
                    Look::Again
                } else {
                    Look::Aside
                }
            } else if self.sleep.x > 0.3 || self.dialogue.tired > 0.44 {
                if choice < 0.48 {
                    Look::Drowsy
                } else {
                    Look::Soft
                }
            } else if choice > 0.93 {
                Look::Flutter
            } else if choice > 0.82 {
                Look::Double
            } else if choice > 0.64 {
                Look::Quick
            } else if choice > 0.48 && calm {
                Look::Soft
            } else {
                Look::Blink
            };
            let side = if self.rand() < 0.5 { -1. } else { 1. };
            self.start_look(look, side);
            self.lids.speed = 0.91 + 0.20 * self.rand();
            self.lids.wait = 2.3 + 4.7 * self.rand();
        }
        let l = &mut self.lids;
        if let Some(look) = l.playing {
            l.elapsed += dt * l.speed;
            if l.elapsed >= look.duration() {
                l.cancel();
            } else {
                l.motion = look.sample(l.elapsed, l.side);
            }
        }
    }
}
