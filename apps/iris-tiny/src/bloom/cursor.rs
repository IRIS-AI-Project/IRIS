use super::{R, V, render::EYE_ORIGIN};
use std::time::Instant;
use windows_sys::Win32::UI::WindowsAndMessaging::{CURSOR_SHOWING, CURSORINFO, GetCursorInfo};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Response {
    Watch,
    Flinch,
    Follow,
    Reach,
    Pet,
}

#[derive(Default)]
pub(super) struct Cursor {
    previous: Option<(Instant, V, V)>,
    nearby: bool,
    entry_speed: f32,
    still: f32,
    reached: bool,
    speed: f32,
    stroke: f32,
    direction: f32,
    reversals: u8,
    pub gaze: V,
    pub departure: Option<V>,
}

impl Cursor {
    pub fn sample(&mut self, now: Instant, center: V, angle: f32) {
        let mut info = CURSORINFO {
            cbSize: std::mem::size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        let position = (unsafe { GetCursorInfo(&mut info) } != 0
            && info.flags & CURSOR_SHOWING != 0)
            .then(|| V::from(info.ptScreenPos));
        self.update(now, position, center, angle);
    }

    fn update(&mut self, now: Instant, position: Option<V>, center: V, angle: f32) {
        let Some(position) = position else {
            let departure = self.nearby.then_some(self.gaze);
            *self = Self {
                departure,
                ..Self::default()
            };
            return;
        };
        let relative = position - center;
        let local = relative.rotate((-angle).sin_cos()) * (1. / R);
        let gaze = ((local - EYE_ORIGIN) * (1. / 1.35)).limit(1.);
        let previous = self.previous.replace((now, position, center));
        let Some((then, last, _)) = previous.filter(|(then, _, last_center)| {
            now.duration_since(*then).as_secs_f32() <= 0.21 && (center - *last_center).len() <= 8.
        }) else {
            *self = Self {
                previous: Some((now, position, center)),
                gaze,
                ..Self::default()
            };
            return;
        };
        let dt = now.duration_since(then).as_secs_f32().max(0.001);
        let velocity = (position - last) * (1. / (dt * R));
        let speed = velocity.len();
        let nearby = relative.len() < R * if self.nearby { 1.85 } else { 1.55 };
        self.entry_speed = if nearby && !self.nearby { speed } else { 0. };
        self.departure = (self.nearby && !nearby && speed > 3.6).then_some(self.gaze);
        self.nearby = nearby;
        self.reached &= nearby;
        self.gaze = gaze;
        self.speed += (speed.min(16.) - self.speed) * (1. - (-dt * 17.).exp());
        self.still = if nearby && self.speed < 0.17 {
            self.still + dt
        } else {
            0.
        };

        let crown = local.0.abs() < 0.88 && (-1.10..-0.44).contains(&local.1);
        if !crown || speed > 3.2 || velocity.1.abs() > 1.8 {
            self.stroke = 0.;
            self.direction = 0.;
            self.reversals = 0;
        } else if (0.25..=2.8).contains(&velocity.0.abs()) {
            let direction = velocity.0.signum();
            if direction != self.direction {
                if self.stroke >= 0.12 {
                    self.reversals = self.reversals.saturating_add(1);
                }
                self.direction = direction;
                self.stroke = 0.;
            }
            self.stroke += dt;
        } else if self.still > 0.24 {
            self.stroke = 0.;
            self.direction = 0.;
            self.reversals = 0;
        }
    }

    pub fn nearby(&self) -> bool {
        self.nearby
    }

    pub fn response(&self, curiosity: f32, dwell: f32) -> Option<Response> {
        if self.reversals >= 2 && self.stroke > 0.09 {
            Some(Response::Pet)
        } else if self.departure.is_some() {
            Some(Response::Follow)
        } else if self.entry_speed > 5. {
            Some(Response::Flinch)
        } else if self.entry_speed > 0.24 {
            Some(Response::Watch)
        } else if !self.reached && curiosity > 0.40 && self.still > dwell && self.gaze.len() > 0.67
        {
            Some(Response::Reach)
        } else {
            None
        }
    }

    pub fn consume(&mut self, response: Response) {
        self.reached |= response == Response::Reach;
        if response == Response::Pet {
            self.reversals = 0;
            self.stroke = 0.;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn pet_requires_multiple_gentle_strokes_on_the_crown() {
        for (height, distance, pet) in [
            (-0.74, 0.065, true),
            (0., 0.065, false),
            (-0.74, 0.2, false),
        ] {
            let start = Instant::now();
            let mut cursor = Cursor::default();
            let path = [0, 1, 2, 3, 4, 3, 2, 1, 0, 1, 2, 3];
            for (step, x) in path.into_iter().enumerate() {
                cursor.update(
                    start + Duration::from_millis(step as u64 * 40),
                    Some(V((x as f32 - 2.) * distance * R, height * R, 0.)),
                    V::default(),
                    0.,
                );
                assert_eq!(
                    cursor.response(1., 1.6) == Some(Response::Pet),
                    pet && step == path.len() - 1
                );
            }
        }
    }

    #[test]
    fn a_stationary_pointer_gets_one_reach_and_leaving_remembers_its_gaze() {
        let start = Instant::now();
        let mut cursor = Cursor::default();
        let at = V(1.2 * R, -0.5 * R, 0.);
        for step in 0..50 {
            cursor.update(
                start + Duration::from_millis(step * 40),
                Some(at),
                V::default(),
                0.,
            );
        }
        assert!(cursor.response(1., 1.6) == Some(Response::Reach));
        cursor.consume(Response::Reach);
        assert!(cursor.response(1., 1.6).is_none());
        cursor.update(start + Duration::from_secs(2), None, V::default(), 0.);
        assert!(cursor.response(1., 1.6) == Some(Response::Follow));
        assert!(cursor.departure.is_some_and(|gaze| gaze.0 > 0.65));
    }

    #[test]
    fn a_sampling_gap_or_moving_support_does_not_make_a_cursor_gesture() {
        let start = Instant::now();
        let mut cursor = Cursor::default();
        let at = Some(V(100., -50., 0.));
        cursor.update(start, at, V::default(), 0.);
        cursor.update(start + Duration::from_millis(32), at, V(80., 0., 0.), 0.);
        assert!(cursor.response(1., 1.6).is_none());
        cursor.update(
            start + Duration::from_secs(2),
            Some(V(73., -54., 0.)),
            V(80., 0., 0.),
            0.,
        );
        assert!(cursor.response(1., 1.6).is_none());
    }
}
