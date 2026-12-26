use super::loopback::Sample;
use std::time::{Duration, Instant};

const HZ: u64 = 100;
const MIN_PERIOD: usize = 31;
const MAX_PERIOD: usize = 110;
const HISTORY: usize = 800;

#[derive(Clone, Copy)]
pub(in crate::bloom) struct Beat {
    pub at: Instant,
    pub period: f32,
    pub index: u64,
    pub accent: f32,
    pub confidence: f32,
}

#[derive(Clone, Copy)]
pub(in crate::bloom) struct Attack {
    pub at: Instant,
    pub strength: f32,
    pub color: f32,
}

#[derive(Clone, Copy, Default)]
pub(in crate::bloom) struct Music {
    pub beat: Option<Beat>,
    pub attack: Option<Attack>,
    pub audible_at: Option<Instant>,
    pub energy: f32,
    pub bass: f32,
    pub lift: f32,
    pub bright: f32,
    pub density: f32,
}

#[derive(Clone, Copy)]
struct Pulse {
    period: f32,
    at: f64,
    index: u64,
    confirmed: usize,
}

#[derive(Clone, Copy)]
struct Candidate {
    period: f32,
    phase: f64,
    score: f32,
}

#[derive(Clone, Copy, Default)]
struct Channel {
    filtered: f32,
    bands: [f32; 2],
}

pub(super) struct Analyzer {
    rate: u32,
    stride: u32,
    samples: u32,
    channels: [Channel; 2],
    coefficients: [f32; 3],
    power: [f32; 3],
    previous: [f32; 3],
    average_flux: [f32; 3],
    flux: [f32; 3],
    history: [[f32; 3]; HISTORY],
    frame: usize,
    since_silence: usize,
    silence: usize,
    pulse: Option<Pulse>,
    challenger: Option<(f32, u8)>,
    fast: f32,
    slow: f32,
    attack_peak: f32,
    attack_rising: bool,
    grid_quality: f32,

    last_grid_attack: Option<usize>,
    confidence: f32,
    output: Music,
}

impl Analyzer {
    pub fn new() -> Self {
        Self {
            rate: 0,
            stride: 1,
            samples: 0,
            channels: [Channel::default(); 2],
            coefficients: [0.; 3],
            power: [0.; 3],
            previous: [0.; 3],
            average_flux: [0.; 3],
            flux: [0.; 3],
            history: [[0.; 3]; HISTORY],
            frame: 0,
            since_silence: 0,
            silence: 0,
            pulse: None,
            challenger: None,
            fast: 0.,
            slow: 0.,
            attack_peak: 0.,
            attack_rising: false,
            grid_quality: 0.,

            last_grid_attack: None,
            confidence: 0.,
            output: Music::default(),
        }
    }

    pub fn sample(&mut self, sample: Sample) -> Option<Music> {
        let rate = sample.rate;
        if self.rate != rate {
            *self = Self::new();
            self.rate = rate;
            // Keep the continuous filters cheap while preserving the attack envelope.
            let hop = rate / HZ as u32;
            self.stride = (1..=(rate / 8000).max(1))
                .rev()
                .find(|stride| hop.is_multiple_of(*stride))
                .unwrap_or(1);
            let lowpass = |hz: f32, step: u32| {
                1. - (-std::f32::consts::TAU * hz * step as f32 / rate as f32).exp()
            };
            self.coefficients = [
                lowpass(3100., 1),
                lowpass(145., self.stride),
                lowpass(1050., self.stride),
            ];
        }
        let [aa, low, mid] = self.coefficients;
        self.samples += 1;
        let measure = self.samples.is_multiple_of(self.stride);
        for (channel, value) in self.channels.iter_mut().zip(sample.values) {
            channel.filtered += aa * (value - channel.filtered);
            if measure {
                channel.bands[0] += low * (channel.filtered - channel.bands[0]);
                channel.bands[1] += mid * (channel.filtered - channel.bands[1]);
                let [low, mid] = channel.bands;
                for (sum, band) in
                    self.power
                        .iter_mut()
                        .zip([low, mid - low, channel.filtered - mid])
                {
                    *sum += 0.5 * band * band;
                }
            }
        }
        let hop = rate / HZ as u32;
        if self.samples < hop {
            return None;
        }
        let power = self.power.map(|p| p / (hop / self.stride) as f32);
        self.samples = 0;
        self.power = [0.; 3];
        let time = sample.start
            + Duration::from_nanos(u64::from(sample.offset) * 1_000_000_000 / u64::from(rate));
        self.envelope(power, time)
    }

    fn envelope(&mut self, power: [f32; 3], time: Instant) -> Option<Music> {
        let sum = power.iter().sum::<f32>();
        let rms = sum.sqrt();
        self.silence = if rms < 0.0007 { self.silence + 1 } else { 0 };
        if self.silence == 0 {
            self.output.audible_at = Some(time);
        }
        self.fast += 0.065 * (rms - self.fast);
        self.slow += 0.004 * (rms - self.slow);
        if self.silence >= 65 {
            if self.silence == 65 {
                self.since_silence = self.frame;
                self.pulse = None;
                self.challenger = None;
                self.previous = [0.; 3];
                self.flux = [0.; 3];
                self.average_flux = [0.; 3];
                self.attack_peak = 0.;
                self.attack_rising = false;
                self.grid_quality = 0.;

                self.last_grid_attack = None;
                self.confidence = 0.;
                self.output = Music::default();
                return Some(self.output);
            }
            return None;
        }

        // Preserve smaller attacks between loud ones, separately in each
        // frequency band. A single loud transient cannot take over the history.
        let gain = (22. / (self.slow + 0.018)).clamp(200., 1000.);
        for (i, p) in power.into_iter().enumerate() {
            let band = (gain * p.sqrt()).ln_1p();
            let rise = (band - self.previous[i] - 0.027).max(0.);
            self.previous[i] = band;
            self.average_flux[i] += 0.017 * (rise - self.average_flux[i]);
            let attack = (rise / (0.28 + 3. * self.average_flux[i])).min(1.7);
            self.flux[i] = 0.48 * self.flux[i] + 0.52 * attack;
        }

        let n = self.frame;
        self.history[n % HISTORY] = self.flux;
        self.frame += 1;
        if self.frame.is_multiple_of(40) {
            self.find_tempo(n);
        }
        let stepped = self.publish_beat(n, time);
        let attack = self.track_attack(time);
        self.update_confidence(n);
        let rms_floor = sum + 1e-8;
        self.output.bass += 0.045 * (power[0] / rms_floor - self.output.bass);
        self.output.bright += 0.045 * (power[2] / rms_floor - self.output.bright);
        self.output.energy = (self.fast * 12.).ln_1p().clamp(0., 1.);
        self.output.lift = ((self.fast - self.slow) / (self.slow + 0.015)).clamp(0., 1.);
        (stepped || attack || self.frame.is_multiple_of(4)).then_some(self.output)
    }

    fn track_attack(&mut self, time: Instant) -> bool {
        let [low, mid, high] = self.flux;
        let strength = 0.45 * low + 0.33 * mid + 0.22 * high;
        self.output.density += 0.016 * ((strength * 2.8).min(1.) - self.output.density);
        let peak = self.attack_peak;
        let falling = strength < peak && self.attack_rising;
        self.attack_rising = strength > peak;
        self.attack_peak = strength;
        if !falling
            || peak < 0.23 + self.output.density * 0.28
            || self.output.attack.is_some_and(|last| {
                time.saturating_duration_since(last.at) < Duration::from_millis(130)
            })
        {
            return false;
        }
        self.output.attack = Some(Attack {
            at: time - Duration::from_millis(10),
            strength: (peak / 0.85).min(1.),
            color: (high - low) / (high + low + 0.13),
        });
        true
    }

    fn update_confidence(&mut self, n: usize) {
        let Some(pulse) = self.pulse else {
            self.confidence = 0.;
            return;
        };
        // A retained grid needs recent independent attack evidence as well
        // as a good correlation over the longer analysis window.
        // Confirm it with the onset envelope, including quiet hits that
        // would not pass the stronger threshold for an expressive gesture.
        let period = f64::from(pulse.period);
        let phase = (n as f64 - pulse.at + 0.5 * period).rem_euclid(period) - 0.5 * period;
        let [bass, middle, high] = self.flux;
        let onset = 0.49 * bass + 0.31 * middle + 0.20 * high;
        if phase.abs() < (0.16 * period).clamp(4., 9.) && onset > 0.085 + 0.18 * self.output.density
        {
            self.last_grid_attack = Some(n);
        }
        let age = self
            .last_grid_attack
            .map_or(f32::INFINITY, |t| n.saturating_sub(t) as f32 / pulse.period);
        let attack_freshness = (1. - (age - 1.).max(0.) / 4.).clamp(0., 1.);
        let confirmation_age = n.saturating_sub(pulse.confirmed) as f32 / pulse.period;
        let confirmation = (1. - confirmation_age / 4.).clamp(0., 1.);
        let goal = self.grid_quality * attack_freshness * confirmation;
        // Rise over several analysis frames and fall promptly on missing evidence.
        let rate = if goal > self.confidence { 0.012 } else { 0.055 };
        self.confidence += rate * (goal - self.confidence);
        if let Some(beat) = &mut self.output.beat {
            beat.confidence = self.confidence.clamp(0., 1.);
        }
    }

    fn publish_beat(&mut self, n: usize, time: Instant) -> bool {
        let Some(pulse) = &mut self.pulse else {
            return self.output.beat.take().is_some();
        };
        let period = f64::from(pulse.period);
        let steps = ((n as f64 - pulse.at) / period).floor().max(0.);
        if steps >= 1. {
            pulse.at += steps * period;
            pulse.index += steps as u64;
        }
        let (at, accent, fresh) = match self.output.beat {
            Some(beat) if beat.index == pulse.index => (beat.at, beat.accent, false),
            _ => {
                let age = ((n as f64 - pulse.at + 0.5) / HZ as f64).max(0.);
                let accent = 0.38 + 0.62 * (self.flux[0] * 0.65 + self.flux[1] * 0.35).min(1.);
                (time - Duration::from_secs_f64(age), accent, true)
            }
        };
        self.output.beat = Some(Beat {
            at,
            period: pulse.period / HZ as f32,
            index: pulse.index,
            accent,
            confidence: self.confidence,
        });
        fresh
    }

    fn find_tempo(&mut self, n: usize) {
        let oldest = self.since_silence.max(self.frame.saturating_sub(HISTORY));
        if n - oldest < 240 {
            return;
        }

        // Match dense envelopes across time. Bass, mids and treble can
        // independently confirm a pulse, even when some hits are masked.
        let mut scores = [0.; 2 * MAX_PERIOD + 2];
        for (lag, score) in scores.iter_mut().enumerate().skip(MIN_PERIOD - 1) {
            *score = self.correlation(n, oldest, lag);
        }

        let mut best: Option<Candidate> = None;
        let mut current: Option<Candidate> = None;
        for lag in MIN_PERIOD..=MAX_PERIOD {
            let r = scores[lag];
            let [left, right] = [scores[lag - 1], scores[lag + 1]];
            if r < 0.10 || r < left || r <= right {
                continue;
            }
            let period =
                lag as f32 + (0.5 * (left - right) / (left + right - 2. * r)).clamp(-0.5, 0.5);
            let near = self
                .pulse
                .is_some_and(|p| (period / p.period - 1.).abs() < 0.07);
            let tactus = (lag as f32 / 45.).clamp(0.84, 1.) * (58. / lag as f32).clamp(0.72, 1.);
            let score = (r + 0.30 * scores[lag * 2].max(0.)) * tactus;
            if best.is_some_and(|b| score <= b.score)
                && (!near || current.is_some_and(|c| score <= c.score))
            {
                continue;
            }
            let Some(phase) = self.fit_phase(n, oldest, period) else {
                continue;
            };
            let candidate = Candidate {
                period,
                phase,
                score,
            };
            if best.is_none_or(|b| score > b.score) {
                best = Some(candidate);
            }
            if near && current.is_none_or(|c| score > c.score) {
                current = Some(candidate);
            }
        }

        let Some(mut pulse) = self.pulse else {
            self.grid_quality = best.map_or(0., |b| ((b.score - 0.10) / 0.36).clamp(0., 1.));
            self.last_grid_attack = None;

            self.confidence = 0.;
            self.pulse = best.map(|b| Pulse {
                period: b.period,
                at: b.phase,
                index: 0,
                confirmed: n,
            });
            return;
        };
        // A half-time section can move the strongest correlation to every
        // other beat. Use that evidence to keep the established pulse alive.
        let octave = best.filter(|b| {
            let ratio = b.period / pulse.period;
            (ratio * 2. - 1.).abs() < 0.055 || (ratio * 0.5 - 1.).abs() < 0.055
        });
        if let Some(nearby) = current.or(octave) {
            pulse.confirmed = n;
            let quality = ((nearby.score - 0.10) / 0.36).clamp(0., 1.);
            self.grid_quality += 0.35 * (quality - self.grid_quality);
            let period = if current.is_some() {
                nearby.period
            } else if nearby.period > pulse.period {
                nearby.period * 0.5
            } else {
                nearby.period * 2.
            };
            pulse.period += 0.17 * (period - pulse.period);
            let half = f64::from(pulse.period.min(nearby.period)) * 0.5;
            let error = (nearby.phase - pulse.at + half).rem_euclid(2. * half) - half;
            pulse.at += (0.22 * error).clamp(-2., 2.);
        }
        if let Some(best) = best.filter(|b| {
            octave.is_none()
                && (b.period / pulse.period - 1.).abs() >= 0.07
                && b.score > current.map_or(0.12, |c| 1.5 * c.score)
        }) {
            let votes = self
                .challenger
                .filter(|(period, _)| (best.period / period - 1.).abs() < 0.045)
                .map_or(1, |(_, votes)| votes + 1);
            self.challenger = Some((best.period, votes));
            if votes >= 4 {
                self.grid_quality = ((best.score - 0.10) / 0.36).clamp(0., 1.);
                self.last_grid_attack = None;

                self.confidence *= 0.25;
                pulse = Pulse {
                    period: best.period,
                    at: best.phase,
                    index: pulse.index + 1,
                    confirmed: n,
                };
                self.challenger = None;
            }
        } else {
            self.challenger = None;
        }
        self.pulse = (n - pulse.confirmed < 420).then_some(pulse);
    }

    fn correlation(&self, n: usize, oldest: usize, lag: usize) -> f32 {
        let (mut xy, mut xx, mut yy, mut x, mut y, mut weight) =
            ([0.; 3], [0.; 3], [0.; 3], [0.; 3], [0.; 3], 0.);
        for t in (oldest + lag..=n).step_by(2) {
            let w = 1. - 0.62 * (n - t) as f32 / HISTORY as f32;
            let a = self.history[t % HISTORY];
            let b = self.history[(t - lag) % HISTORY];
            for i in 0..3 {
                xy[i] += w * a[i] * b[i];
                xx[i] += w * a[i] * a[i];
                yy[i] += w * b[i] * b[i];
                x[i] += w * a[i];
                y[i] += w * b[i];
            }
            weight += w;
        }
        let bands: [f32; 3] = std::array::from_fn(|i| {
            let cov = xy[i] - x[i] * y[i] / weight;
            let vx = (xx[i] - x[i] * x[i] / weight).max(0.);
            let vy = (yy[i] - y[i] * y[i] / weight).max(0.);
            cov / ((vx * vy).sqrt() + 0.003 * weight)
        });
        0.80 * (0.47 * bands[0] + 0.31 * bands[1] + 0.22 * bands[2])
            + 0.20 * bands.into_iter().fold(0., f32::max)
    }

    fn fit_phase(&self, n: usize, oldest: usize, period: f32) -> Option<f64> {
        let mut best = (0., 0);
        let mut average = 0.;
        let phases = period.ceil() as usize;
        for phase in 0..phases {
            let (mut total, mut weight, mut hits, mut i) = (0., 0_f32, 0, 0);
            let mut recent_hits = 0;
            loop {
                let offset = phase + (i as f32 * period).round() as usize;
                if offset + 3 > n - oldest {
                    break;
                }
                let t = n - offset;
                let strength = (t - 3..=(t + 3).min(n))
                    .map(|t| {
                        let [low, mid, high] = self.history[t % HISTORY];
                        0.49 * low + 0.31 * mid + 0.20 * high
                    })
                    .fold(0., f32::max);
                let w = 1. - 0.55 * offset as f32 / HISTORY as f32;
                total += strength * w;
                weight += w;
                let hit = usize::from(strength > 0.085);
                hits += hit;
                // Speech can briefly sound periodic. Require the same grid
                // to have evidence in both halves of the analysis window.
                if offset * 2 < n - oldest {
                    recent_hits += hit;
                }
                i += 1;
            }
            let score = total / weight.max(1.);
            average += score;
            // Once locked, let the existing confidence envelope handle
            // short breaks instead of requiring a new lock on each fill.
            let tracking = self
                .pulse
                .is_some_and(|p| (period / p.period - 1.).abs() < 0.07);
            if hits >= 4
                && hits * 5 >= i * 3
                && (tracking || (recent_hits >= 2 && hits - recent_hits >= 2))
                && score > best.0
            {
                best = (score, phase);
            }
        }
        // Regular modulation with no preferred phase is insufficient evidence.
        (best.0 >= 0.095 && best.0 > 1.13 * average / phases as f32)
            .then_some(n as f64 - best.1 as f64 - 1.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_a_brief_periodic_run_without_older_support() {
        let mut analyzer = Analyzer::new();
        // A short sequence of evenly spaced syllables can resemble a beat.
        for beat in 0..6 {
            analyzer.history[499 - beat * 50] = [0.8, 0.4, 0.2];
        }
        assert!(analyzer.fit_phase(499, 0, 50.).is_none());
    }

    #[test]
    fn tracks_regular_bass_attacks_and_releases_on_pause() {
        let mut analyzer = Analyzer::new();
        let mut last = Music::default();
        let start = Instant::now();
        for sample in 0..8000 * 8 {
            let phase = sample % 4000;
            let wave = (phase as f32 * std::f32::consts::TAU * 80. / 8000.).sin();
            let kick = wave * 0.4 * (-(phase as f32) / 160.).exp();
            last = analyzer
                .sample(Sample {
                    values: [kick; 2],
                    rate: 8000,
                    start,
                    offset: sample,
                })
                .unwrap_or(last);
        }
        let beat = last.beat.expect("120 BPM kick pattern");
        assert!((beat.period - 0.5).abs() < 0.035);
        assert!(beat.index >= 4);
        for sample in 8000 * 8..8000 * 9 {
            last = analyzer
                .sample(Sample {
                    values: [0.; 2],
                    rate: 8000,
                    start,
                    offset: sample,
                })
                .unwrap_or(last);
        }
        assert!(last.beat.is_none());
    }

    #[test]
    fn quiet_stereo_kicks_lock_with_offbeat_percussion() {
        let mut analyzer = Analyzer::new();
        let start = Instant::now();
        let mut locked = None;
        for sample in 0..8000 * 4 {
            let phase = sample % 4000;
            let kick = 0.023
                * (phase as f32 * std::f32::consts::TAU * 85. / 8000.).sin()
                * (-(phase as f32) / 170.).exp();
            let hat = u32::saturating_sub(phase, 1550);
            let hat = if phase >= 1550 {
                0.014
                    * (hat as f32 * std::f32::consts::TAU * 2200. / 8000.).sin()
                    * (-(hat as f32) / 85.).exp()
            } else {
                0.
            };
            if let Some(beat) = analyzer
                .sample(Sample {
                    values: [kick + hat, -kick - hat],
                    rate: 8000,
                    start,
                    offset: sample,
                })
                .and_then(|music| music.beat)
            {
                locked = Some(beat);
                break;
            }
        }
        let beat = locked.expect("quiet 120 BPM rhythm with offbeat percussion");
        assert!((beat.period - 0.5).abs() < 0.04);
    }

    #[test]
    fn keeps_beating_through_a_break_in_the_drums() {
        let mut analyzer = Analyzer::new();
        let start = Instant::now();
        let mut last = Music::default();
        let mut before_break = None;
        for sample in 0..8000 * 8 {
            let phase = (sample % 4000) as f32;
            let tone = |offset: f32, hz: f32| (offset * std::f32::consts::TAU * hz / 8000.).sin();
            let bed = 0.045 * tone(sample as f32, 370.);
            let kick = if sample < 8000 * 6 {
                0.24 * tone(phase, 80.) * (-phase / 160.).exp()
            } else {
                0.
            };
            last = analyzer
                .sample(Sample {
                    values: [bed + kick; 2],
                    rate: 8000,
                    start,
                    offset: sample,
                })
                .unwrap_or(last);
            if sample == 8000 * 6 - 1 {
                before_break = last.beat;
            }
            if sample >= 8000 * 6 {
                assert!(last.beat.is_some(), "lost pulse at sample {sample}");
            }
        }
        let before = before_break.unwrap();
        let during = last.beat.unwrap();
        assert!(during.index >= before.index + 3);
        assert!(before.confidence > 0.5);
        assert!(during.confidence < 0.45 * before.confidence);
    }

    #[test]
    fn rejects_a_tone_and_irregular_bursts() {
        let mut analyzer = Analyzer::new();
        let mut last = Music::default();
        let start = Instant::now();
        let bursts = [
            0, 4100, 9500, 21100, 24800, 35000, 37700, 49000, 54800, 62800,
        ];
        for sample in 0..8000 * 9 {
            let wave = (sample as f32 * std::f32::consts::TAU * 150. / 8000.).sin();
            let pulse = bursts
                .iter()
                .any(|&start| (start..start + 500).contains(&sample));
            last = analyzer
                .sample(Sample {
                    values: [wave * if pulse { 0.24 } else { 0.05 }; 2],
                    rate: 8000,
                    start,
                    offset: sample,
                })
                .unwrap_or(last);
            assert!(last.beat.is_none());
        }
    }
}
