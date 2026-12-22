use super::{GRAVITY, R, V};
use std::{mem::size_of, time::Instant};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromPoint},
};

pub(super) struct Perch {
    pub hwnd: HWND,
    rect: RECT,
    sampled: Instant,
    velocity: V,
    acceleration: V,
}

pub(super) enum Contact {
    Hold { center: V, acceleration: V },
    Release { center: V, velocity: V },
    Lost,
}

// Keep the physical footprint inside a monitor's work area. In particular,
// MonitorFromPoint with the nearest fallback would accept a gap between screens.
pub(super) fn work_fits(rect: RECT) -> bool {
    let Some(a) = monitor_work(rect.left, rect.top) else {
        return false;
    };
    if rect.right <= a.right && rect.bottom <= a.bottom {
        return true;
    }
    let Some(b) = monitor_work(rect.right - 1, rect.bottom - 1) else {
        return false;
    };
    // At a seam both work areas must cover the entire span of the bud.
    // This leaves a gap when either side reserves space for the taskbar.
    (a.right >= b.left && a.bottom >= rect.bottom && b.top <= rect.top)
        || (a.bottom >= b.top && a.right >= rect.right && b.left <= rect.left)
}

fn monitor_work(x: i32, y: i32) -> Option<RECT> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let monitor = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL) };
    if monitor.is_null() || unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
        return None;
    }
    let r = info.rcWork;
    (x >= r.left && x < r.right && y >= r.top && y < r.bottom).then_some(r)
}

pub(super) fn footprint(center: V, margin: f32) -> RECT {
    RECT {
        left: (center.0 - R - margin).floor() as i32,
        top: (center.1 - R - margin).floor() as i32,
        right: (center.0 + R + margin).ceil() as i32,
        bottom: (center.1 + R).ceil() as i32,
    }
}

impl Perch {
    pub fn new(hwnd: HWND, rect: RECT, now: Instant) -> Self {
        Self {
            hwnd,
            rect,
            sampled: now,
            velocity: V::default(),
            acceleration: V::default(),
        }
    }

    pub fn moving(&self) -> bool {
        self.velocity.len() > 5. || self.acceleration.len() > 70.
    }

    pub fn carry(&self) -> V {
        self.velocity.limit(760.)
    }

    pub fn follow(&mut self, before: V, rect: RECT, now: Instant, dt: f32) -> Contact {
        let left = (rect.left - self.rect.left) as f32;
        let right = (rect.right - self.rect.right) as f32;
        let dx = if left.abs() <= right.abs() {
            left
        } else {
            right
        };
        let dy = (rect.top - self.rect.top) as f32;
        let delta = V(dx, dy, 0.);
        let inset = (R * 0.62).min((rect.right - rect.left) as f32 * 0.5);
        let center = V(
            (before.0 + dx).clamp(rect.left as f32 + inset, rect.right as f32 - inset),
            rect.top as f32 - R,
            0.,
        );
        if rect.right - rect.left < (R * 1.24).ceil() as i32 {
            return Contact::Lost;
        }
        let elapsed = now.duration_since(self.sampled).as_secs_f32();
        let changed = delta.len() > 0.;
        let mut acceleration = (center.0 - before.0 - dx) * 55.;
        let last = self.velocity;
        let mut vertical = 0.;
        if changed || (elapsed >= 0.065 && last.len() > 0.) {
            self.sampled = now;
            let sample_dt = elapsed.clamp(0.012, 0.065);
            let continuous =
                delta.len() < 2.45 * R && (elapsed <= 0.15 || (changed && delta.len() < 0.68 * R));
            let measured = delta * (1. / sample_dt);
            if continuous {
                let change = measured - last;
                let v = V(measured.0, measured.1, 0.).limit(2300.);
                // A ledge cannot pull Bloom down. Ordinary drag jitter stays
                // within the allowance for one irregular WinEvent sample.
                let drop_speed = if elapsed > 0.15 { 570. } else { 390. };
                if changed
                    && change.1 > (GRAVITY * sample_dt * 1.18).max(155.)
                    && measured.1 > drop_speed
                {
                    return Contact::Release {
                        center: before,
                        velocity: self.carry(),
                    };
                }
                // The platform caught up with Bloom on the way up. A strong
                // brake leaves her moving up from its newest contact point.
                if last.1 < -395. && change.1 > 285. && measured.1 > last.1 * 0.47 {
                    return Contact::Release {
                        center: center - V(0., 1., 0.),
                        velocity: self.carry(),
                    };
                }
                self.velocity = if changed {
                    last * 0.28 + v * 0.72
                } else {
                    V::default()
                };
                acceleration += change.0 / sample_dt;
                vertical = change.1 / sample_dt;
            } else {
                self.velocity = V::default();
            }
        }
        self.rect = rect;
        let response = 1. - (-dt * 20.).exp();
        let force = V(acceleration, vertical, 0.).limit(3600.);
        self.acceleration = self.acceleration * (1. - response) + force * response;
        Contact::Hold {
            center,
            acceleration: self.acceleration,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ptr::null_mut, time::Duration};

    fn rect(left: i32, top: i32, right: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom: top + 400,
        }
    }

    #[test]
    fn steady_window_carries_bloom_and_resize_keeps_the_foot_on_the_edge() {
        let start = Instant::now();
        let mut perch = Perch::new(null_mut(), rect(0, 400, 450), start);
        let mut center = V(180., 400. - R, 0.);
        for i in 1..=4 {
            let time = start + Duration::from_millis(i * 24);
            let Contact::Hold { center: next, .. } = perch.follow(
                center,
                rect(i as i32 * 7, 400, 450 + i as i32 * 7),
                time,
                0.024,
            ) else {
                panic!("ordinary translation dropped the contact")
            };
            center = next;
        }
        assert_eq!(center.0, 208.);
        let time = start + Duration::from_millis(120);
        let Contact::Hold { center, .. } = perch.follow(center, rect(28, 400, 180), time, 0.024)
        else {
            panic!("resize dropped the contact")
        };
        assert!(center.0 < 180. - R * 0.61);
        assert_eq!(center.1, 400. - R);
    }

    #[test]
    fn sudden_downward_motion_breaks_contact_and_upward_braking_launches() {
        let start = Instant::now();
        let mut perch = Perch::new(null_mut(), rect(0, 500, 450), start);
        let center = V(170., 500. - R, 0.);
        let t1 = start + Duration::from_millis(24);
        assert!(matches!(
            perch.follow(center, rect(0, 519, 450), t1, 0.024),
            Contact::Release { center: at, .. } if at.1 == center.1
        ));

        let mut perch = Perch::new(null_mut(), rect(0, 500, 450), start);
        let Contact::Hold { center, .. } = perch.follow(center, rect(0, 476, 450), t1, 0.024)
        else {
            panic!("rising platform must push Bloom up")
        };
        let t2 = t1 + Duration::from_millis(68);
        assert!(matches!(
            perch.follow(center, rect(0, 476, 450), t2, 0.032),
            Contact::Release { velocity, .. } if velocity.1 < -395.
        ));
    }
}
