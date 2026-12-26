//! Lock-free DSP helpers for native microphone capture:
//! - DC blocker / 80 Hz high-pass filter
//! - Smooth noise-floor suppressor (for `noise_suppression`)
//! - Delay-aware playback-reference acoustic echo canceller (160 ms ring + 128-tap NLMS)
//!   with coarse lag estimation + double-talk/echo guard
//!
//! Designed to run with zero per-frame heap allocations.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicProfile {
    Headset,
    Balanced,
    Speakers,
    Live,
}

impl MicProfile {
    pub fn from_setting(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "headset" => Self::Headset,
            "balanced" => Self::Balanced,
            "speakers" => Self::Speakers,
            _ => Self::Live,
        }
    }

    pub fn echo_cancellation(self) -> bool {
        !matches!(self, Self::Headset)
    }

    pub fn noise_suppression(self) -> bool {
        matches!(self, Self::Speakers | Self::Live)
    }

    pub fn is_raw(self) -> bool {
        matches!(self, Self::Headset)
    }
}

const REF_RING_LEN: usize = 2560; // 160 ms @ 16 kHz
const NLMS_TAPS: usize = 128; // 8 ms adaptive filter centered on estimated acoustic lag
const MAX_LAG: usize = 2048; // 128 ms max delay search
const LAG_STEP: usize = 32; // 2 ms coarse step

/// Delay-aware echo guard & DSP processor operating on 16 kHz mono samples (`f32` in `[-1.0, 1.0]`).
pub struct AudioDsp {
    hp_prev_in: f32,
    hp_prev_out: f32,
    hp_coeff: f32,
    noise_floor: f32,
    ns_gain: f32,
    // 160 ms circular playback reference history + 128-tap NLMS filter aligned at `est_lag`.
    ref_hist: [f32; REF_RING_LEN],
    weights: [f32; NLMS_TAPS],
    ref_pos: usize,
    est_lag: usize,
    lag_countdown: usize,
    mic_rms_smooth: f32,
    ref_rms_smooth: f32,
    echo_hangover_samples: usize,
}

impl Default for AudioDsp {
    fn default() -> Self {
        Self::new(16_000)
    }
}

impl AudioDsp {
    pub fn new(sample_rate: u32) -> Self {
        // 1st-order high-pass at ~80 Hz
        let rc = 1.0 / (2.0 * std::f32::consts::PI * 80.0);
        let dt = 1.0 / sample_rate.max(8_000) as f32;
        let hp_coeff = rc / (rc + dt);
        Self {
            hp_prev_in: 0.0,
            hp_prev_out: 0.0,
            hp_coeff,
            noise_floor: 0.0025,
            ns_gain: 1.0,
            ref_hist: [0.0; REF_RING_LEN],
            weights: [0.0; NLMS_TAPS],
            ref_pos: 0,
            est_lag: 0,
            lag_countdown: 0,
            mic_rms_smooth: 0.0,
            ref_rms_smooth: 0.0,
            echo_hangover_samples: 0,
        }
    }

    pub fn reset(&mut self) {
        self.hp_prev_in = 0.0;
        self.hp_prev_out = 0.0;
        self.noise_floor = 0.0025;
        self.ns_gain = 1.0;
        self.ref_hist.fill(0.0);
        self.weights.fill(0.0);
        self.ref_pos = 0;
        self.est_lag = 0;
        self.lag_countdown = 0;
        self.mic_rms_smooth = 0.0;
        self.ref_rms_smooth = 0.0;
        self.echo_hangover_samples = 0;
    }

    pub fn estimated_lag_samples(&self) -> usize {
        self.est_lag
    }

    /// Estimates coarse acoustic loopback delay between `mic_pcm` and `self.ref_hist`.
    fn estimate_lag(&mut self, mic_pcm: &[i16]) {
        let win = mic_pcm.len().min(256);
        if win < 64 {
            return;
        }
        let mut best_lag = self.est_lag;
        let mut best_score = 0.0f32;
        let step = 2; // subsample correlation by 2x for speed
        let mut mic_energy = 1e-6f32;
        for i in (0..win).step_by(step) {
            let m = mic_pcm[i] as f32 / 32768.0;
            mic_energy += m * m;
        }
        let mut lag = 0usize;
        while lag <= MAX_LAG {
            let mut corr = 0.0f32;
            let mut ref_energy = 1e-6f32;
            for i in (0..win).step_by(step) {
                let back = lag + (win - i);
                let idx = (self.ref_pos + REF_RING_LEN - (back % REF_RING_LEN)) % REF_RING_LEN;
                let r = self.ref_hist[idx];
                let m = mic_pcm[i] as f32 / 32768.0;
                corr += m * r;
                ref_energy += r * r;
            }
            let score = corr.abs() / (mic_energy * ref_energy).sqrt();
            if score > best_score {
                best_score = score;
                best_lag = lag;
            }
            lag += LAG_STEP;
        }
        if best_score > 0.25 && best_lag.abs_diff(self.est_lag) >= LAG_STEP * 2 {
            self.est_lag = best_lag;
            self.weights.fill(0.0);
        }
    }

    /// Processes a block of 16 kHz mono PCM16 samples in place.
    ///
    /// `reference`: optional 16 kHz mono PCM16 samples currently being played by Iris TTS.
    /// `echo_mode`: `"auto"`, `"aggressive"`, or `"off"`.
    /// `interruption_sensitivity`: `"low"`, `"balanced"`, or `"high"`.
    ///
    /// Returns `(speech_likely_user, clean_rms)` where `speech_likely_user` is false when
    /// the frame is dominated by Iris's own playback echo.
    pub fn process_pcm16(
        &mut self,
        mic_pcm: &mut [i16],
        reference: Option<&[i16]>,
        profile: MicProfile,
        echo_mode: &str,
        interruption_sensitivity: &str,
    ) -> (bool, f32) {
        let n = mic_pcm.len();
        if n == 0 {
            return (false, 0.0);
        }
        let aggressive = echo_mode == "aggressive";
        let use_ec = profile.echo_cancellation() && echo_mode != "off";
        let use_ns = profile.noise_suppression();

        // Compute raw frame energy and playback reference energy.
        let mut mic_sq = 0.0f32;
        for &s in mic_pcm.iter() {
            let x = s as f32 / 32768.0;
            mic_sq += x * x;
        }
        let raw_mic_rms = (mic_sq / n as f32).sqrt();

        let mut ref_sq = 0.0f32;
        if let Some(ref_buf) = reference {
            let m = ref_buf.len().min(n);
            for &s in &ref_buf[..m] {
                let x = s as f32 / 32768.0;
                ref_sq += x * x;
            }
            if m > 0 {
                ref_sq /= m as f32;
            }
        }
        let ref_rms = ref_sq.sqrt();
        self.mic_rms_smooth = self.mic_rms_smooth * 0.7 + raw_mic_rms * 0.3;
        self.ref_rms_smooth = self.ref_rms_smooth * 0.65 + ref_rms * 0.35;

        if ref_rms > 0.008 {
            // Room reverb tail hangover (~180 ms at 16 kHz, ~250 ms in aggressive mode).
            self.echo_hangover_samples = if aggressive { 4_000 } else { 2_880 };
        } else {
            self.echo_hangover_samples = self.echo_hangover_samples.saturating_sub(n);
        }
        let echo_window = use_ec && (self.ref_rms_smooth > 0.008 || self.echo_hangover_samples > 0);

        // Ratio required for user speech to break through during active TTS playback (barge-in).
        let base_ratio = match interruption_sensitivity {
            "high" => 1.1,
            "low" => 2.0,
            _ => 1.45,
        };
        let barge_in_ratio = if aggressive {
            base_ratio * 1.25
        } else {
            base_ratio
        };
        let mut double_talk = !echo_window
            || self.mic_rms_smooth > self.ref_rms_smooth * barge_in_ratio + 0.02
            || raw_mic_rms > ref_rms * barge_in_ratio + 0.03;

        // An aligned playback reference can be much louder than a quiet
        // speaker. Estimate its acoustic gain before deciding whether the
        // remaining signal contains a second voice.
        let aligned_gain = reference
            .filter(|r| use_ec && echo_window && r.len() == n && ref_rms > 0.008)
            .and_then(|r| {
                let mut dot = 0.0f32;
                let mut power = 1e-8f32;
                for (&m, &v) in mic_pcm.iter().zip(r) {
                    let m = m as f32 / 32768.0;
                    let v = v as f32 / 32768.0;
                    dot += m * v;
                    power += v * v;
                }
                let gain = dot / power;
                let residual = (mic_sq - dot * gain).max(0.0);
                let correlation = dot.abs() / (mic_sq * power).max(1e-12).sqrt();
                let residual_rms = (residual / n as f32).sqrt();
                (correlation > 0.75
                    && (0.02..=1.5).contains(&gain)
                    && residual_rms > 0.006
                    && residual > mic_sq * 0.025)
                    .then_some(gain)
            });
        if use_ec && echo_window && aligned_gain.is_some() {
            double_talk = true;
        }

        // Push reference into circular history and refresh coarse delay estimate periodically.
        let ref_slice = reference.unwrap_or(&[]);
        if use_ec && echo_window && !double_talk && !ref_slice.is_empty() {
            if self.lag_countdown == 0 {
                self.estimate_lag(mic_pcm);
                self.lag_countdown = 1600; // re-check every ~100 ms
            } else {
                self.lag_countdown = self.lag_countdown.saturating_sub(n);
            }
        }

        // Per-sample high-pass + delay-aligned NLMS echo cancellation.
        let mut clean_sq = 0.0f32;
        let adapt_rate = if echo_window && !double_talk {
            0.16
        } else {
            0.015
        };
        let lag = self.est_lag;

        for (i, sample) in mic_pcm.iter_mut().enumerate() {
            let mut x = *sample as f32 / 32768.0;
            if use_ec && echo_window {
                if let Some(gain) = aligned_gain {
                    x -= gain * ref_slice[i] as f32 / 32768.0;
                }
            }
            // DC block / 80 Hz high-pass (unless headset raw mode).
            if !profile.is_raw() {
                let y = self.hp_coeff * (self.hp_prev_out + x - self.hp_prev_in);
                self.hp_prev_in = x;
                self.hp_prev_out = y;
                x = y;
            }

            if use_ec && !ref_slice.is_empty() {
                let r = if i < ref_slice.len() {
                    ref_slice[i] as f32 / 32768.0
                } else {
                    0.0
                };
                self.ref_hist[self.ref_pos] = r;
                if echo_window && aligned_gain.is_some() {
                    self.ref_pos = (self.ref_pos + 1) % REF_RING_LEN;
                } else {
                    let base_idx = self.ref_pos + REF_RING_LEN - lag;
                    let mut est = 0.0f32;
                    let mut norm = 1e-4f32;
                    for k in 0..NLMS_TAPS {
                        let idx = (base_idx - k) % REF_RING_LEN;
                        let rk = self.ref_hist[idx];
                        est += self.weights[k] * rk;
                        norm += rk * rk;
                    }
                    let err = x - est;
                    if echo_window && !double_talk {
                        let step = adapt_rate * err / norm;
                        for k in 0..NLMS_TAPS {
                            let idx = (base_idx - k) % REF_RING_LEN;
                            self.weights[k] =
                                (self.weights[k] + step * self.ref_hist[idx]).clamp(-2.0, 2.0);
                        }
                    }
                    self.ref_pos = (self.ref_pos + 1) % REF_RING_LEN;
                    x = err;
                }
            }

            clean_sq += x * x;
            *sample = (x.clamp(-1.0, 1.0) * 32767.0) as i16;
        }

        let mut clean_rms = (clean_sq / n as f32).sqrt();

        // Smooth noise suppression based on adaptive noise-floor tracking.
        if use_ns {
            if !echo_window && clean_rms < self.noise_floor * 1.6 {
                self.noise_floor = self.noise_floor * 0.96 + clean_rms * 0.04;
            } else if clean_rms < self.noise_floor {
                self.noise_floor = self.noise_floor * 0.8 + clean_rms * 0.2;
            }
            self.noise_floor = self.noise_floor.clamp(0.0005, 0.03);
            let snr = clean_rms / self.noise_floor.max(0.0005);
            let target_gain = if snr > 2.4 {
                1.0
            } else if snr < 1.15 {
                0.15
            } else {
                0.15 + 0.85 * ((snr - 1.15) / (2.4 - 1.15))
            };
            self.ns_gain = self.ns_gain * 0.65 + target_gain * 0.35;
            if self.ns_gain < 0.99 {
                for s in mic_pcm.iter_mut() {
                    *s = (*s as f32 * self.ns_gain) as i16;
                }
                clean_rms *= self.ns_gain;
            }
        }

        // If playback is active and this frame is not clearly double-talk, attenuate residual
        // echo strongly so VAD/STT never self-triggers on Iris's own voice.
        if echo_window && !double_talk {
            let attenuation = if aggressive { 0.02 } else { 0.05 };
            for s in mic_pcm.iter_mut() {
                *s = (*s as f32 * attenuation) as i16;
            }
            clean_rms *= attenuation;
            return (false, clean_rms);
        }

        (true, clean_rms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_pcm(bytes: &[u8]) -> Vec<i16> {
        let start = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
        bytes[start..]
            .chunks_exact(2)
            .map(|p| i16::from_le_bytes([p[0], p[1]]))
            .collect()
    }

    #[test]
    fn quiet_speech_over_playback_survives_echo_guard() {
        let playback = fixture_pcm(include_bytes!(
            "../../../tests/fixtures/live_audio/assistant_echo_ru.wav"
        ));
        let speech = fixture_pcm(include_bytes!(
            "../../../tests/fixtures/live_audio/quiet_ending_ru.wav"
        ));
        let mut dsp = AudioDsp::new(16_000);
        let mut accepted = 0;
        let mut retained_energy = 0.0f32;
        let mut above_gate = 0usize;
        for start in (0..speech.len()).step_by(512) {
            let end = (start + 512).min(speech.len());
            let reference = &playback[start..end];
            let mut mic: Vec<i16> = (start..end)
                .map(|i| {
                    (playback[i] as f32 * 0.28 + speech[i] as f32 * 0.35).clamp(-32768.0, 32767.0)
                        as i16
                })
                .collect();
            let (user, rms) = dsp.process_pcm16(
                &mut mic,
                Some(reference),
                MicProfile::Speakers,
                "auto",
                "balanced",
            );
            if user {
                accepted += 1;
                retained_energy += rms * rms;
                if rms > 0.028 {
                    above_gate += 1;
                }
            }
        }
        assert!(
            accepted >= 3 && above_gate >= 3 && retained_energy > 0.0001,
            "quiet speech lost: {accepted} blocks, energy {retained_energy}"
        );
    }

    fn sine_pcm(freq: f32, amp: f32, len: usize) -> Vec<i16> {
        (0..len)
            .map(|i| {
                let t = i as f32 / 16_000.0;
                ((2.0 * std::f32::consts::PI * freq * t).sin() * amp * 32767.0) as i16
            })
            .collect()
    }

    #[test]
    fn echo_guard_blocks_self_playback_and_allows_barge_in() {
        let mut dsp = AudioDsp::new(16_000);
        let playback = sine_pcm(440.0, 0.35, 512);
        let mut mic_echo: Vec<i16> = playback.iter().map(|&s| (s as f32 * 0.35) as i16).collect();
        let (is_user, rms) = dsp.process_pcm16(
            &mut mic_echo,
            Some(&playback),
            MicProfile::Speakers,
            "auto",
            "balanced",
        );
        assert!(!is_user, "echo should be rejected during active TTS");
        assert!(rms < 0.02, "residual echo RMS should stay tiny, got {rms}");

        let user_voice = sine_pcm(260.0, 0.72, 512);
        let mut mic_barge: Vec<i16> = user_voice
            .iter()
            .zip(playback.iter())
            .map(|(&u, &p)| (u as i32 + (p as f32 * 0.2) as i32).clamp(-32768, 32767) as i16)
            .collect();
        let (is_user, rms) = dsp.process_pcm16(
            &mut mic_barge,
            Some(&playback),
            MicProfile::Speakers,
            "auto",
            "balanced",
        );
        assert!(is_user, "user barge-in must pass through echo guard");
        assert!(rms > 0.1, "barge-in energy should be preserved, got {rms}");
    }

    #[test]
    fn delay_aware_echo_rejection_at_0_40_80ms() {
        for delay_ms in [0usize, 40, 80] {
            let delay_samples = delay_ms * 16;
            let mut dsp = AudioDsp::new(16_000);
            let total = 4096;
            let ref_sig = sine_pcm(520.0, 0.35, total);
            let mut residual = 0.0f32;
            for start in (0..total).step_by(512) {
                let end = (start + 512).min(total);
                let ref_chunk = &ref_sig[start..end];
                let mut mic_chunk: Vec<i16> = (start..end)
                    .map(|i| {
                        if i >= delay_samples {
                            (ref_sig[i - delay_samples] as f32 * 0.38) as i16
                        } else {
                            0
                        }
                    })
                    .collect();
                let (is_user, rms) = dsp.process_pcm16(
                    &mut mic_chunk,
                    Some(ref_chunk),
                    MicProfile::Speakers,
                    "auto",
                    "balanced",
                );
                assert!(!is_user, "delayed echo ({delay_ms}ms) must be rejected");
                residual = rms;
            }
            assert!(
                residual < 0.02,
                "residual echo after {delay_ms}ms should be tiny, got {residual}"
            );
        }
    }

    #[test]
    fn echo_mode_off_and_headset_raw_bypass_guard() {
        let playback = sine_pcm(440.0, 0.4, 512);
        let mut mic_headset = sine_pcm(300.0, 0.08, 512);
        let mut dsp = AudioDsp::new(16_000);
        let (is_user, rms) = dsp.process_pcm16(
            &mut mic_headset,
            Some(&playback),
            MicProfile::Headset,
            "auto",
            "balanced",
        );
        assert!(is_user);
        assert!(rms > 0.04);

        let mut mic_off = sine_pcm(300.0, 0.08, 512);
        dsp.reset();
        let (is_user, rms) = dsp.process_pcm16(
            &mut mic_off,
            Some(&playback),
            MicProfile::Speakers,
            "off",
            "low",
        );
        assert!(is_user);
        assert!(rms > 0.04);
    }

    #[test]
    fn sensitivity_levels_control_barge_in_threshold() {
        let playback = sine_pcm(440.0, 0.2, 512);
        // Moderate overlap: higher than 1.1x + 0.02, lower than 2.0x + 0.02.
        let moderate = sine_pcm(260.0, 0.30, 512);
        let mut dsp_high = AudioDsp::new(16_000);
        let mut m_high = moderate.clone();
        let (ok_high, _) = dsp_high.process_pcm16(
            &mut m_high,
            Some(&playback),
            MicProfile::Speakers,
            "auto",
            "high",
        );
        assert!(ok_high, "high sensitivity should allow moderate barge-in");

        let mut dsp_low = AudioDsp::new(16_000);
        let mut m_low = moderate;
        let (ok_low, _) = dsp_low.process_pcm16(
            &mut m_low,
            Some(&playback),
            MicProfile::Speakers,
            "auto",
            "low",
        );
        assert!(!ok_low, "low sensitivity should hold back moderate overlap");
    }
}
