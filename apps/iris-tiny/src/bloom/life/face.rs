use super::{Input, Life, V};

/// Dimensions in body radii. Round ends and straight sides are independent,
/// so an oval can shrink into a short, straight line with rounded ends.
#[derive(Clone, Copy, Default)]
pub(in crate::bloom) struct Eye {
    pub width: f32,
    pub height: f32,
    pub cap: f32,
    pub angle: f32,
    pub cheek: f32,
    pub lid: f32,
    pub offset: V,
}

impl Eye {
    pub fn signature(self) -> [i32; 8] {
        [
            self.width,
            self.height,
            self.cap,
            self.angle,
            self.cheek,
            self.lid,
            self.offset.0,
            self.offset.1,
        ]
        .map(|v| (v * 2048.).round() as i32)
    }
}

pub(super) fn ease(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

impl Life {
    pub(super) fn awake(&self) -> f32 {
        (1. - ease((self.sleep.x - 0.34) / 0.55)) * (1. - 1.6 * self.bud_amount).max(0.)
    }

    pub(super) fn update_face(&mut self, i: &Input, focus: f32) {
        let awake = self.awake();
        let active = f32::from(!i.reduced) * awake;
        let present = active * f32::from(!i.menu && i.grip.is_none() && !i.airborne);
        let d = &self.dialogue;
        let shy = self.shy.x * active;
        let tired = d.tired * present;
        let worry = d.worried * present;
        let stern = self.squint.x.clamp(0., 1.) * active;
        let curious = self.curiosity.x * active;
        let thinking = self.pondering.x.clamp(0., 1.) * active;
        let alert = self.wide.x.clamp(0., 1.) * active;
        let listening = d.listen * present;
        let emphasis = (d.syllable - 0.25 * d.speak) * present;
        let music = present * f32::from(!self.engaged) * (1. - 0.75 * alert) * (1. - 0.45 * stern);
        let savor = i.dance.ease * music;
        let beat = i.dance.focus * music * (1. - savor);
        let joy = self.delight.x.clamp(0., 1.) * active * (1. - worry.max(tired));
        let motion = self.lids.motion;
        let smile = ease((joy - 0.12) / 0.66).max(0.45 * music * i.dance.delight);
        let warmth = motion.warmth * present;
        let glance = self.gaze[0].x * awake;
        let looking_up = self.gaze[1].x * awake;
        let wonder = (alert + 0.32 * listening + 0.22 * curious).min(1.);
        let asymmetry =
            thinking * 0.32 + (self.posture.x - glance) * 0.16 * curious + 0.08 * beat * glance;
        self.blush =
            (0.32 * shy + 0.42 * joy + 0.16 * warmth + 0.12 * d.tender * present).min(0.58);
        for (k, eye) in self.eyes.iter_mut().enumerate() {
            let side = 2. * k as f32 - 1.;
            let blink = motion.lids[k] * active;
            let close = 1. - awake * (1. - blink) * (1. - savor);
            let happy = smile.max(0.42 * warmth);
            // A questioning look lifts one eye while its partner narrows.
            let narrow = (0.52 * stern
                + 0.28 * shy
                + (0.70 + 0.09 * self.breath.sin()) * tired
                + 0.15 * beat
                + thinking * (0.34 - side * 0.21))
                .clamp(0., 0.84);
            let round = wonder.powi(2);
            let open =
                (1. - narrow) * (1. + 0.14 * wonder + 0.12 * emphasis + 0.25 * side * asymmetry);
            let radius =
                0.055 + 0.023 * wonder + 0.021 * round + 0.008 * worry + 0.006 * side * glance
                    - 0.006 * shy;
            // Lift the cheek into the bottom of a plump oval. The two
            // corners never bend into an arch, even on a full smile.
            let width = radius + (0.074 - radius) * happy;
            let height = (0.055 + 0.025 * round) * open;
            let height = height + (0.064 - height) * happy;
            let lid = 0.071 + 0.007 * warmth + 0.005 * (1. - awake);
            *eye = Eye {
                width: width + (lid - width) * close,
                height: height + (0.021 - height) * close,
                cap: 0.052 * open * (1. - round) * (1. - happy) * (1. - close),
                cheek: happy * (1. - close),
                lid: close,
                angle: (1. - close)
                    * (side * (0.28 * shy + 0.41 * worry - 0.54 * stern)
                        + glance * (0.13 * curious + 0.06 * thinking + 0.12 * beat))
                    - side * close * (0.022 + 0.135 * warmth),
                offset: V(
                    glance * (0.036 + 0.016 * active * focus)
                        + music * i.dance.yaw * 0.08
                        + motion.gaze.0 * present
                        + side * (0.014 * wonder - 0.009 * shy + 0.008 * happy),
                    looking_up * 0.039 + 0.035 * shy + 0.026 * tired + 0.023 * worry
                        - 0.019 * alert
                        - 0.012 * curious
                        - 0.013 * emphasis
                        - 0.023 * happy
                        + 0.010 * blink
                        + motion.gaze.1 * present
                        - side * asymmetry * 0.075
                        + music * i.dance.pitch * 0.05,
                    0.,
                ),
            };
        }
    }
}
