use super::V;
use std::f32::consts::TAU;

/// Only a hand release can arm a roll. The clock starts on the floor,
/// after any bounces from a high throw.
#[derive(Default)]
pub(super) enum Toss {
    #[default]
    Idle,
    Waiting,
    Rolling {
        side: f32,
        phase: f32,
        duration: f32,
    },
}

/// When caught halfway through a turn, right the body by the shorter arc.
/// The remaining angle belongs to the grip and expires with it.
pub(super) fn caught_angle(angle: f32) -> f32 {
    let (sin, cos) = angle.sin_cos();
    sin.atan2(cos)
}

impl Toss {
    pub fn from_release(velocity: V) -> Self {
        let speed = velocity.0.abs();
        if speed >= 360. && speed > velocity.1.abs() * 1.15 {
            Self::Waiting
        } else {
            Self::Idle
        }
    }

    pub fn active(&self) -> bool {
        !matches!(self, Self::Idle)
    }

    /// The travel and the turn share a clock. Friction increases toward
    /// the end so she comes to rest on her base without a long slide.
    pub fn floor_step(&mut self, h: f32, vx: &mut f32) -> Option<f32> {
        if matches!(self, Self::Waiting) {
            let strength = ((vx.abs() - 360.) / 1550.).clamp(0., 1.);
            *self = Self::Rolling {
                side: vx.signum(),
                phase: 0.,
                duration: 0.74 - 0.24 * strength,
            };
        }
        let Self::Rolling {
            phase,
            duration,
            side,
        } = self
        else {
            *vx *= (-5.4 * h).exp();
            if vx.abs() < 4. {
                *vx = 0.;
            }
            return None;
        };
        let remaining = 1. - *phase;
        *phase = (*phase + h / *duration).min(1.);
        *vx *= ((1. - *phase) / remaining).powi(2);
        if *phase == 1. {
            let direction = *side;
            *self = Self::Idle;
            return Some(direction);
        }
        None
    }

    pub fn angle(&self) -> f32 {
        match *self {
            Self::Rolling { side, phase, .. } => {
                side * TAU * (1. - (1. - phase).powi(2) * (1. + 0.82 * phase))
            }
            _ => 0.,
        }
    }
}

/// Keep just one reversible transition, independent of the menu's bouncy
/// scale spring and of any elapsed time spent reading the menu.
#[derive(Default)]
pub(super) struct MenuTurn(f32);

impl MenuTurn {
    pub fn step(&mut self, dt: f32, opening: bool, motion: bool) -> f32 {
        if !motion {
            self.0 = 0.;
            return 0.;
        }
        let rate = if opening { 1. / 0.46 } else { -1. / 0.42 };
        self.0 = (self.0 + dt * rate).clamp(0., 1.);
        self.angle()
    }

    pub fn close_in_place(&mut self, scale: f32, motion: bool) -> f32 {
        self.0 = if motion {
            self.0.min(scale.clamp(0., 1.))
        } else {
            0.
        };
        self.angle()
    }

    pub fn angle(&self) -> f32 {
        let t = self.0;
        TAU * t * t * (3. - 2. * t)
    }

    pub fn active(&self) -> bool {
        self.0 > 0.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_side_throw_rolls_once_and_stops() {
        assert!((caught_angle(TAU * 0.9) + TAU * 0.1).abs() < 1e-5);
        assert!((caught_angle(-TAU * 0.9) - TAU * 0.1).abs() < 1e-5);
        for v in [V(220., 0., 0.), V(420., 1200., 0.), V(0., -750., 0.)] {
            assert!(!Toss::from_release(v).active());
        }
        for mut speed in [-2000., -380., 600., 1580.] {
            let mut toss = Toss::from_release(V(speed, -80., 0.));
            let side = speed.signum();
            let mut landings = 0;
            let mut previous = 0.;
            assert_eq!(toss.angle(), 0.);
            for _ in 0..180 {
                if let Some(direction) = toss.floor_step(0.01, &mut speed) {
                    assert_eq!(direction, side);
                    assert!(previous > TAU - 0.01);
                    landings += 1;
                }
                let angle = toss.angle() * side;
                if toss.active() {
                    assert!(angle >= previous && angle <= TAU);
                    previous = angle;
                }
            }
            assert_eq!(landings, 1);
            assert_eq!((toss.angle(), speed), (0., 0.));
        }
    }

    #[test]
    fn menu_reverses_from_current_position_and_stops_at_both_ends() {
        let mut turn = MenuTurn::default();
        let partial = turn.step(0.19, true, true);
        let back = turn.step(0.01, false, true);
        assert!(back > 0. && back < partial && partial - back < 0.25);
        assert!(turn.step(0.02, true, true) > partial);
        assert_eq!(turn.step(2., true, true), TAU);
        assert_eq!(turn.step(30., true, true), TAU);
        assert_eq!(turn.step(1., false, true), 0.);
        assert!(!turn.active());
        turn.step(0.2, true, true);
        assert_eq!(turn.close_in_place(0., true), 0.);
        assert_eq!(turn.step(0.4, true, false), 0.);
    }
}
