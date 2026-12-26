//! Turn the core's voice and character events into continuous pose weights.
use iris_ipc::{IrisBloomPhase as Phase, IrisBloomState};

#[derive(Clone, Copy, Default)]
pub(super) struct Cue {
    pub phase: Phase,
    pub user_speaking: bool,
    pub segment: u64,
    pub joy: f32,
    pub tender: f32,
    pub playful: f32,
    pub alert: f32,
    pub serious: f32,
    pub worried: f32,
    pub tired: f32,
}

impl Cue {
    pub fn from_state(state: Option<&IrisBloomState>) -> Self {
        let Some(s) = state else {
            return Self::default();
        };
        let mut cue = Self {
            phase: if s.iris_speaking {
                Phase::Speaking
            } else {
                s.phase
            },
            user_speaking: s.user_speaking && !s.muted && !s.iris_speaking,
            segment: s.speech_segment_id,
            ..Self::default()
        };
        if let Some(emotion) = &s.emotion {
            let amount = emotion.intensity.clamp(0., 1.);
            match emotion.name.as_str() {
                "joy" | "grateful" => cue.joy = amount,
                "affection" | "embarrassment" => {
                    cue.joy = 0.62 * amount;
                    cue.tender = amount;
                }
                "playfulness" => {
                    cue.playful = amount;
                    cue.joy = 0.78 * amount;
                }
                "interest" => cue.alert = amount,
                "anger" | "irritation" => cue.serious = amount,
                "anxiety" | "hurt" | "sadness" => cue.worried = amount,
                "fatigue" => cue.tired = amount,
                _ => {}
            }
        }
        cue
    }

    pub fn engaged(self) -> bool {
        self.user_speaking || matches!(self.phase, Phase::Processing | Phase::Speaking)
    }
}

#[derive(Default)]
pub(super) struct Dialogue {
    previous: Cue,
    onset: f32,
    pub listen: f32,
    pub speak: f32,
    pub syllable: f32,
    pub pause: f32,
    pub response: f32,
    pub smile_hold: f32,
    pub playful: f32,
    pub tender: f32,
    pub serious: f32,
    pub worried: f32,
    pub tired: f32,
}

impl Dialogue {
    pub fn update(&mut self, dt: f32, cue: Cue, volume: f32) {
        let speaking = cue.phase == Phase::Speaking;
        if speaking
            && (self.previous.phase != Phase::Speaking || cue.segment != self.previous.segment)
        {
            self.onset = 1.;
        }
        // A brief catch of breath on interruption, even if the core leaves
        // the phase set until the next turn. No repeated startles.
        if cue.phase == Phase::Interrupted && self.previous.phase != Phase::Interrupted {
            self.pause = 1.;
        }
        // A broad smile peaks once, then the eyes open to meet the
        // listener again even if the answer lasts several seconds.
        if cue.joy > 0.32 && self.previous.joy <= 0.32 {
            self.smile_hold = 1.65;
        }
        self.smile_hold = (self.smile_hold - dt).max(0.);
        let approach = |value: &mut f32, target: f32, speed: f32| {
            *value += (target - *value) * (1. - (-speed * dt).exp());
        };
        let listen = if cue.user_speaking {
            1.
        } else if cue.phase == Phase::Listening {
            0.24
        } else {
            0.
        };
        approach(&mut self.listen, listen, 6.5);
        approach(&mut self.speak, f32::from(speaking), 8.);
        let accent = if speaking {
            (volume + 0.32 * self.onset).min(1.)
        } else {
            0.
        };
        let rate = if accent > self.syllable { 17. } else { 8. };
        approach(&mut self.syllable, accent, rate);
        approach(&mut self.playful, cue.playful, 5.);
        approach(&mut self.tender, cue.tender, 4.);
        approach(&mut self.serious, cue.serious, 6.);
        approach(&mut self.worried, cue.worried, 5.);
        approach(&mut self.tired, cue.tired, 3.8);
        approach(&mut self.response, cue.alert, 6.);
        self.onset *= (-dt * 5.).exp();
        self.pause *= (-dt * 4.2).exp();
        self.previous = cue;
    }
}
