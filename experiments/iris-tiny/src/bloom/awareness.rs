use super::{Input, V, environment::Event, life::Life};
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::{HWND, POINT},
    Graphics::Gdi::{
        GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromPoint,
        MonitorFromWindow,
    },
    System::SystemInformation::GetTickCount,
    UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
};

const AWAY: f32 = 120.;

#[derive(Clone, Copy)]
enum Cue {
    Audio,
    Charging,
    Return,
    Monitor(V),
}

#[derive(Default)]
pub(super) struct Awareness {
    sampled: Option<Instant>,
    idle: f32,
    work: f32,
    other_monitor: Option<(HMONITOR, Instant, bool)>,
    locked: bool,
    waking: bool,
    returned_at: Option<Instant>,
    pending: Option<(Cue, Instant)>,
    playing: Option<(Cue, f32, f32)>,
    reacted: Option<Instant>,
    ambient_seen: [Option<Instant>; 3],
}

impl Awareness {
    pub fn event(&mut self, now: Instant, event: Event) {
        match event {
            Event::SessionLocked => {
                self.locked = true;
                self.waking = false;
                self.playing = None;
                self.pending = None;
                self.other_monitor = None;
                self.work = 0.;
            }
            Event::SessionUnlocked => {
                self.locked = false;
                self.returned(now);
            }
            Event::AudioChanged => self.offer(now, Cue::Audio),
            Event::PowerConnected => self.offer(now, Cue::Charging),
        }
    }

    fn offer(&mut self, now: Instant, cue: Cue) {
        if self.locked || self.idle >= AWAY {
            return;
        }
        if !matches!(self.pending, Some((Cue::Return, _))) {
            self.pending = Some((cue, now));
        }
    }

    fn returned(&mut self, now: Instant) {
        self.waking = true;
        self.returned_at = Some(now);
        self.pending = Some((Cue::Return, now));
    }

    pub fn locked(&self) -> bool {
        self.locked
    }

    pub fn away(&self) -> bool {
        self.idle > 300.
    }

    pub fn resting(&self) -> bool {
        self.idle >= AWAY
    }

    pub fn reacting(&self) -> bool {
        self.playing.is_some()
    }

    pub fn sample(&mut self, now: Instant, center: POINT, foreground: HWND) {
        let elapsed = self.sampled.map_or(0.5, |last| (now - last).as_secs_f32());
        if elapsed < 0.5 || self.locked {
            return;
        }
        self.sampled = Some(now);
        let mut info = LASTINPUTINFO {
            cbSize: size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        if unsafe { GetLastInputInfo(&mut info) } != 0 {
            // Some injected inputs can carry an out-of-order timestamp.
            let ticks = unsafe { GetTickCount() }.wrapping_sub(info.dwTime);
            if ticks <= i32::MAX as u32 {
                let idle = ticks as f32 * 0.001;
                if self.idle >= AWAY && idle < 4. {
                    self.returned(now);
                }
                self.idle = idle;
            }
        }
        // This estimate is transient and uses only the age of the last input.
        // A short interruption should preserve the current working tempo.
        let active = self.idle < 8.;
        let target = f32::from(active);
        let interval = if active { 210. } else { 42. };
        self.work += (target - self.work) * (1. - (-elapsed.min(2.) / interval).exp());

        let here = unsafe { MonitorFromPoint(center, MONITOR_DEFAULTTONULL) };
        let there = if foreground.is_null() || self.idle > 12. {
            std::ptr::null_mut()
        } else {
            unsafe { MonitorFromWindow(foreground, MONITOR_DEFAULTTONULL) }
        };
        if there.is_null() || there == here {
            self.other_monitor = None;
            return;
        }
        let (monitor, since, considered) = self.other_monitor.get_or_insert((there, now, false));
        if *monitor != there {
            (*monitor, *since, *considered) = (there, now, false);
        } else if !*considered && now.duration_since(*since) >= Duration::from_secs(24) {
            *considered = true;
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if unsafe { GetMonitorInfoW(there, &mut info) } == 0 {
                return;
            }
            let r = info.rcWork;
            let gaze = V(
                (r.left + r.right) as f32 * 0.5 - center.x as f32,
                (r.top + r.bottom) as f32 * 0.5 - center.y as f32,
                0.,
            )
            .unit();
            self.offer(now, Cue::Monitor(gaze));
        }
    }

    pub fn context(&mut self, now: Instant, input: &mut Input, low_battery: bool) {
        let just_returned = self
            .returned_at
            .is_some_and(|at| now.duration_since(at) < Duration::from_secs(2));
        input.idle_seconds = self.idle;
        input.working = self.idle < 1.6;
        input.work_load = self.work;
        input.ambient_rest = if just_returned {
            0.
        } else {
            ((self.idle - AWAY) / 90.).clamp(0., 1.)
        };
        input.ambient_reaction = self.reacting();
        input.low_battery = low_battery;
        input.returning_user = std::mem::take(&mut self.waking);
    }

    pub fn clear_reaction(&mut self) {
        self.pending = None;
        self.playing = None;
    }

    pub fn express(
        &mut self,
        now: Instant,
        dt: f32,
        available: bool,
        input: &mut Input,
        life: &mut Life,
    ) {
        if let Some((cue, raised)) = self.pending {
            if now.duration_since(raised) > Duration::from_secs(5) {
                self.pending = None;
            } else if available {
                self.pending = None;
                let follows_recent = self.reacted.is_some_and(|last| (now - last).as_secs() < 18);
                let chance = match cue {
                    Cue::Return => 0.86,
                    Cue::Audio | Cue::Charging | Cue::Monitor(_) => {
                        let index = match cue {
                            Cue::Audio => 0,
                            Cue::Charging => 1,
                            _ => 2,
                        };
                        let novelty = self.ambient_seen[index].replace(now).map_or(1., |last| {
                            ((now - last).as_secs_f32() / 150.).clamp(0.12, 1.)
                        });
                        (0.73 - 0.33 * self.work) * novelty
                    }
                };
                if self.playing.is_none()
                    && (!follows_recent || matches!(cue, Cue::Return))
                    && life.rand() < chance
                {
                    self.reacted = Some(now);
                    self.playing = Some((cue, 0., 1.1 + 0.65 * life.rand()));
                }
            }
        }
        if !available {
            self.playing = None;
        }
        if let Some((cue, age, duration)) = &mut self.playing {
            *age += dt;
            let phase = (*age / *duration).min(1.);
            let weight = (std::f32::consts::PI * phase).sin().max(0.);
            let (gaze, lift, stretch, relief) = match *cue {
                Cue::Audio => (V(0.35, -0.56, 0.), 0.38, 0.22, 0.03),
                Cue::Charging => (V(0.1, -0.28, 0.), 0.24, 0.26, 0.23),
                Cue::Return => (V(0., -0.31, 0.), 0.28, 0.52, 0.32),
                Cue::Monitor(gaze) => (gaze, 0.21, 0.08, 0.),
            };
            input.ambient_gaze = gaze * weight;
            input.ambient_lift = lift * weight;
            input.gesture.stretch = input.gesture.stretch.max(stretch * weight);
            input.gesture.relief = input.gesture.relief.max(relief * weight);
            if phase >= 1. {
                self.playing = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_return_survives_ambient_notifications_and_releases_idle_rest() {
        let now = Instant::now();
        let mut awareness = Awareness {
            idle: 260.,
            ..Default::default()
        };
        awareness.event(now, Event::SessionLocked);
        awareness.event(now, Event::AudioChanged);
        assert!(awareness.locked());
        assert!(awareness.pending.is_none());

        awareness.event(now, Event::SessionUnlocked);
        awareness.event(now, Event::PowerConnected);
        assert!(!awareness.locked());
        assert!(matches!(awareness.pending, Some((Cue::Return, _))));
        let mut frame = Input::default();
        awareness.context(now, &mut frame, true);
        assert!(frame.returning_user);
        assert!(frame.low_battery);
        assert_eq!(frame.ambient_rest, 0.);
        awareness.context(now, &mut frame, true);
        assert!(!frame.returning_user);
    }
}
