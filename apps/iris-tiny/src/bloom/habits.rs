//! Slow, bounded priors for Life and Roam. Only Profile crosses a restart.
use super::{Desktop, V, roam::Idle, win};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Foundation::{RECT, SYSTEMTIME},
    Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW},
    System::SystemInformation::GetLocalTime,
};

#[derive(Default, Copy, Clone, Serialize, Deserialize)]
struct Estimate {
    value: f32,
    // Limit reinforcement across restarts too, even during a burst of play.
    used: f32,
}
impl Estimate {
    fn learn(&mut self, goal: f32, rate: f32, cap: f32) {
        let weight = rate.min((cap - self.used).max(0.));
        self.value += (goal.clamp(-1., 1.) - self.value) * weight;
        self.used += weight;
    }
    fn fade(&mut self, factor: f32) {
        self.value = self.value.clamp(-1., 1.) * factor;
        if factor < 1. {
            self.used = 0.;
        }
    }
}

// Coarse zones, relative to a work area. No HWNDs, device names or coordinates.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Zone {
    screen: i8,
    row: u8,
    col: u8,
}
impl Zone {
    fn at(center: V, area: RECT, ledge: bool) -> Self {
        let bin = |v: f32, origin: i32, end: i32, n: f32| {
            (((v - origin as f32) / (end - origin).max(1) as f32 * n).floor()).clamp(0., n - 1.)
                as u8
        };
        let axis = |a: i32, b: i32| {
            if b <= 0 {
                -1
            } else if a > 128 {
                1
            } else {
                0
            }
        };
        Self {
            screen: axis(area.left, area.right) + 3 * axis(area.top, area.bottom),
            col: bin(center.0, area.left, area.right, 14.),
            row: if ledge {
                bin(center.1, area.top, area.bottom, 5.)
            } else {
                5
            },
        }
    }
    fn current(d: &Desktop) -> Self {
        Self::at(
            d.center,
            win::work_area(d.center.point()),
            d.support.is_some(),
        )
    }
}
#[derive(Serialize, Deserialize)]
struct Place {
    zone: Zone,
    affinity: Estimate,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Profile {
    day: u64,
    curiosity: Estimate,
    calm: Estimate,
    play: Estimate,
    independence: Estimate,
    lean: Estimate,
    stride: Estimate,
    perch: Estimate,
    turn: Estimate,
    idle: [Estimate; 5],
    rhythm: [Estimate; 6],
    places: Vec<Place>,
}
fn day() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        / 86400
}
fn block() -> usize {
    let mut time = SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut time) };
    usize::from(time.wHour / 4).min(5)
}
impl Profile {
    fn age(&mut self, today: u64) {
        let days = today.saturating_sub(self.day);
        let factor = (-((days.min(3650) as f32) / 21.)).exp2();
        self.day = today;
        for v in [
            &mut self.curiosity,
            &mut self.calm,
            &mut self.play,
            &mut self.independence,
            &mut self.lean,
            &mut self.stride,
            &mut self.perch,
            &mut self.turn,
        ]
        .into_iter()
        .chain(&mut self.rhythm)
        .chain(&mut self.idle)
        {
            v.fade(factor);
        }
        self.places.truncate(32);
        for p in &mut self.places {
            p.affinity.fade(factor);
        }
        self.places
            .retain(|p| p.affinity.value.abs() > 0.002 || p.affinity.used > 0.);
    }
    fn mark(&mut self, zone: Zone, goal: f32, rate: f32) {
        if let Some(p) = self.places.iter_mut().find(|p| p.zone == zone) {
            p.affinity.learn(goal, rate, 0.19);
            return;
        }
        if self.places.len() >= 32 {
            let (idx, _) = self
                .places
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| a.affinity.value.abs().total_cmp(&b.affinity.value.abs()))
                .unwrap();
            self.places.swap_remove(idx);
        }
        let mut affinity = Estimate::default();
        affinity.learn(goal, rate, 0.19);
        self.places.push(Place { zone, affinity });
    }
}

// All zeroes reproduce the baseline temperament. Values never override a
// manual setting or make a physically unavailable destination eligible.
#[derive(Default, Copy, Clone)]
pub(super) struct Traits {
    pub curious: f32,
    pub calm: f32,
    pub playful: f32,
    pub independent: f32,
    pub lean: f32,
    pub stride: f32,
    pub rest: f32,
    pub comfort: f32,
    pub turn: f32,
}

struct Carry {
    start: V,
    from: Option<Zone>,
    fast: f32,
    returned: bool,
    idle: Option<(Idle, f32)>,
}
struct Placement {
    zone: Zone,
    seconds: f32,
}
#[derive(Default)]
struct Session {
    carry: Option<Carry>,
    pending: Option<Placement>,
    since_hop: Option<f32>,
    sample: f32,
    working: f32,
    present: f32,
    contacts: f32,
    stable: f32,
    learned_nap: bool,
    comfort: f32,
    refresh: f32,
    flush: f32,
}
pub(super) struct Memory {
    path: PathBuf,
    profile: Profile,
    run: Session,
    enabled: bool,
    dirty: bool,
    slot: usize,
}
impl Memory {
    pub fn new(path: PathBuf, enabled: bool) -> Self {
        let mut data = Self {
            path,
            profile: Profile::default(),
            enabled,
            dirty: false,
            run: Session::default(),
            slot: block(),
        };
        if enabled {
            data.load();
        }
        data
    }
    fn load(&mut self) {
        self.profile = fs::metadata(&self.path)
            .ok()
            .filter(|m| m.len() < 32768)
            .and_then(|_| fs::read(&self.path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        self.profile.age(day());
        self.slot = block();
    }
    pub fn enable(&mut self, enabled: bool) -> io::Result<()> {
        if enabled == self.enabled {
            return Ok(());
        }
        if enabled {
            self.load();
        } else {
            self.save()?;
        }
        self.enabled = enabled;
        self.run = Session::default();
        Ok(())
    }
    pub fn reset(&mut self) -> io::Result<()> {
        for path in [&self.path.with_extension("tmp"), &self.path] {
            match fs::remove_file(path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        self.profile = Profile::default();
        self.profile.age(day());
        self.run = Session::default();
        self.dirty = false;
        Ok(())
    }
    pub fn save(&mut self) -> io::Result<()> {
        if !self.enabled || !self.dirty {
            return Ok(());
        }
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = self.path.with_extension("tmp");
        fs::write(&tmp, serde_json::to_vec(&self.profile)?)?;
        unsafe {
            win::checked(MoveFileExW(
                win::wide(&tmp).as_ptr(),
                win::wide(&self.path).as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            ))?;
        }
        self.dirty = false;
        Ok(())
    }
    pub fn placing(&self) -> bool {
        self.enabled && self.run.pending.is_some()
    }
    pub fn traits(&self) -> Traits {
        if !self.enabled {
            return Traits::default();
        }
        let p = &self.profile;
        Traits {
            curious: p.curiosity.value,
            calm: p.calm.value,
            playful: p.play.value,
            independent: p.independence.value,
            lean: p.lean.value,
            stride: p.stride.value,
            rest: p.rhythm[self.slot].value,
            comfort: self.run.comfort,
            turn: p.turn.value,
        }
    }
    pub fn idle_affinity(&self, style: Idle) -> f32 {
        if self.enabled {
            self.profile.idle[style as usize].value
        } else {
            0.
        }
    }
    pub fn affinity(&self, point: V, area: RECT, ledge: bool) -> f32 {
        if !self.enabled {
            return 0.;
        }
        let zone = Zone::at(point, area, ledge);
        let x = (point.0 - area.left as f32) * 14. / (area.right - area.left).max(1) as f32 - 0.5;
        let mut score = 0.;
        for p in &self.profile.places {
            if p.zone.screen != zone.screen || p.zone.row != zone.row {
                continue;
            }
            // A broad attraction gradient can guide several short hops.
            let delta = (x - p.zone.col as f32).abs();
            let scale = if p.affinity.value > 0. { 0.32 } else { 1.15 };
            score += p.affinity.value / (1. + scale * delta * delta);
        }
        (score + self.profile.perch.value * if ledge { 0.14 } else { -0.14 }).clamp(-1., 1.)
    }
    pub fn grab(&mut self, d: &Desktop) {
        if !self.enabled {
            return;
        }
        self.run.contacts += 1.;
        self.run.carry = Some(Carry {
            start: d.center,
            from: d.grounded.then(|| Zone::current(d)),
            fast: 0.,
            returned: self.run.since_hop.is_some_and(|s| s < 8.) || self.run.pending.is_some(),
            idle: d.roam.idle_style(),
        });
        self.run.pending = None;
        self.run.since_hop = None;
    }
    pub fn hop(&mut self) {
        if self.enabled {
            self.run.since_hop = Some(0.);
            self.run.pending = None;
        }
    }
    pub fn clear_session(&mut self) {
        self.run = Session::default();
        let _ = self.save();
    }
    pub fn observe(&mut self, d: &Desktop, dt: f32, working: bool, away: bool) {
        if !self.enabled {
            return;
        }
        let r = &mut self.run;
        let p = &mut self.profile;
        let still = d.grounded && d.drag.is_none() && d.velocity.len() < 1.;
        r.stable = if still { r.stable + dt } else { 0. };
        if let Some(age) = &mut r.since_hop {
            *age += dt;
            if *age > 8. && still {
                if !away {
                    p.independence.learn(0.8, 0.008, 0.065);
                    self.dirty = true;
                }
                r.since_hop = None;
            }
        }
        if let Some(carry) = &mut r.carry {
            if d.drag.is_some() {
                carry.fast = carry.fast.max(d.velocity.len());
            }
            if still {
                let target = Zone::current(d);
                let delta = d.center - carry.start;
                let gentle = carry.fast < 900.;
                p.play.learn(if gentle { -0.28 } else { 1. }, 0.024, 0.08);
                p.calm.learn(if gentle { 0.7 } else { -0.65 }, 0.018, 0.076);
                // A throw says more about play than about where to sleep.
                if delta.len() > 42. {
                    p.stride.learn((delta.len() - 190.) / 250., 0.028, 0.08);
                    if gentle && delta.0.abs() > 42. {
                        p.turn.learn(delta.0.signum(), 0.006, 0.06);
                    }
                    // Repeatedly moving Bloom during a gesture makes that
                    // gesture a little less likely. Late interruptions carry
                    // little information about the user's preference.
                    if let Some((style, progress)) = carry.idle {
                        p.idle[style as usize].learn(-(1. - progress), 0.008, 0.018);
                    }
                    if let Some(from) = carry.from.filter(|z| *z != target) {
                        p.mark(
                            from,
                            -1.,
                            if carry.returned {
                                0.104
                            } else if gentle {
                                0.027
                            } else {
                                0.009
                            },
                        );
                        if carry.returned {
                            p.independence.learn(-1., 0.055, 0.085);
                        }
                    }
                    if gentle {
                        r.pending = Some(Placement {
                            zone: target,
                            seconds: 0.,
                        });
                    }
                }
                r.carry = None;
                self.dirty = true;
            }
        }
        if let Some(candidate) = &mut r.pending {
            if still {
                candidate.seconds += dt;
            }
            if candidate.seconds >= 9. {
                if Zone::current(d) == candidate.zone {
                    p.mark(candidate.zone, 1., 0.088);
                    p.perch
                        .learn(if d.support.is_some() { 1. } else { -1. }, 0.027, 0.075);
                    self.dirty = true;
                    r.flush = r.flush.max(295.);
                }
                r.pending = None;
            }
        }
        r.refresh -= dt;
        if r.refresh <= 0. {
            r.refresh = 1.;
            let area = win::work_area(d.center.point());
            self.run.comfort = self.affinity(d.center, area, d.support.is_some());
        }
        let r = &mut self.run;
        let p = &mut self.profile;
        let nest = d.scene.life.sleep_side();
        if nest.abs() < 0.08 {
            r.learned_nap = false;
        }
        if !away && !r.learned_nap && nest.abs() > 0.65 && r.stable > 15. {
            p.lean.learn(nest.signum(), 0.016, 0.055);
            r.learned_nap = true;
            self.dirty = true;
        }
        r.sample += dt;
        if !away {
            r.present += dt;
            if working {
                r.working += dt;
            }
        }
        if r.sample >= 60. {
            p.age(day());
            self.slot = block();
            if r.present > 15. {
                let activity = r.working / r.present;
                p.rhythm[self.slot].learn(1. - 2. * activity, 0.006, 0.09);
                p.curiosity.learn(
                    (r.contacts * 0.72 - 0.1).clamp(-1., 1.),
                    if r.contacts > 0. { 0.018 } else { 0.0006 },
                    0.08,
                );
                p.calm.learn(0.48 - 0.68 * r.contacts, 0.0008, 0.068);
                self.dirty = true;
            }
            r.sample = 0.;
            r.present = 0.;
            r.working = 0.;
            r.contacts = 0.;
        }
        r.flush += dt;
        if r.flush >= 300. {
            r.flush = 0.;
            let _ = self.save();
        }
    }
}
impl Drop for Memory {
    fn drop(&mut self) {
        let _ = self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_learning_survives_reload_and_can_be_disabled_or_erased() {
        let path = std::env::temp_dir().join(format!(
            "tiny-test-{}-{}.json",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut m = Memory::new(path.clone(), true);
        let zone = Zone {
            screen: 0,
            row: 5,
            col: 3,
        };
        for _ in 0..100 {
            m.profile.mark(zone, 1., 0.088);
            m.profile.play.learn(1., 0.024, 0.08);
        }
        m.dirty = true;
        let initial = m.traits().playful;
        assert!(initial > 0. && initial <= 0.08);
        m.enable(false).unwrap();
        assert_eq!(m.traits().playful, 0.);
        m.enable(true).unwrap();
        assert_eq!(m.traits().playful, initial);
        let weight = m.profile.places[0].affinity.value;
        m.profile.age(day() + 21);
        assert!((m.profile.places[0].affinity.value - weight * 0.5).abs() < 0.0001);
        m.reset().unwrap();
        assert!(!path.exists() && m.profile.places.is_empty() && m.traits().playful == 0.);
    }
}
