//! Lock-free DSP helpers for native microphone capture:
//! - DC blocker / 80 Hz high-pass filter
//! - Smooth noise-floor suppressor (for `noise_suppression`)
//! - Playback-reference acoustic echo canceller (NLMS) + double-talk/echo guard
//!
//! Designed to run off the real-time WASAPI callback thread with zero per-frame allocations.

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

/// Echo guard & DSP processor operating on 16 kHz mono samples (`f32` in `[-1.0, 1.0]`).
pub struct AudioDsp {
    hp_prev_in: f32,
    hp_prev_out: f32,
    hp_coeff: f32,
    noise_floor: f32,
    ns_gain: f32,
    // Simple 64-tap (4 ms @ 16 kHz) adaptive NLMS filter over recent reference frames.
    ref_hist: [f32; 64],
    weights: [f32; 64],
    ref_pos: usize,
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
            ref_hist: [0.0; 64],
            weights: [0.0; 64],
            ref_pos: 0,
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
        self.mic_rms_smooth = 0.0;
        self.ref_rms_smooth = 0.0;
        self.echo_hangover_samples = 0;
    }

    /// Processes a block of 16 kHz mono PCM16 samples in place.
    ///
    /// `reference`: optional 16 kHz mono PCM16 samples currently being played by Iris TTS.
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
            // Room reverb tail hangover (~180 ms at 16 kHz).
            self.echo_hangover_samples = 2_880;
        } else {
            self.echo_hangover_samples = self.echo_hangover_samples.saturating_sub(n);
        }
        let echo_window = use_ec && (self.ref_rms_smooth > 0.008 || self.echo_hangover_samples > 0);

        // Ratio required for user speech to break through during active TTS playback (barge-in).
        let barge_in_ratio = match interruption_sensitivity {
            "high" => 1.1,
            "low" => 2.0,
            _ => 1.45,
        };
        let double_talk = !echo_window
            || self.mic_rms_smooth > self.ref_rms_smooth * barge_in_ratio + 0.02
            || raw_mic_rms > ref_rms * barge_in_ratio + 0.03;

        // Per-sample high-pass + NLMS echo cancellation.
        let mut clean_sq = 0.0f32;
        let adapt_rate = if echo_window && !double_talk { 0.18 } else { 0.02 };
        let ref_slice = reference.unwrap_or(&[]);

        for (i, sample) in mic_pcm.iter_mut().enumerate() {
            let mut x = *sample as f32 / 32768.0;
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
                let mut est = 0.0f32;
                let mut norm = 1e-4f32;
                for k in 0..self.weights.len() {
                    let idx = (self.ref_pos + self.ref_hist.len() - k) & (self.ref_hist.len() - 1);
                    let rk = self.ref_hist[idx];
                    est += self.weights[k] * rk;
                    norm += rk * rk;
                }
                let err = x - est;
                if echo_window && !double_talk {
                    let step = adapt_rate * err / norm;
                    for k in 0..self.weights.len() {
                        let idx = (self.ref_pos + self.ref_hist.len() - k) & (self.ref_hist.len() - 1);
                        self.weights[k] = (self.weights[k] + step * self.ref_hist[idx]).clamp(-2.0, 2.0);
                    }
                }
                self.ref_pos = (self.ref_pos + 1) & (self.ref_hist.len() - 1);
                x = err;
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
            for s in mic_pcm.iter_mut() {
                *s = (*s as f32 * 0.05) as i16;
            }
            clean_rms *= 0.05;
            return (false, clean_rms);
        }

        (true, clean_rms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        // Pure echo at 0.35x of playback level must be suppressed.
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

        // Clear louder overlapping user speech must pass through for barge-in.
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
    fn headset_raw_disables_echo_suppression() {
        let mut dsp = AudioDsp::new(16_000);
        let playback = sine_pcm(440.0, 0.4, 512);
        let mut mic = sine_pcm(300.0, 0.08, 512);
        let (is_user, rms) = dsp.process_pcm16(
            &mut mic,
            Some(&playback),
            MicProfile::Headset,
            "auto",
            "balanced",
        );
        assert!(is_user);
        assert!(rms > 0.04);
    }
}
