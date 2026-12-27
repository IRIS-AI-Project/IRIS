//! Device-independent 16 kHz mono input, streaming incremental TTS segmentation,
//! native WASAPI voice controller, and 44.1 kHz PCM16 output.
use crate::{
    audio::{self, AudioEvent, AudioShared},
    audio_dsp::{AudioDsp, MicProfile},
    core::{Chat, Core},
    models::{Kind, Models},
};
use anyhow::{Context, Result, ensure};
use iris_ipc::{IrisBloomPhase, IrisBloomState};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex as SyncMutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::Instant,
};
use tokio::sync::{OwnedSemaphorePermit, broadcast, watch};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct LatencySample {
    pub utterance_id: String,
    pub stt_ms: Option<u64>,
    pub llm_first_token_ms: Option<u64>,
    pub tts_first_audio_ms: Option<u64>,
    pub interrupted: bool,
}

/// Accumulates streaming LLM text deltas and emits speakable clauses immediately
/// so TeraTTSv2 begins synthesizing before the full reply finishes generating.
#[derive(Default)]
pub struct IncrementalSegmenter {
    buf: String,
    emitted: usize,
}

impl IncrementalSegmenter {
    pub fn push(&mut self, delta: &str) -> Vec<String> {
        self.buf.push_str(delta);
        let mut ready = Vec::new();
        while let Some(cut) = self.next_boundary() {
            let chunk: String = self.buf.drain(..cut).collect();
            let trimmed = chunk.trim();
            if !trimmed.is_empty() {
                ready.push(trimmed.to_owned());
                self.emitted += 1;
            }
        }
        ready
    }

    pub fn flush(&mut self) -> Option<String> {
        let trimmed = self.buf.trim().to_owned();
        self.buf.clear();
        if trimmed.is_empty() {
            None
        } else {
            self.emitted += 1;
            Some(trimmed)
        }
    }

    fn next_boundary(&self) -> Option<usize> {
        // The first clause gates playback. Once it is playing, use longer
        // phrases so the rest of the answer keeps its natural prosody.
        let (min_words, min_chars, max_words, max_chars) = if self.emitted == 0 {
            (3, 12, 10, 60)
        } else {
            (5, 28, 18, 100)
        };
        let mut words = 0;
        let mut in_word = false;
        let mut last_space = None;
        let mut chars = self.buf.char_indices().peekable();
        let mut count = 0;
        while let Some((byte_idx, ch)) = chars.next() {
            count += 1;
            if ch.is_whitespace() {
                if in_word {
                    last_space = Some(byte_idx);
                }
                in_word = false;
            } else if !in_word {
                words += 1;
                in_word = true;
            }
            let next_byte = byte_idx + ch.len_utf8();
            // A delta can end halfway through a decimal or abbreviation.
            // Wait for the next delta before treating terminal punctuation
            // as a boundary. The caller flushes the final clause explicitly.
            if chars.peek().is_some_and(|(_, next)| next.is_whitespace()) {
                if matches!(ch, '.' | '!' | '?' | '…' | '。' | '！' | '？' | '\n') && count >= 2 {
                    return Some(next_byte);
                }
                if matches!(ch, ';' | ':' | ',') && words >= min_words && count >= min_chars {
                    return Some(next_byte);
                }
            }
            if (words > max_words || count >= max_chars) && last_space.is_some() {
                return last_space;
            }
        }
        None
    }
}

/// Trim only near-silence below -60 dBFS from the start of 44.1 kHz PCM16.
/// Keep 40 ms before even a quiet onset, and cut at a near-zero sample.
pub(crate) fn trim_initial_padding(pcm: &[u8]) -> &[u8] {
    let amplitude = |s: &[u8]| i16::from_le_bytes([s[0], s[1]]).unsigned_abs();
    let Some(onset) = pcm.chunks_exact(2).take(30 * 441).position(|s| amplitude(s) > 32) else {
        return pcm;
    };
    let limit = onset.saturating_sub(4 * 441);
    let cut = pcm[..limit * 2]
        .chunks_exact(2)
        .rposition(|s| amplitude(s) <= 2)
        .unwrap_or(0);
    &pcm[cut * 2..]
}

/// Safe, privacy-preserving operational diagnostics for the voice pipeline.
/// Never stores raw PCM samples, user audio recordings, or credentials.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct VoiceDiagnostics {
    pub mode: Option<String>,
    pub source_sample_rate: u32,
    pub canonical_sample_rate: u32,
    pub channels: u16,
    pub resampled: bool,
    pub input_frames: u64,
    pub input_bytes: u64,
    pub canonical_samples: u64,
    pub non_silent_frames: u64,
    pub last_rms: f32,
    pub vad_provider: Option<String>,
    pub vad_fallback_reason: Option<String>,
    pub speech_starts: u64,
    pub turn_candidates: u64,
    pub turn_completions: u64,
    pub transcripts: u64,
    pub last_stt_ms: Option<u64>,
    pub utterances_started: u64,
    pub tts_segments_synthesized: u64,
    pub tts_segments_sent: u64,
    pub tts_errors: u64,
    pub last_tts_ms: Option<u64>,
    pub playback_started: u64,
    pub playback_finished: u64,
    pub playback_underruns: u64,
    pub cancels: u64,
    pub errors: u64,
    pub last_stage: Option<String>,
    pub last_error: Option<String>,
}

/// Manages native audio I/O lifecycle, voice state transitions, latency metrics,
/// and IPC state broadcasting for IrisTiny / Bloom.
pub struct VoiceRuntime {
    pub shared: Arc<AudioShared>,
    pub active: Arc<AtomicBool>,
    pub ws_input_sessions: Arc<AtomicUsize>,
    pub browser_speaking: Arc<AtomicBool>,
    pub generation: AtomicU64,
    pub speech_segment_seq: AtomicU64,
    current_speech: SyncMutex<Option<(u64, String, u32)>>,
    pub phase_tx: watch::Sender<IrisBloomState>,
    pub phase_rx: watch::Receiver<IrisBloomState>,
    pub last_error: SyncMutex<Option<String>>,
    pub diagnostics: SyncMutex<VoiceDiagnostics>,
    pub latency: SyncMutex<VecDeque<LatencySample>>,
    session_id: SyncMutex<Option<String>>,
    cancel: SyncMutex<Option<CancellationToken>>,
    #[cfg(windows)]
    wasapi: SyncMutex<Option<audio::WasapiHandle>>,
    task: SyncMutex<Option<tokio::task::JoinHandle<()>>>,
}

impl Default for VoiceRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl VoiceRuntime {
    pub fn new() -> Self {
        let initial = IrisBloomState::default();
        let (phase_tx, phase_rx) = watch::channel(initial);
        Self {
            shared: AudioShared::new(),
            active: Arc::new(AtomicBool::new(false)),
            ws_input_sessions: Arc::new(AtomicUsize::new(0)),
            browser_speaking: Arc::new(AtomicBool::new(false)),
            generation: AtomicU64::new(0),
            speech_segment_seq: AtomicU64::new(0),
            current_speech: SyncMutex::new(None),
            phase_tx,
            phase_rx,
            last_error: SyncMutex::new(None),
            diagnostics: SyncMutex::new(VoiceDiagnostics::default()),
            latency: SyncMutex::new(VecDeque::with_capacity(64)),
            session_id: SyncMutex::new(None),
            cancel: SyncMutex::new(None),
            #[cfg(windows)]
            wasapi: SyncMutex::new(None),
            task: SyncMutex::new(None),
        }
    }

    pub fn is_any_voice_active(&self) -> bool {
        self.active.load(Ordering::Acquire) || self.ws_input_sessions.load(Ordering::Acquire) > 0
    }

    pub fn set_browser_speaking(&self, speaking: bool) {
        self.browser_speaking.store(speaking, Ordering::Release);
    }

    pub fn is_browser_speaking(&self) -> bool {
        self.browser_speaking.load(Ordering::Acquire)
    }

    pub fn update_diagnostics(&self, f: impl FnOnce(&mut VoiceDiagnostics)) {
        if let Ok(mut d) = self.diagnostics.lock() {
            f(&mut d);
        }
    }

    pub fn diagnostics_json(&self) -> Value {
        let d = self
            .diagnostics
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        json!({
            "active_native": self.active.load(Ordering::Acquire),
            "ws_input_sessions": self.ws_input_sessions.load(Ordering::Acquire),
            "browser_speaking": self.browser_speaking.load(Ordering::Acquire),
            "native_speaking": self.shared.is_speaking(),
            "diagnostics": d,
        })
    }

    pub fn set_speech_segment(&self, text: String, duration_seconds: f64) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let seg_id = self.speech_segment_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let duration_ms = (duration_seconds * 1000.0).round().clamp(0.0, 60_000.0) as u32;
        if let Ok(mut slot) = self.current_speech.lock() {
            *slot = Some((seg_id, trimmed.to_owned(), duration_ms));
        }
        self.set_phase(IrisBloomPhase::Speaking, true);
    }

    pub fn clear_speech_segment(&self, immediate: bool) {
        if immediate {
            if let Ok(mut slot) = self.current_speech.lock() {
                *slot = None;
            }
        }
    }

    pub fn set_phase(&self, phase: IrisBloomPhase, iris_speaking: bool) {
        self.publish_phase(phase, iris_speaking, false);
    }

    pub fn user_speech_started(&self) {
        self.publish_phase(IrisBloomPhase::Listening, false, true);
    }

    pub fn user_speech_ended(&self) {
        self.phase_tx.send_if_modified(|s| {
            if !s.user_speaking {
                return false;
            }
            s.user_speaking = false;
            s.generation = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
            true
        });
    }

    fn publish_phase(&self, phase: IrisBloomPhase, iris_speaking: bool, user_speaking: bool) {
        let (speech_segment_id, speech_text, speech_duration_ms) = self
            .current_speech
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .map(|(id, text, dur)| (id, Some(text), dur))
            .unwrap_or((0, None, 0));
        self.phase_tx.send_modify(|s| {
            s.phase = phase;
            s.iris_speaking = iris_speaking;
            s.user_speaking = user_speaking && !self.shared.is_muted();
            s.voice_active = self.is_any_voice_active();
            s.native_voice_active = self.active.load(Ordering::Acquire);
            s.muted = self.shared.is_muted();
            s.sound_muted = self.shared.sound_muted();
            s.speech_energy = if iris_speaking {
                self.shared.speech_energy()
            } else {
                0.
            };
            s.generation = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
            s.speech_text = speech_text;
            s.speech_duration_ms = speech_duration_ms;
            s.speech_segment_id = speech_segment_id;
            if user_speaking
                || matches!(
                    phase,
                    IrisBloomPhase::Processing | IrisBloomPhase::Sleeping | IrisBloomPhase::Interrupted
                )
            {
                s.emotion = None;
            }
        });
    }

    pub fn express(self: &Arc<Self>, name: &str, intensity: f64) {
        let name = crate::character_state::canonical_emotion(name);
        let mut id = 0;
        self.phase_tx.send_modify(|s| {
            id = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
            s.generation = id;
            s.emotion = (name != "neutral").then(|| iris_ipc::BloomEmotion {
                id,
                name: name.into(),
                intensity: intensity.clamp(0., 1.) as f32,
            });
        });
        if name == "neutral" {
            return;
        }
        // Text answers also have an expression. Expire it even if no voice
        // transition follows, without clearing a newer reply.
        let voice = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(4)).await;
            if let Some(voice) = voice.upgrade() {
                voice.phase_tx.send_if_modified(|s| {
                    if s.emotion.as_ref().is_none_or(|e| e.id != id) {
                        return false;
                    }
                    s.emotion = None;
                    s.generation = voice.generation.fetch_add(1, Ordering::Relaxed) + 1;
                    true
                });
            }
        });
    }

    fn refresh_speech_energy(&self) {
        // The render thread only writes the RMS atomic. Never serialize
        // frames or take the watch lock on the audio thread.
        if self.phase_tx.receiver_count() <= 1 {
            return;
        }
        let rms = self.shared.speech_energy();
        self.phase_tx.send_if_modified(|s| {
            if !s.iris_speaking || (s.speech_energy - rms).abs() < 0.005 {
                return false;
            }
            s.speech_energy = rms;
            s.generation = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
            true
        });
    }

    // Audio events arrive on a different task from VAD. An old interruption
    // must not replace the new speaker's listening or processing pose.
    pub fn finish_playback(&self, interrupted: bool) {
        self.clear_speech_segment(interrupted);
        self.phase_tx.send_if_modified(|s| {
            if interrupted {
                s.speech_segment_id = 0;
                s.speech_text = None;
                s.speech_duration_ms = 0;
            }
            if !s.iris_speaking && !interrupted {
                return false;
            }
            if s.iris_speaking {
                s.phase = if interrupted {
                    s.emotion = None;
                    IrisBloomPhase::Interrupted
                } else if self.is_any_voice_active() {
                    IrisBloomPhase::Listening
                } else {
                    IrisBloomPhase::Idle
                };
                s.iris_speaking = false;
                s.speech_energy = 0.;
            }
            s.generation = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
            true
        });
    }

    pub fn bloom_state(&self) -> IrisBloomState {
        let mut s = self.phase_rx.borrow().clone();
        s.voice_active = self.is_any_voice_active();
        s.native_voice_active = self.active.load(Ordering::Acquire);
        s.muted = self.shared.is_muted();
        s.sound_muted = self.shared.sound_muted();
        s.iris_speaking = self.shared.is_speaking() || self.browser_speaking.load(Ordering::Acquire);
        s.speech_energy = self.shared.speech_energy();
        if let Ok(g) = self.current_speech.lock() {
            if let Some((id, text, dur)) = g.as_ref() {
                s.speech_segment_id = *id;
                s.speech_text = Some(text.clone());
                s.speech_duration_ms = *dur;
            }
        }
        s
    }

    pub fn record_latency(&self, sample: LatencySample) {
        if let Ok(mut list) = self.latency.lock() {
            while list.len() >= 120 {
                list.pop_front();
            }
            list.push_back(sample);
        }
    }

    pub fn latency_snapshot(&self, limit: usize) -> Value {
        let list = self.latency.lock().unwrap();
        let items: Vec<_> = list.iter().rev().take(limit.clamp(1, 120)).cloned().collect();
        json!({"items": items, "count": items.len()})
    }

    pub fn state_json(&self) -> Value {
        let state = self.bloom_state();
        let diag = self
            .diagnostics
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        json!({
            "active": state.voice_active,
            "muted": state.muted,
            "native_voice_active": state.native_voice_active,
            "sound_muted": state.sound_muted,
            "volume": self.shared.volume(),
            "phase": state.phase,
            "iris_speaking": state.iris_speaking,
            "speech_energy": state.speech_energy,
            "input_device_id": self.shared.input_device.lock().map(|g| g.clone()).unwrap_or_default(),
            "output_device_id": self.shared.output_device.lock().map(|g| g.clone()).unwrap_or_default(),
            "session_id": self.session_id.lock().map(|g| g.clone()).unwrap_or_default(),
            "native_audio": cfg!(windows),
            "ws_input_sessions": self.ws_input_sessions.load(Ordering::Acquire),
            "diagnostics": {
                "last_stage": diag.last_stage,
                "vad_provider": diag.vad_provider,
                "transcripts": diag.transcripts,
                "tts_segments_sent": diag.tts_segments_sent,
                "last_error": diag.last_error,
            },
            "error": self.last_error.lock().map(|g| g.clone()).unwrap_or_default(),
        })
    }

    pub fn apply_settings(&self, settings: &Value, apply_mute: bool) {
        if let Some(id) = settings["voice_input_device_id"].as_str() {
            let mut changed = false;
            if let Ok(mut cur) = self.shared.input_device.lock() {
                if *cur != id {
                    *cur = id.to_owned();
                    changed = true;
                }
            }
            #[cfg(windows)]
            if changed {
                if let Ok(g) = self.wasapi.lock() {
                    if let Some(ref handle) = *g {
                        handle.reload_capture();
                    }
                }
            }
        }
        if let Some(id) = settings["voice_output_device_id"].as_str() {
            let mut changed = false;
            if let Ok(mut cur) = self.shared.output_device.lock() {
                if *cur != id {
                    *cur = id.to_owned();
                    changed = true;
                }
            }
            #[cfg(windows)]
            if changed {
                if let Ok(g) = self.wasapi.lock() {
                    if let Some(ref handle) = *g {
                        handle.reload_playback();
                    }
                }
            }
        }
        if let Some(profile) = settings["voice_microphone_profile"].as_str() {
            if let Ok(mut cur) = self.shared.mic_profile.lock() {
                *cur = profile.to_owned();
            }
        }
        if let Ok(mut dsp) = self.shared.dsp_settings.lock() {
            if let Some(profile) = settings["voice_microphone_profile"].as_str() {
                dsp.profile = MicProfile::from_setting(profile);
            }
            if let Some(echo) = settings["live_conversation_echo_mode"].as_str() {
                dsp.echo_mode = echo.to_owned();
            }
            if let Some(sens) = settings["live_conversation_interruption_sensitivity"].as_str() {
                dsp.interruption_sensitivity = sens.to_owned();
            }
            if let Some(tol) = settings["live_conversation_pause_tolerance"].as_str() {
                dsp.pause_tolerance = tol.to_owned();
            }
        }
        if let Some(vol) = settings["voice_volume"].as_f64() {
            self.shared.set_volume(vol as f32);
            self.phase_tx.send_if_modified(|state| {
                let muted = self.shared.sound_muted();
                if state.sound_muted == muted {
                    return false;
                }
                state.sound_muted = muted;
                state.generation = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
                true
            });
        }
        if apply_mute {
            if let Some(muted) = settings["voice_muted"].as_bool() {
                self.set_muted(muted);
            }
        }
    }

    fn set_muted(&self, muted: bool) {
        if self.shared.set_muted(muted) {
            #[cfg(windows)]
            if let Ok(guard) = self.wasapi.lock() {
                if let Some(handle) = guard.as_ref() {
                    handle.reload_capture();
                }
            }
        }
        self.phase_tx.send_if_modified(|state| {
            if state.muted == muted {
                return false;
            }
            state.muted = muted;
            if muted { state.user_speaking = false; }
            state.generation = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
            true
        });
    }

    pub fn stop(&self) {
        self.active.store(false, Ordering::Release);
        self.shared.interrupt_playback(None);
        if let Ok(mut c) = self.cancel.lock() {
            if let Some(token) = c.take() {
                token.cancel();
            }
        }
        #[cfg(windows)]
        if let Ok(mut w) = self.wasapi.lock() {
            if let Some(handle) = w.take() {
                handle.stop();
            }
        }
        if let Ok(mut t) = self.task.lock() {
            if let Some(handle) = t.take() {
                handle.abort();
            }
        }
        if let Ok(mut s) = self.session_id.lock() {
            *s = None;
        }
        self.clear_speech_segment(true);
        self.set_phase(IrisBloomPhase::Idle, false);
    }
}

/// Collects a short onset before allowing microphone audio into VAD during
/// playback. Durations are measured in samples because capture block sizes vary.
#[derive(Default)]
struct BargeInGate {
    evidence: usize,
    onset: Vec<i16>,
    released: bool,
    confirmed: bool,
    window: std::collections::VecDeque<(usize, bool)>,
    window_samples: usize,
    released_samples: usize,
    quiet_samples: usize,
}

impl BargeInGate {
    fn reset(&mut self) {
        self.evidence = 0;
        self.onset.clear();
        self.released = false;
        self.confirmed = false;
        self.window.clear();
        self.window_samples = 0;
        self.released_samples = 0;
        self.quiet_samples = 0;
    }

    fn push<'a>(&mut self, samples: &'a [i16], user: bool, rms: f32, sensitivity: &str) -> Option<std::borrow::Cow<'a, [i16]>> {
        if self.confirmed {
            return Some(std::borrow::Cow::Borrowed(samples));
        }
        let (required, threshold) = match sensitivity {
            "high" => (2_880, 0.009),
            "low" => (6_400, 0.018),
            _ => (3_200, 0.012),
        };
        let voiced = user && rms > threshold;
        if self.released {
            self.released_samples += samples.len();
            self.quiet_samples = if voiced { 0 } else { self.quiet_samples + samples.len() };
            // A VAD that has not confirmed speech must not leave the gate open.
            if self.released_samples >= 8_000 || self.quiet_samples >= 2_400 {
                self.reset();
                return None;
            }
            return Some(std::borrow::Cow::Borrowed(samples));
        }
        // Count voiced samples only inside a bounded window. Isolated peaks
        // expire even when capture block sizes change.
        self.window.push_back((samples.len(), voiced));
        self.window_samples += samples.len();
        if voiced { self.evidence += samples.len(); }
        while self.window_samples > 8_000 {
            let excess = self.window_samples - 8_000;
            let Some((count, was_voiced)) = self.window.pop_front() else { break };
            let removed = count.min(excess);
            self.window_samples -= removed;
            if was_voiced { self.evidence -= removed; }
            if count > removed { self.window.push_front((count - removed, was_voiced)); }
        }
        self.onset.extend_from_slice(samples);
        // Keep enough onset for VAD and transcription, including short consonant dips.
        let max = 8_000;
        if self.onset.len() > max {
            self.onset.drain(..self.onset.len() - max);
        }
        if self.evidence >= required && self.evidence * 5 >= self.window_samples * 2 {
            self.released = true;
            self.released_samples = 0;
            self.quiet_samples = 0;
            Some(std::borrow::Cow::Owned(std::mem::take(&mut self.onset)))
        } else {
            None
        }
    }

    fn speech_started(&mut self, energy_fallback: bool) -> bool {
        self.confirmed = true;
        !energy_fallback
    }

    fn playback_ended<'a>(&mut self, samples: &'a [i16]) -> std::borrow::Cow<'a, [i16]> {
        if self.confirmed {
            return std::borrow::Cow::Borrowed(samples);
        }
        // Only retain a pending onset when recent frames were accepted as
        // possible speech. Rejected playback echo never enters the next turn.
        let mut trailing = 0usize;
        let mut first_voiced = None;
        let mut position = self.window_samples;
        if !self.released {
            for &(count, voiced) in self.window.iter().rev() {
                position -= count;
                if voiced {
                    if first_voiced.is_none() && trailing > 2_400 { break; }
                    first_voiced = Some(position);
                } else if first_voiced.is_none() {
                    trailing += count;
                }
            }
        }
        let pending = if let Some(position) = first_voiced {
            let start = position.saturating_sub(1_280).min(self.onset.len());
            let mut onset = self.onset[start..].to_vec();
            onset.extend_from_slice(samples);
            std::borrow::Cow::Owned(onset)
        } else {
            std::borrow::Cow::Borrowed(samples)
        };
        self.reset();
        pending
    }
}

#[cfg(test)]
mod barge_in_tests {
    use super::BargeInGate;
    use crate::audio_dsp::{AudioDsp, MicProfile};

    #[test]
    fn quiet_fixture_barge_in_requires_speech_over_echo() {
        fn pcm(bytes: &[u8]) -> Vec<i16> {
            let start = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
            bytes[start..].chunks_exact(2)
                .map(|p| i16::from_le_bytes([p[0], p[1]])).collect()
        }
        let playback = pcm(include_bytes!("../../../tests/fixtures/live_audio/assistant_echo_ru.wav"));
        let speech = pcm(include_bytes!("../../../tests/fixtures/live_audio/quiet_ending_ru.wav"));
        for (overlap, reflection) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut dsp = AudioDsp::new(16_000);
            let mut gate = BargeInGate::default();
            let mut released = false;
            for start in (0..speech.len()).step_by(512) {
                let end = (start + 512).min(speech.len());
                let reference = &playback[start..end];
                let mut mic: Vec<i16> = (start..end).map(|i| {
                    (playback[i] as f32 * 0.28
                        + if reflection && i >= 80 { playback[i - 80] as f32 * 0.06 } else { 0.0 }
                        + if overlap { speech[i] as f32 * 0.35 } else { 0.0 })
                        .clamp(-32768.0, 32767.0) as i16
                }).collect();
                let (user, rms) = dsp.process_pcm16(&mut mic, Some(reference), MicProfile::Speakers, "auto", "balanced");
                released |= gate.push(&mic, user, rms, "balanced").is_some();
            }
            assert_eq!(released, overlap, "quiet speech overlap={overlap}, reflection={reflection}");
        }
    }

    #[test]
    fn transient_and_echo_do_not_release_playback() {
        let mut gate = BargeInGate::default();
        let block = [1000; 320];
        for _ in 0..10 {
            assert!(gate.push(&block, false, 0.2, "high").is_none());
            assert!(gate.push(&block, true, 0.08, "high").is_none());
            assert!(gate.push(&block, true, 0.001, "high").is_none());
        }
    }

    #[test]
    fn sustained_voice_preserves_onset_across_variable_blocks() {
        let mut gate = BargeInGate::default();
        assert!(gate.push(&[1; 1000], true, 0.08, "balanced").is_none());
        assert!(gate.push(&[2; 2000], true, 0.08, "balanced").is_none());
        let onset = gate.push(&[3; 1160], true, 0.08, "balanced").unwrap();
        assert_eq!(onset.len(), 4160);
        assert_eq!(onset[0], 1);
        assert!(gate.push(&[4; 320], false, 0.0, "balanced").is_some());
        gate.reset();
        assert!(gate.push(&[4; 320], true, 0.08, "balanced").is_none());
    }

    #[test]
    fn unconfirmed_release_expires_and_sparse_peaks_do_not_accumulate() {
        let mut gate = BargeInGate::default();
        assert!(gate.push(&[1; 3200], true, 0.04, "balanced").is_some());
        for _ in 0..7 {
            assert!(gate.push(&[0; 320], false, 0.001, "balanced").is_some());
        }
        assert!(gate.push(&[0; 320], false, 0.001, "balanced").is_none());
        assert!(gate.push(&[1; 320], true, 0.08, "balanced").is_none());
        gate.reset();
        for _ in 0..100 {
            assert!(gate.push(&[1; 320], true, 0.08, "balanced").is_none());
            assert!(gate.push(&[0; 1600], false, 0.001, "balanced").is_none());
        }
    }

    #[test]
    fn speech_starting_before_playback_ends_is_preserved_once() {
        let mut gate = BargeInGate::default();
        assert!(gate.push(&[1; 2400], true, 0.04, "balanced").is_none());
        let audio = gate.playback_ended(&[2; 320]);
        assert_eq!(&audio[..2400], &[1; 2400]);
        assert_eq!(&audio[2400..], &[2; 320]);
        assert_eq!(&*gate.playback_ended(&[3; 320]), &[3; 320]);

        assert!(gate.push(&[1; 3200], true, 0.04, "balanced").is_some());
        assert_eq!(&*gate.playback_ended(&[2; 320]), &[2; 320]);
    }

    #[test]
    fn rejected_echo_is_not_replayed_when_playback_ends() {
        let mut gate = BargeInGate::default();
        for _ in 0..20 {
            assert!(gate.push(&[7; 320], false, 0.1, "balanced").is_none());
        }
        assert_eq!(&*gate.playback_ended(&[9; 320]), &[9; 320]);

        assert!(gate.push(&[7; 3200], false, 0.1, "balanced").is_none());
        assert!(gate.push(&[8; 1000], true, 0.04, "balanced").is_none());
        let audio = gate.playback_ended(&[9; 320]);
        assert_eq!(&audio[..1280], &[7; 1280]);
        assert_eq!(&audio[1280..2280], &[8; 1000]);
    }

    #[test]
    fn energy_fallback_keeps_the_entire_turn_without_interrupting_at_onset() {
        let mut gate = BargeInGate::default();
        assert!(gate.push(&[1; 3200], true, 0.04, "balanced").is_some());
        assert!(!gate.speech_started(true));
        for _ in 0..200 {
            assert!(gate.push(&[2; 320], false, 0.0, "balanced").is_some());
        }
        assert_eq!(&*gate.playback_ended(&[3; 320]), &[3; 320]);
        gate.reset();
        assert!(gate.push(&[1; 3200], true, 0.04, "balanced").is_some());
        assert!(gate.speech_started(false));
    }
}

/// Stops playback immediately, records what the user actually heard for silent
/// prompt adaptation, aborts any in-flight generation task, and cancels only the
/// interrupted utterance so a newer turn is never accidentally cancelled.
fn trigger_barge_in(
    core: &Arc<Core>,
    session_id: &str,
    active_turn_task: &mut Option<tokio::task::JoinHandle<()>>,
) {
    let (epoch, snapshot) = core.voice.shared.interrupt_and_capture(None);
    let interrupted_utterance = snapshot.as_ref().map(|s| s.utterance_id.clone());
    core.record_interruption(session_id, snapshot);
    if let Some(prev) = active_turn_task.take() {
        prev.abort();
    }
    let cancel_core = core.clone();
    let cancel_session = session_id.to_owned();
    tokio::spawn(async move {
        cancel_core
            .cancel_interrupted_generation(&cancel_session, interrupted_utterance.as_deref(), epoch)
            .await;
    });
    core.voice.set_phase(IrisBloomPhase::Listening, false);
}

#[derive(Clone)]
pub struct Audio {
    pub session: String,
    pub utterance: String,
    pub index: usize,
    pub pcm: Arc<[u8]>,
    pub cancelled: CancellationToken,
    pub epoch: CancellationToken,
}
struct Gate {
    silero: (f64, f64, usize),
    energy: (f64, f64, usize),
    pre: usize,
    post: usize,
    end: usize,
    fallback: usize,
}
impl Gate {
    fn confirmation_silence(&self, long: bool, confident: bool) -> usize {
        // Only shorten the extra hold for a clear Silero + Smart Turn ending.
        // Natural still covers a 900 ms breath. Patient and uncertain results
        // retain the full window for continued speech.
        if confident {
            match (self.end / 16, long) {
                (500, false) => return self.end,
                (750, false) => return 928 * 16,
                (500, true) => return 1100 * 16,
                (750, true) => return 1350 * 16,
                _ => {}
            }
        }
        self.end + (if long { 900 } else { 550 }) * 16
    }

    fn configured() -> Self {
        let threshold = |name: &str, default: f64| {
            std::env::var(name)
                .ok()
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|v| (0.0..=1.0).contains(v))
                .unwrap_or(default)
        };
        let samples = |name: &str, default: usize| {
            std::env::var(name)
                .ok()
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(default)
                .min(10000)
                * 16
        };
        Self {
            silero: (
                threshold(
                    "VOICE_SILERO_VAD_START_THRESHOLD",
                    threshold("VOICE_VAD_THRESHOLD", 0.55),
                ),
                threshold("VOICE_SILERO_VAD_END_THRESHOLD", 0.35),
                samples("VOICE_SILERO_VAD_MIN_SPEECH_MS", 64),
            ),
            energy: (
                threshold("VOICE_ENERGY_VAD_START_RMS", 0.018),
                threshold("VOICE_ENERGY_VAD_END_RMS", 0.012),
                samples("VOICE_ENERGY_VAD_MIN_SPEECH_MS", 120),
            ),
            pre: samples("VOICE_VAD_PRE_ROLL_MS", 900) * 2,
            post: samples("VOICE_VAD_POST_ROLL_MS", 180),
            end: samples("VOICE_VAD_LIVE_END_SILENCE_MS", 750),
            fallback: samples("VOICE_VAD_LIVE_FALLBACK_END_SILENCE_MS", 1100),
        }
    }
}
struct ProvisionalTurn {
    events: Vec<FeedEvent>,
    confident: bool,
}

pub struct VoiceInput {
    gate: Gate,
    models: Arc<Models>,
    _lease: OwnedSemaphorePermit,
    epoch: CancellationToken,
    pending: VecDeque<u8>,
    audio: Vec<u8>,
    speech: bool,
    onset: usize,
    silence: usize,
    checked: bool,
    live: bool,
    provisional: Option<ProvisionalTurn>,
    energy: bool,
    first: bool,
    next_prefix: usize,
    prefix: Option<tokio::task::JoinHandle<()>>,
}
impl Drop for VoiceInput {
    fn drop(&mut self) {
        if let Some(t) = self.prefix.take() {
            t.abort()
        }
    }
}
#[derive(Clone, Debug)]
pub enum FeedEvent {
    SpeechStarted,
    VadFallback { reason: String },
    TurnCandidate,
    TurnPending,
    TurnCompleted { forced: bool, provider: &'static str },
    Finalizing,
    EmptyTranscript,
    Transcript { raw: String, stt_ms: u64, audio_ms: u64 },
}

impl FeedEvent {
    fn recognized(response: &Value, stt_ms: u64, audio_ms: u64) -> Self {
        match response["text"].as_str().filter(|s| !s.trim().is_empty()) {
            Some(text) => Self::Transcript { raw: text.to_owned(), stt_ms, audio_ms },
            None => Self::EmptyTranscript,
        }
    }
}

impl Models {
    pub fn input(self: &Arc<Self>) -> Result<VoiceInput> {
        let epoch = self.epoch(Kind::Stt)?;
        let token = epoch.child_token();
        let lease = self.input_lock.clone().try_acquire_owned()?;
        if let Ok(mut slot) = self.input_cancel.lock() {
            *slot = Some(token.clone());
        }
        Ok(VoiceInput {
            gate: Gate::configured(),
            models: self.clone(),
            _lease: lease,
            epoch: token,
            pending: VecDeque::new(),
            audio: Vec::new(),
            speech: false,
            onset: 0,
            silence: 0,
            checked: false,
            live: false,
            provisional: None,
            energy: std::env::var("VOICE_VAD_PROVIDER").as_deref() == Ok("energy"),
            first: true,
            next_prefix: 28 * 32000,
            prefix: None,
        })
    }

    /// Acquires the single voice input lease, cancelling any stale WebSocket input
    /// owner and waiting briefly for clean handoff on rapid reconnects.
    pub async fn input_replaceable(self: &Arc<Self>) -> Result<VoiceInput> {
        let epoch = self.epoch(Kind::Stt)?;
        let prev = self.input_cancel.lock().ok().and_then(|mut g| g.take());
        if let Some(tok) = prev {
            tok.cancel();
        }
        let lease = tokio::time::timeout(
            std::time::Duration::from_millis(750),
            self.input_lock.clone().acquire_owned(),
        )
        .await
        .map_err(|_| anyhow::anyhow!("Voice input lease busy"))??;
        let token = epoch.child_token();
        if let Ok(mut slot) = self.input_cancel.lock() {
            *slot = Some(token.clone());
        }
        Ok(VoiceInput {
            gate: Gate::configured(),
            models: self.clone(),
            _lease: lease,
            epoch: token,
            pending: VecDeque::new(),
            audio: Vec::new(),
            speech: false,
            onset: 0,
            silence: 0,
            checked: false,
            live: false,
            provisional: None,
            energy: std::env::var("VOICE_VAD_PROVIDER").as_deref() == Ok("energy"),
            first: true,
            next_prefix: 28 * 32000,
            prefix: None,
        })
    }
}
impl VoiceInput {
    fn valid(&self) -> Result<()> {
        ensure!(!self.epoch.is_cancelled(), "expired voice input");
        Ok(())
    }
    pub fn energy_fallback(&self) -> bool {
        self.energy
    }
    pub fn active_vad_provider(&self) -> &'static str {
        if self.energy { "energy" } else { "silero" }
    }
    pub fn speaking(&self) -> bool {
        self.speech
    }
    pub fn feed_with_pause_tolerance(&mut self, pause_tolerance: &str) {
        let end_ms = match pause_tolerance {
            "short" => 500,
            "patient" => 1150,
            _ => 750,
        };
        self.live = true;
        self.gate.end = end_ms * 16;
    }

    pub async fn flush(&mut self) -> Result<Vec<FeedEvent>> {
        self.valid()?;
        let mut events = Vec::new();
        if !self.speech || self.audio.len() < 8_000 {
            self.audio.clear();
            self.pending.clear();
            self.speech = false;
            self.onset = 0;
            self.silence = 0;
            self.provisional = None;
            self.checked = false;
            return Ok(events);
        }
        let size = self.audio.len();
        let tail = size.saturating_sub(self.silence.saturating_sub(self.gate.post) * 2);
        if tail >= 320 {
            events.push(FeedEvent::TurnCompleted {
                forced: true,
                provider: "stop-flush",
            });
            events.push(FeedEvent::Finalizing);
            if let Some(t) = self.prefix.take() {
                let _ = t.await;
            }
            self.valid()?;
            let stt_started = Instant::now();
            let (m, _) = self
                .models
                .request(Kind::Stt, json!({}), &self.audio[..tail])
                .await?;
            self.valid()?;
            let stt_ms = stt_started.elapsed().as_millis() as u64;
            let audio_ms = (tail / 32) as u64;
            events.push(FeedEvent::recognized(&m, stt_ms, audio_ms));
        }
        self.audio.clear();
        self.pending.clear();
        self.speech = false;
        self.onset = 0;
        self.silence = 0;
        self.provisional = None;
        self.checked = false;
        self.next_prefix = 28 * 32000;
        Ok(events)
    }

    pub async fn feed(&mut self, data: &[u8]) -> Result<Vec<String>> {
        let events = self.feed_detailed(data).await?;
        Ok(events
            .into_iter()
            .filter_map(|ev| match ev {
                FeedEvent::Transcript { raw, .. } => Some(raw),
                _ => None,
            })
            .collect())
    }

    fn discard_capture(&mut self) {
        if let Some(task) = self.prefix.take() {
            task.abort();
        }
        self.audio.clear();
        self.pending.clear();
        self.first = true;
        self.speech = false;
        self.onset = 0;
        self.silence = 0;
        self.provisional = None;
        self.checked = false;
        self.next_prefix = 28 * 32000;
    }

    pub async fn feed_detailed(&mut self, data: &[u8]) -> Result<Vec<FeedEvent>> {
        let mut events = self.process_frames(data).await?;
        self.confirm_live_turn(&mut events, false);
        Ok(events)
    }

    async fn process_frames(&mut self, data: &[u8]) -> Result<Vec<FeedEvent>> {
        self.valid()?;
        ensure!(data.len() % 2 == 0 && data.len() <= 45 * 32000);
        self.pending.extend(data);
        let mut results = vec![];
        let ready_frames = self.pending.len() / 1024;
        if ready_frames == 0 {
            return Ok(results);
        }
        let batch_bytes = ready_frames * 1024;
        let batch: Vec<u8> = self.pending.drain(..batch_bytes).collect();
        let mut scores: Vec<Option<f64>> = vec![None; ready_frames];
        if !self.energy {
            let vad_res = self
                .models
                .request(Kind::Vad, json!({"reset": self.first}), &batch)
                .await;
            self.valid()?;
            let mut fallback_reason: Option<String> = None;
            match vad_res {
                Ok((m, _)) => {
                    if let Some(arr) = m["scores"].as_array() {
                        if arr.len() == ready_frames {
                            for (i, v) in arr.iter().enumerate() {
                                scores[i] = v.as_f64();
                            }
                        } else {
                            fallback_reason = Some(format!(
                                "Silero VAD returned {} scores for {} frames",
                                arr.len(),
                                ready_frames
                            ));
                        }
                    } else {
                        fallback_reason = Some("Silero VAD returned invalid scores".into());
                    }
                }
                Err(err) => {
                    fallback_reason = Some(err.to_string());
                }
            }
            if scores.iter().all(Option::is_none) {
                self.energy = true;
                results.push(FeedEvent::VadFallback {
                    reason: fallback_reason
                        .unwrap_or_else(|| "Silero VAD unavailable; using energy VAD".into()),
                });
            }
            self.first = false;
        }
        for (i, frame) in batch.chunks_exact(1024).enumerate() {
            let score = scores[i];
            let (value, (start, end, required)) = if let Some(p) = score {
                (p, self.gate.silero)
            } else {
                let rms = (frame
                    .chunks_exact(2)
                    .map(|p| (i16::from_le_bytes([p[0], p[1]]) as f64 / 32768.).powi(2))
                    .sum::<f64>()
                    / 512.)
                    .sqrt();
                (rms, self.gate.energy)
            };
            if !self.speech {
                let was_speech = self.speech;
                self.onset = if value >= start { self.onset + 512 } else { 0 };
                if self.audio.len() > self.gate.pre {
                    self.audio.drain(..self.audio.len() - self.gate.pre);
                }
                self.speech = self.onset >= required.max(1);
                if !was_speech && self.speech {
                    results.push(FeedEvent::SpeechStarted);
                }
            }
            self.audio.extend_from_slice(frame);
            if !self.speech {
                continue;
            }
            if value < end {
                self.silence += 512;
            } else {
                self.silence = 0;
                self.provisional = None;
                self.checked = false;
            }
            let size = self.audio.len();
            if size >= self.next_prefix && self.prefix.as_ref().is_none_or(|t| t.is_finished()) {
                let models = self.models.clone();
                let a = self.audio.clone();
                let token = self.epoch.clone();
                self.next_prefix += 16 * 32000;
                self.prefix = Some(tokio::spawn(async move {
                    tokio::select! {biased;_=token.cancelled()=>{},_=models.request(Kind::Stt,json!({"op":"prefix"}),&a)=>{}}
                }));
            }
            let tail = size.saturating_sub(self.silence.saturating_sub(self.gate.post) * 2);
            // STT already chunks long audio. Let a live speaker finish the
            // sentence instead of submitting every 45 seconds to chat.
            let at_limit = size >= (if self.live { 180 } else { 45 }) * 32000;
            if self.provisional.is_some() && !at_limit {
                continue;
            }
            let mut finish = at_limit || self.silence >= 40000;
            let mut forced_turn = finish;
            let mut confident = false;
            let mut turn_provider: &'static str = if finish { "forced-timeout" } else { "smart-turn" };
            let mut candidate = if self.energy { self.gate.fallback } else { self.gate.end };
            if self.live && size >= 12 * 32000 {
                // Avoid re-running STT on an entire monologue at every breath.
                // Allow local work a head start, but never within a 900 ms pause.
                let extra_ms = if !self.energy && self.gate.end <= 750 * 16 { 300 } else { 500 };
                candidate = candidate.max(self.gate.end + extra_ms * 16).max(1000 * 16);
            } else if self.live && !self.energy && self.gate.end <= 750 * 16 {
                // The STT input stops growing after post-roll. Start local
                // inference four VAD frames early, keeping the result revocable.
                candidate = candidate.saturating_sub(4 * 512).max(self.gate.post.min(candidate));
            }
            if !finish && !self.checked && self.silence >= candidate {
                self.checked = true;
                results.push(FeedEvent::TurnCandidate);
                finish = match self
                    .models
                    // Smart Turn consumes only the last eight seconds.
                    .request(Kind::Turn, json!({}), &self.audio[tail.saturating_sub(8 * 32000)..tail])
                    .await
                {
                    Ok((m, _)) => {
                        confident = !self.energy
                            && m["probability"].as_f64().is_some_and(|p| p >= 0.9);
                        m["complete"] == true
                    }
                    Err(_) => {
                        forced_turn = true;
                        turn_provider = "silence-fallback";
                        true
                    }
                };
                self.valid()?;
                if !finish {
                    results.push(FeedEvent::TurnPending);
                }
            }
            if finish {
                if let Some(t) = self.prefix.take() {
                    let _ = t.await;
                }
                self.valid()?;
                if tail >= 320 {
                    let boundary = results.len();
                    results.push(FeedEvent::TurnCompleted {
                        forced: forced_turn,
                        provider: turn_provider,
                    });
                    results.push(FeedEvent::Finalizing);
                    let stt_started = Instant::now();
                    let (m, _) = self
                        .models
                        .request(Kind::Stt, json!({}), &self.audio[..tail])
                        .await?;
                    self.valid()?;
                    let stt_ms = stt_started.elapsed().as_millis() as u64;
                    let audio_ms = (tail / 32) as u64;
                    results.push(FeedEvent::recognized(&m, stt_ms, audio_ms));
                    if self.live && !at_limit {
                        // Retain PCM until VAD examines frames captured during
                        // Turn/STT. Resumed speech discards these events.
                        self.provisional = Some(ProvisionalTurn {
                            events: results.split_off(boundary),
                            confident,
                        });
                        continue;
                    }
                }
                self.audio.clear();
                self.speech = false;
                self.onset = 0;
                self.silence = 0;
                self.provisional = None;
                self.checked = false;
                self.next_prefix = 28 * 32000;
            }
        }
        Ok(results)
    }
    fn confirm_live_turn(&mut self, events: &mut Vec<FeedEvent>, queued: bool) {
        let Some(turn) = self.provisional.as_ref() else {
            return;
        };
        let required = self.gate.confirmation_silence(self.audio.len() >= 12 * 32000, turn.confident);
        if queued || self.silence < required {
            return;
        }
        events.extend(self.provisional.take().unwrap().events);
        self.audio.clear();
        self.speech = false;
        self.onset = 0;
        self.silence = 0;
        self.checked = false;
        self.next_prefix = 28 * 32000;
    }

    pub async fn submit(
        &mut self,
        core: &Arc<Core>,
        session: &str,
        data: &[u8],
    ) -> Result<Vec<Value>> {
        ensure!(Arc::ptr_eq(&self.models, &core.models));
        let mut replies = vec![];
        for message in self.feed(data).await? {
            self.valid()?;
            let terms = crate::dictionaries::for_voice(&core.config.profile, true);
            let message = crate::dictionaries::correct_stt(&message, &terms);
            replies.push(
                core.chat(
                    Chat {
                        session_id: session.into(),
                        message,
                        client_message_id: None,
                    },
                    true,
                )
                .await?,
            );
        }
        Ok(replies)
    }
}
fn segments(text: &str) -> Vec<String> {
    fn merge(v: &mut Vec<String>) {
        let n = v.len();
        if n >= 2 && v[n - 1].split_whitespace().count() <= 3 {
            let combined = format!("{} {}", v[n - 2], v[n - 1]);
            if combined.chars().count() <= 112 && combined.split_whitespace().count() <= 18 {
                v.truncate(n - 2);
                v.push(combined);
            }
        }
    }
    let mut out = Vec::new();
    let mut sentence = Vec::new();
    let render = |words: &[&str], out: &mut Vec<String>| {
        let fits = words.len() <= 18 && words.join(" ").chars().count() <= 90;
        let split = if fits {
            ""
        } else if words.iter().any(|w| w.ends_with([';', ':'])) {
            ";:"
        } else {
            ","
        };
        let mut current = vec![];
        let mut parts = vec![];
        for &word in words {
            if !current.is_empty()
                && (current.len() == 18
                    || current.join(" ").chars().count() + 1 + word.chars().count() > 90)
            {
                parts.push(current.join(" "));
                current.clear();
            }
            current.push(word);
            if word.ends_with(|c| split.contains(c)) {
                parts.push(current.join(" "));
                current.clear();
            }
        }
        if !current.is_empty() {
            parts.push(current.join(" "));
        }
        merge(&mut parts);
        out.extend(parts)
    };
    for word in text.split_whitespace() {
        sentence.push(word);
        if word.ends_with(['.', '!', '?', '…', '。', '！', '？']) {
            render(&sentence, &mut out);
            sentence.clear();
        }
    }
    if !sentence.is_empty() {
        render(&sentence, &mut out);
    }
    merge(&mut out);
    out
}
impl Core {
    pub fn subscribe_audio(&self) -> broadcast::Receiver<Audio> {
        self.audio.subscribe()
    }
    pub(crate) async fn speak(
        &self,
        session: &str,
        utterance: &str,
        text: &str,
        cancel: &CancellationToken,
    ) -> Result<()> {
        if self.audio.receiver_count() == 0 {
            return Ok(());
        }
        let settings = self.settings().await?;
        if settings["voice_tts_enabled"] != true {
            return Ok(());
        }
        let epoch = self.models.epoch(Kind::Tts)?;
        let lexicon = self.load_pronunciation_lexicon().await;
        let mut index = 0;
        let mut emit = |pcm: Vec<u8>| -> Result<()> {
            ensure!(!cancel.is_cancelled() && !epoch.is_cancelled());
            self.audio
                .send(Audio {
                    session: session.into(),
                    utterance: utterance.into(),
                    index,
                    pcm: pcm.into(),
                    cancelled: cancel.clone(),
                    epoch: epoch.clone(),
                })
                .ok()
                .context("audio receiver closed")?;
            index += 1;
            Ok(())
        };
        for segment in segments(text) {
            let run = async {
                let (m, _) = self
                    .models
                    .request(
                        Kind::Accent,
                        json!({"text":segment,"pronunciations":lexicon}),
                        &[],
                    )
                    .await?;
                let options = json!({
                "delivery":true,"model_text":m["model_text"],
                "voice":settings["voice_tts_voice"],"style":settings["voice_tts_style"],
                "expression":settings["voice_tts_expression_level"],"tempo":settings["voice_playback_rate"]
                });
                let (_, pcm) = self.models.request(Kind::Tts, options, &[]).await?;
                emit(pcm)
            };
            tokio::select! {biased;_=cancel.cancelled()=>return Ok(()),_=epoch.cancelled()=>return Ok(()),r=run=>r?};
        }
        Ok(())
    }

    pub(crate) async fn load_pronunciation_lexicon(&self) -> Value {
        crate::dictionaries::for_voice(&self.config.profile, false)["pronunciations"].clone()
    }

    /// Synthesizes a single speakable clause and delivers it to both audio broadcast subscribers
    /// and the native WASAPI playback queue (if `playback_epoch` is still current).
    pub(crate) async fn speak_segment_pipelined(
        &self,
        session: &str,
        utterance: &str,
        index: usize,
        segment: &str,
        settings: &Value,
        lexicon: &Value,
        playback_epoch: u64,
        cancel: &CancellationToken,
        model_epoch: &CancellationToken,
        started_at: Instant,
    ) -> Result<Option<u64>> {
        if cancel.is_cancelled() || model_epoch.is_cancelled() {
            return Ok(None);
        }
        if playback_epoch != self.voice.shared.current_epoch() {
            return Ok(None);
        }
        let run = async {
            let (m, _) = self
                .models
                .request(
                    Kind::Accent,
                    json!({"text": segment, "pronunciations": lexicon}),
                    &[],
                )
                .await?;
            if cancel.is_cancelled() || model_epoch.is_cancelled() {
                return Ok::<Option<Vec<u8>>, anyhow::Error>(None);
            }
            let options = json!({
                "delivery": true,
                "model_text": m["model_text"],
                "voice": settings["voice_tts_voice"],
                "style": settings["voice_tts_style"],
                "expression": settings["voice_tts_expression_level"],
                "tempo": settings["voice_playback_rate"],
            });
            let (_, pcm) = self.models.request(Kind::Tts, options, &[]).await?;
            Ok(Some(pcm))
        };
        let pcm = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Ok(None),
            _ = model_epoch.cancelled() => return Ok(None),
            r = run => match r? {
                Some(bytes) => bytes,
                None => return Ok(None),
            }
        };
        if cancel.is_cancelled()
            || model_epoch.is_cancelled()
            || playback_epoch != self.voice.shared.current_epoch()
        {
            return Ok(None);
        }
        let arc: Arc<[u8]> = pcm.into();
        let _ = self.audio.send(Audio {
            session: session.into(),
            utterance: utterance.into(),
            index,
            pcm: arc.clone(),
            cancelled: cancel.clone(),
            epoch: model_epoch.clone(),
        });
        let duration_seconds = arc.len() as f64 / (44_100.0 * 2.0);
        let enqueued = self.voice.shared.enqueue_playback_segment(
            utterance.to_owned(),
            index,
            segment.to_owned(),
            duration_seconds,
            arc,
            playback_epoch,
        );
        if enqueued {
            Ok(Some(started_at.elapsed().as_millis() as u64))
        } else {
            Ok(None)
        }
    }

    pub async fn start_native_voice(self: &Arc<Self>, session_id: Option<String>) -> Result<Value> {
        if self.voice.active.load(Ordering::Acquire) {
            return Ok(self.voice.state_json());
        }
        let settings = self.settings().await?;
        self.voice.apply_settings(&settings, false);

        // Respect manual unload and game mode — never silently revive suspended models.
        let required_kinds: &[Kind] = if self.models.wanted(Kind::Vad, &settings) {
            &[Kind::Stt, Kind::Vad]
        } else {
            &[Kind::Stt]
        };
        for &k in required_kinds {
            let st = self.models.status(k);
            if st["manual"] == true {
                anyhow::bail!("Voice model '{}' is manually unloaded; restore it first", k.name());
            }
            if st["game"] == true {
                anyhow::bail!("Voice model '{}' is paused by game mode", k.name());
            }
        }

        let session = match session_id {
            Some(s) if !s.trim().is_empty() => s,
            _ => {
                let opened = self.session(None).await?;
                opened["session_id"].as_str().unwrap_or("default").to_owned()
            }
        };
        let mut input = self.models.input_replaceable().await?;
        let token = self.shutdown_token().child_token();
        if let Ok(mut slot) = self.voice.cancel.lock() {
            *slot = Some(token.clone());
        }
        if let Ok(mut slot) = self.voice.session_id.lock() {
            *slot = Some(session.clone());
        }
        if let Ok(mut err) = self.voice.last_error.lock() {
            *err = None;
        }
        self.voice.update_diagnostics(|d| {
            d.mode = Some("native_wasapi".into());
            d.source_sample_rate = 16_000;
            d.canonical_sample_rate = 16_000;
            d.channels = 1;
            d.vad_provider = Some(if self.models.wanted(Kind::Vad, &settings) {
                "silero".into()
            } else {
                "energy".into()
            });
            d.last_stage = Some("native_voice_started".into());
            d.last_error = None;
        });
        #[cfg(windows)]
        let (mic_tx, mut mic_rx) = tokio::sync::mpsc::channel::<(u64, Vec<i16>)>(128);
        #[cfg(windows)]
        {
            let handle = match audio::start_wasapi(self.voice.shared.clone(), mic_tx) {
                Some(handle) => handle,
                None => {
                    self.voice.stop();
                    return None.context("Could not start native WASAPI audio engine");
                }
            };
            if let Ok(mut w) = self.voice.wasapi.lock() {
                *w = Some(handle);
            }
        }

        self.voice.active.store(true, Ordering::Release);
        self.voice.set_phase(IrisBloomPhase::Listening, false);

        let core = self.clone();
        let event_token = token.clone();
        let event_session = session.clone();
        let mut audio_events = self.voice.shared.events.subscribe();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = event_token.cancelled() => break,
                    _ = tokio::time::sleep(std::time::Duration::from_millis(50)),
                        if core.voice.phase_rx.borrow().iris_speaking => core.voice.refresh_speech_energy(),
                    ev = audio_events.recv() => match ev {
                        Ok(AudioEvent::PlaybackStarted { utterance_id }) => {
                            core.voice.set_phase(IrisBloomPhase::Speaking, true);
                            core.events.publish("voice.playback_started", "info", "Native playback started", json!({"session_id": event_session, "utterance_id": utterance_id}));
                        }
                        Ok(AudioEvent::SegmentStarted { utterance_id, segment_id, text, duration_seconds }) => {
                            core.voice.set_speech_segment(text.clone(), duration_seconds);
                            core.events.publish(
                                "voice.playback_segment_started",
                                "info",
                                "Native playback segment started",
                                json!({
                                    "session_id": event_session,
                                    "utterance_id": utterance_id,
                                    "segment_id": segment_id,
                                    "text": text,
                                    "duration_seconds": duration_seconds,
                                }),
                            );
                        }
                        Ok(AudioEvent::PlaybackFinished { utterance_id }) => {
                            core.voice.finish_playback(false);
                            core.events.publish("voice.playback_finished", "info", "Native playback finished", json!({"session_id": event_session, "utterance_id": utterance_id}));
                        }
                        Ok(AudioEvent::PlaybackInterrupted { utterance_id }) => {
                            core.voice.finish_playback(true);
                            core.events.publish("voice.playback_interrupted", "info", "Native playback interrupted", json!({"session_id": event_session, "utterance_id": utterance_id}));
                        }
                        Ok(AudioEvent::DeviceChanged { kind, detail }) => {
                            core.events.publish("voice.device_changed", "info", "Audio device updated", json!({"kind": kind, "device_id": detail}));
                        }
                        Ok(AudioEvent::DeviceError { kind, message }) => {
                            if let Ok(mut e) = core.voice.last_error.lock() {
                                *e = Some(message.clone());
                            }
                            core.events.publish("voice.device_error", "warning", &message, json!({"kind": kind}));
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        });

        #[cfg(windows)]
        {
            let core = self.clone();
            let loop_token = token.clone();
            let session_for_loop = session.clone();
            let handle = tokio::spawn(async move {
                let mut dsp = AudioDsp::new(16_000);
                let mut ref_buf = vec![0i16; 2048];
                let mut pcm_bytes = Vec::with_capacity(4096);
                let mut barge_gate = BargeInGate::default();
                let mut active_turn_task: Option<tokio::task::JoinHandle<()>> = None;
                let mut pending_frames = 0u64;
                let mut pending_bytes = 0u64;
                let mut pending_samples = 0u64;
                let mut pending_non_silent = 0u64;
                while !loop_token.is_cancelled() {
                    let (capture_session, mut samples) = tokio::select! {
                        biased;
                        _ = core.voice.shared.capture_changed.notified() => {
                            input.discard_capture();
                            dsp = AudioDsp::new(16_000);
                            barge_gate.reset();
                            core.voice.user_speech_ended();
                            continue;
                        }
                        _ = loop_token.cancelled() => break,
                        msg = mic_rx.recv() => match msg {
                            Some(s) => s,
                            None => break,
                        }
                    };
                    if core.voice.shared.capture_session() != Some(capture_session) || samples.is_empty() {
                        continue;
                    }
                    let dsp_cfg = core.voice.shared.dsp_settings();
                    input.feed_with_pause_tolerance(&dsp_cfg.pause_tolerance);

                    let ref_opt = if core.voice.shared.is_speaking() {
                        if ref_buf.len() < samples.len() {
                            ref_buf.resize(samples.len(), 0);
                        }
                        let n = core.voice.shared.read_echo_ref(&mut ref_buf[..samples.len()]);
                        if n > 0 { Some(&ref_buf[..n]) } else { None }
                    } else {
                        None
                    };

                    let (is_user, rms) = dsp.process_pcm16(
                        &mut samples,
                        ref_opt,
                        dsp_cfg.profile,
                        &dsp_cfg.echo_mode,
                        &dsp_cfg.interruption_sensitivity,
                    );

                    pending_frames += 1;
                    pending_bytes += (samples.len() * 2) as u64;
                    pending_samples += samples.len() as u64;
                    if rms > 0.008 {
                        pending_non_silent += 1;
                    }
                    if pending_frames >= 20 {
                        let f = pending_frames;
                        let b = pending_bytes;
                        let s = pending_samples;
                        let ns = pending_non_silent;
                        pending_frames = 0;
                        pending_bytes = 0;
                        pending_samples = 0;
                        pending_non_silent = 0;
                        core.voice.update_diagnostics(|d| {
                            d.input_frames += f;
                            d.input_bytes += b;
                            d.canonical_samples += s;
                            d.non_silent_frames += ns;
                            d.last_rms = rms;
                        });
                    }

                    pcm_bytes.clear();
                    pcm_bytes.reserve(samples.len() * 2);
                    let feed_samples = if core.voice.shared.is_speaking() {
                        match barge_gate.push(&samples, is_user, rms, &dsp_cfg.interruption_sensitivity) {
                            Some(buffered) => buffered,
                            None => {
                                input.discard_capture();
                                continue;
                            }
                        }
                    } else {
                        barge_gate.playback_ended(&samples)
                    };
                    for s in feed_samples.iter() {
                        pcm_bytes.extend_from_slice(&s.to_le_bytes());
                    }
                    let was_speaking = input.speaking();
                    let outcome = input.process_frames(&pcm_bytes).await;
                    if core.voice.shared.capture_session() != Some(capture_session) {
                        continue;
                    }
                    match outcome {
                        Ok(mut events) => {
                            input.confirm_live_turn(&mut events, !mic_rx.is_empty());
                            let ended = !input.speaking() && (was_speaking || !events.is_empty());
                            for ev in events {
                                if matches!(ev, FeedEvent::SpeechStarted)
                                    && barge_gate.speech_started(input.energy_fallback())
                                    && core.voice.shared.is_speaking()
                                {
                                    trigger_barge_in(&core, &session_for_loop, &mut active_turn_task);
                                }
                                // Unconfirmed energy must not switch Bloom or the
                                // subtitles from speaking to listening mid-answer.
                                if input.energy_fallback() && core.voice.shared.is_speaking()
                                    && !matches!(ev, FeedEvent::Transcript { .. } | FeedEvent::VadFallback { .. })
                                {
                                    continue;
                                }
                                match ev {
                                    FeedEvent::SpeechStarted => {
                                        core.voice.update_diagnostics(|d| {
                                            d.speech_starts += 1;
                                            d.last_stage = Some("speech_started".into());
                                        });
                                        core.voice.user_speech_started();
                                        core.events.publish(
                                            "voice.speech_started",
                                            "info",
                                            "User speech started",
                                            json!({"session_id": session_for_loop}),
                                        );
                                    }
                                    FeedEvent::VadFallback { reason } => {
                                        core.voice.update_diagnostics(|d| {
                                            d.vad_provider = Some("energy".into());
                                            d.vad_fallback_reason = Some(reason.clone());
                                            d.last_stage = Some("vad_fallback".into());
                                        });
                                        core.events.publish(
                                            "voice.vad_fallback",
                                            "warning",
                                            "Silero VAD unavailable; energy fallback active",
                                            json!({"session_id": session_for_loop, "active_provider": "energy", "reason": reason}),
                                        );
                                    }
                                    FeedEvent::TurnCandidate => {
                                        core.voice.update_diagnostics(|d| {
                                            d.turn_candidates += 1;
                                            d.last_stage = Some("turn_candidate".into());
                                        });
                                        core.events.publish(
                                            "voice.turn_candidate",
                                            "info",
                                            "Turn candidate detected",
                                            json!({"session_id": session_for_loop}),
                                        );
                                    }
                                    FeedEvent::TurnPending => {
                                        core.voice.update_diagnostics(|d| {
                                            d.last_stage = Some("endpoint_pending".into());
                                        });
                                        core.events.publish(
                                            "voice.turn_pending",
                                            "info",
                                            "Waiting for user to continue speaking",
                                            json!({"session_id": session_for_loop}),
                                        );
                                    }
                                    FeedEvent::TurnCompleted { forced, provider } => {
                                        core.voice.update_diagnostics(|d| {
                                            d.turn_completions += 1;
                                            d.last_stage = Some("turn_completed".into());
                                        });
                                        core.events.publish(
                                            "voice.turn_completed",
                                            "info",
                                            "Turn completed",
                                            json!({"session_id": session_for_loop, "provider": provider, "fallback": forced}),
                                        );
                                    }
                                    FeedEvent::Finalizing => {
                                        core.voice.update_diagnostics(|d| {
                                            d.last_stage = Some("finalizing".into());
                                        });
                                        core.events.publish(
                                            "voice.finalizing",
                                            "info",
                                            "Finalizing transcript",
                                            json!({"session_id": session_for_loop}),
                                        );
                                    }
                                    FeedEvent::EmptyTranscript => {
                                        core.events.publish(
                                            "voice.empty_transcript",
                                            "info",
                                            "No speech recognized",
                                            json!({"session_id": session_for_loop}),
                                        );
                                    }
                                    FeedEvent::Transcript { raw, stt_ms, audio_ms } => {
                                        if core.voice.shared.capture_session() != Some(capture_session) {
                                            continue;
                                        }
                                        let terms = crate::dictionaries::for_voice(&core.config.profile, true);
                                        let text = crate::dictionaries::correct_stt(&raw, &terms);
                                        if text.trim().is_empty() {
                                            continue;
                                        }
                                        core.voice.update_diagnostics(|d| {
                                            d.transcripts += 1;
                                            d.last_stt_ms = Some(stt_ms);
                                            d.last_stage = Some("transcript_final".into());
                                        });
                                        // Guarantee any remaining old playback is flushed before starting the new turn.
                                        if core.voice.shared.has_pending_playback() {
                                            barge_gate.reset();
                                            trigger_barge_in(&core, &session_for_loop, &mut active_turn_task);
                                        }
                                        core.voice.set_phase(IrisBloomPhase::Processing, false);
                                        core.events.publish(
                                            "voice.transcript.final",
                                            "info",
                                            "Voice transcript finalized",
                                            json!({"session_id": session_for_loop, "text": text, "stt_ms": stt_ms, "audio_ms": audio_ms}),
                                        );
                                        // Spawn turn generation asynchronously so mic DSP & barge-in stay live.
                                        if let Some(prev) = active_turn_task.take() {
                                            prev.abort();
                                        }
                                        let turn_core = core.clone();
                                        let turn_session = session_for_loop.clone();
                                        active_turn_task = Some(tokio::spawn(async move {
                                            let response = turn_core
                                                .chat(
                                                    Chat {
                                                        session_id: turn_session.clone(),
                                                        message: text,
                                                        client_message_id: None,
                                                    },
                                                    true,
                                                )
                                                .await;
                                            if let Ok(ref response) = response
                                                && response["status"] == "editor"
                                            {
                                                turn_core.events.publish(
                                                    "ui.open_editor", "info", "Запрошена правка текста",
                                                    json!({"editor_intent":response["editor_intent"],
                                                        "editor_revision":response["editor_revision"]}),
                                                );
                                            }
                                            if let Err(err) = response {
                                                let msg = err.detail.to_owned();
                                                turn_core.voice.update_diagnostics(|d| {
                                                    d.errors += 1;
                                                    d.last_stage = Some("chat_error".into());
                                                    d.last_error = Some(msg.clone());
                                                });
                                                turn_core.events.publish(
                                                    "voice.error",
                                                    "warning",
                                                    "Voice turn failed",
                                                    json!({"session_id": turn_session, "message": msg}),
                                                );
                                            }
                                            // A failed or silent answer has no PlaybackFinished.
                                            if !turn_core.voice.shared.has_pending_playback() {
                                                turn_core.voice.phase_tx.send_if_modified(|s| {
                                                    if s.phase != IrisBloomPhase::Processing {
                                                        return false;
                                                    }
                                                    s.phase = IrisBloomPhase::Listening;
                                                    s.generation = turn_core.voice.generation.fetch_add(1, Ordering::Relaxed) + 1;
                                                    true
                                                });
                                            }
                                        }));
                                    }
                                }
                            }
                            if ended {
                                barge_gate.reset();
                                core.voice.user_speech_ended();
                            }
                        }
                        Err(err) => {
                            let msg = err.to_string();
                            core.voice.update_diagnostics(|d| {
                                d.errors += 1;
                                d.last_stage = Some("native_feed_error".into());
                                d.last_error = Some(msg.clone());
                            });
                            if let Ok(mut e) = core.voice.last_error.lock() {
                                *e = Some(msg.clone());
                            }
                            core.events.publish(
                                "voice.error",
                                "warning",
                                "Voice input stopped",
                                json!({"session_id": session_for_loop, "message": msg}),
                            );
                            break;
                        }
                    }
                }
                if let Some(prev) = active_turn_task.take() {
                    prev.abort();
                }
                core.voice.active.store(false, Ordering::Release);
                core.models.voice_session_ended();
                core.voice.set_phase(IrisBloomPhase::Idle, false);
            });
            if let Ok(mut t) = self.voice.task.lock() {
                *t = Some(handle);
            }
        }
        self.events.publish(
            "voice.state",
            "info",
            "Native voice mode started",
            self.voice.state_json(),
        );
        Ok(self.voice.state_json())
    }

    pub async fn set_voice_volume(&self, volume: f64) -> crate::core::Result<Value> {
        let volume = volume.clamp(0.0, 1.5);
        let patch = serde_json::Map::from_iter([("voice_volume".into(), json!(volume))]);
        self.patch_settings(patch).await?;
        let state = self.voice.state_json();
        self.events.publish("voice.state", "info", "Voice volume updated", state.clone());
        Ok(state)
    }

    pub async fn set_voice_muted(&self, muted: bool) -> crate::core::Result<Value> {
        // Silence immediately. Only enable capture after a successful write.
        if muted {
            self.voice.set_muted(true);
        }
        let patch = serde_json::Map::from_iter([("voice_muted".into(), json!(muted))]);
        self.patch_settings(patch).await?;
        let state = self.voice.state_json();
        self.events.publish("voice.state", "info", "Microphone mute updated", state.clone());
        Ok(state)
    }

    pub fn stop_native_voice(&self) -> Value {
        self.voice.stop();
        self.models.voice_session_ended();
        let state = self.voice.state_json();
        self.events
            .publish("voice.state", "info", "Native voice mode stopped", state.clone());
        state
    }
}

#[test]
fn bloom_state_distinguishes_native_voice_from_browser_sessions() {
    let voice = VoiceRuntime::new();
    voice.ws_input_sessions.store(1, Ordering::Release);
    let browser = voice.bloom_state();
    assert!(browser.voice_active);
    assert!(!browser.native_voice_active);
    voice.active.store(true, Ordering::Release);
    voice.set_phase(IrisBloomPhase::Listening, false);
    assert!(voice.bloom_state().native_voice_active);
    assert!(voice.phase_rx.borrow().native_voice_active);
    voice.active.store(false, Ordering::Release);
    voice.set_phase(IrisBloomPhase::Idle, false);
    assert!(voice.bloom_state().voice_active);
    assert!(!voice.phase_rx.borrow().native_voice_active);
}

#[test]
fn bloom_follows_render_energy_and_preserves_a_new_speaker() {
    let voice = VoiceRuntime::new();
    let state = voice.phase_rx.clone();
    voice.set_speech_segment("Привет".into(), 1.);
    let id = state.borrow().speech_segment_id;
    voice.shared.speech_energy_bits.store(0.13f32.to_bits(), Ordering::Release);
    voice.refresh_speech_energy();
    assert_eq!(state.borrow().speech_energy, 0.13);
    assert_eq!(state.borrow().speech_segment_id, id);
    voice.user_speech_started();
    voice.finish_playback(true);
    assert_eq!(state.borrow().phase, IrisBloomPhase::Listening);
    assert!(state.borrow().user_speaking && !state.borrow().iris_speaking);
    assert_eq!(state.borrow().speech_segment_id, 0);
    voice.user_speech_ended();
    assert!(!state.borrow().user_speaking);
}

#[test]
fn independent_bloom_controls_invalidate_capture_and_restore_gain() {
    let voice = VoiceRuntime::new();
    voice.active.store(true, Ordering::Release);
    voice.user_speech_started();
    let before = voice.shared.capture_session().unwrap();
    voice.apply_settings(&json!({"voice_volume": 0.37}), false);
    voice.set_muted(true);
    assert!(!voice.phase_rx.borrow().user_speaking);
    assert_eq!(voice.shared.capture_session(), None);
    assert!(!voice.phase_rx.borrow().sound_muted);
    voice.apply_settings(&json!({"voice_volume": 0.0}), false);
    assert!(voice.phase_rx.borrow().sound_muted && voice.phase_rx.borrow().muted);
    voice.set_muted(false);
    assert_ne!(before, voice.shared.capture_session().unwrap());
    assert_eq!(voice.state_json()["sound_muted"], true);
    assert_eq!(voice.state_json()["native_voice_active"], true);
    assert_eq!(voice.shared.restored_volume(), 0.37);
    voice.apply_settings(&json!({"voice_volume": voice.shared.restored_volume()}), false);
    assert!(!voice.phase_rx.borrow().sound_muted && !voice.phase_rx.borrow().muted);
    assert!(voice.phase_rx.borrow().native_voice_active);
}

#[test]
fn mute_survives_unrelated_settings_and_voice_restart() {
    let voice = VoiceRuntime::new();
    voice.apply_settings(&json!({"voice_muted": true}), true);
    assert!(voice.phase_rx.borrow().muted);
    voice.stop();
    voice.apply_settings(&json!({"voice_muted": false, "voice_volume": 0.6}), false);
    assert!(voice.shared.is_muted());
    assert_eq!(voice.state_json()["muted"], true);
    voice.apply_settings(&json!({"voice_muted": false}), true);
    assert!(!voice.phase_rx.borrow().muted);
    assert!(!voice.shared.is_muted());
}

#[test]
fn recognition_finishes_even_when_stt_returns_no_text() {
    for value in [json!({"text":"   "}), json!({})] {
        assert!(matches!(FeedEvent::recognized(&value, 42, 500), FeedEvent::EmptyTranscript));
    }
    assert!(matches!(
        FeedEvent::recognized(&json!({"text":"привет"}), 42, 500),
        FeedEvent::Transcript { stt_ms: 42, audio_ms: 500, .. }
    ));
}

#[test]
fn incremental_segmenter_splits_before_reply_ends() {
    let mut seg = IncrementalSegmenter::default();
    assert!(seg.push("Привет! ").contains(&"Привет!".to_owned()));
    assert!(seg.push("Как твои ").is_empty());
    let rest = seg.flush();
    assert_eq!(rest.as_deref(), Some("Как твои"));
}
#[test]
fn opening_padding_keeps_quiet_consonants_and_all_trailing_samples() {
    let mut pcm = vec![0; 20 * 441 * 2];
    pcm.extend_from_slice(&(-33i16).to_le_bytes());
    pcm.extend_from_slice(&[0; 882]);
    pcm.extend_from_slice(&8192i16.to_le_bytes());
    pcm.extend_from_slice(&[0; 2048]);
    let trimmed = trim_initial_padding(&pcm);
    assert_eq!(trimmed, &pcm[(16 * 441 - 1) * 2..]);
    assert_eq!(trim_initial_padding(trimmed), trimmed);
    assert_eq!(trim_initial_padding(&pcm[..6000]), &pcm[..6000]);
    assert!(trim_initial_padding(&[]).is_empty());
}

#[test]
fn first_clause_starts_early_without_fragmenting_later_speech() {
    let mut seg = IncrementalSegmenter::default();
    assert!(seg.push("Я тебя слышу,").is_empty());
    assert_eq!(seg.push(" расскажи"), ["Я тебя слышу,"]);
    assert!(seg.push(" про то, что").is_empty());
    assert_eq!(seg.flush().as_deref(), Some("расскажи про то, что"));

    let mut seg = IncrementalSegmenter::default();
    assert!(seg.push("Это ровно 12,").is_empty());
    assert!(seg.push("75 рубля").is_empty());
    assert_eq!(seg.flush().as_deref(), Some("Это ровно 12,75 рубля"));
}

#[test]
fn unpunctuated_first_clause_preserves_words_across_deltas() {
    let mut seg = IncrementalSegmenter::default();
    let text = "один два три четыре пять шесть семь восемь девять десять одиннадцать двенадцать";
    let mut parts = Vec::new();
    for ch in text.chars() {
        parts.extend(seg.push(&ch.to_string()));
    }
    assert_eq!(parts.len(), 1);
    assert_eq!(parts[0].split_whitespace().count(), 10);
    parts.extend(seg.flush());
    assert_eq!(parts.join(" "), text);
}

#[test]
fn incremental_segmenter_waits_for_punctuation_context() {
    let mut seg = IncrementalSegmenter::default();
    assert!(seg.push("Число 3.").is_empty());
    assert!(seg.push("14 готово!").is_empty());
    assert_eq!(seg.push(" Далее"), vec!["Число 3.14 готово!"]);
    assert_eq!(seg.flush().as_deref(), Some("Далее"));
}
#[test]
fn segment_unicode() {
    let s = "Привет, мир! ".repeat(50);
    let parts = segments(&s);
    assert!(
        parts
            .iter()
            .all(|v| v.chars().count() <= 112 && v.split_whitespace().count() <= 18)
    );
    assert_eq!(parts.join(" "), s.trim())
}
#[tokio::test]
#[ignore = "requires local model pack and ORT"]
async fn offline_pipeline() -> Result<()> {
    let temporary = tempfile::tempdir()?;
    let models = Models::new(temporary.path());
    let mut input = models.input()?;
    assert!(models.input().is_err());
    models.warm(Kind::Turn).await?;
    for name in [
        "complete_question_ru",
        "quiet_ending_ru",
        "short_pause_continuation_ru",
    ] {
        let wav = std::fs::read(format!("../../tests/fixtures/live_audio/{name}.wav"))?;
        let start = wav.windows(4).position(|w| w == b"data").unwrap() + 8;
        let mut results = vec![];
        for chunk in wav[start..].chunks(1500) {
            results.extend(input.feed(chunk).await?);
        }
        results.extend(input.feed(&vec![0; 96000]).await?);
        println!("{name}: {results:?}");
        assert_eq!(results.len(), 1);
        assert!(!input.energy_fallback());
    }
    models.game(Some("voice"), &json!({})).await;
    assert!(input.feed(&[0; 1024]).await.is_err());
    models.game(None, &json!({})).await;
    drop(input);
    let active = models.clone();
    let pending = tokio::spawn(async move { active.warm(Kind::Accent).await });
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    models.stop(Kind::Accent, true).await;
    assert!(pending.await?.is_err());
    assert!(models.warm(Kind::Accent).await.is_err());
    models.restore(Kind::Accent);
    let (m, _) = models
        .request(
            Kind::Accent,
            json!({"text":"<ru>Привет!</ru> <en>42 projects.</en>"}),
            &[],
        )
        .await?;
    assert!(m["model_text"].as_str().unwrap().contains("forty-two"));
    let mut partial = 0;
    let (_, tail) = models
        .exchange(
            Kind::Tts,
            json!({"model_text":m["model_text"],"stream":true,"chunk_frames":4}),
            &[],
            |data| {
                partial += data.len();
                Ok(())
            },
        )
        .await?;
    assert!(partial > 0 && !tail.is_empty());
    models.close().await;
    Ok(())
}


#[cfg(test)]
fn pending_transcript(text: &str, audio_ms: u64, confident: bool) -> ProvisionalTurn {
    ProvisionalTurn {
        events: vec![FeedEvent::recognized(&json!({"text": text}), 10, audio_ms)],
        confident,
    }
}

#[test]
fn fast_confirmation_respects_pause_profile_confidence_and_queued_audio() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let models = Models::new(dir.path());
    for (profile, confident, ms) in [
        ("short", true, 500),
        ("natural", true, 928),
        ("patient", true, 1700),
        ("short", false, 1050),
        ("natural", false, 1300),
        ("patient", false, 1700),
    ] {
        let mut input = models.input()?;
        input.feed_with_pause_tolerance(profile);
        let long_ms = match (profile, confident) {
            ("short", true) => 1100,
            ("short", false) => 1400,
            ("natural", true) => 1350,
            ("natural", false) => 1650,
            _ => 2050,
        };
        assert_eq!(input.gate.confirmation_silence(true, confident), long_ms * 16);
        input.speech = true;
        input.provisional = Some(pending_transcript("done", 2000, confident));
        let mut events = Vec::new();
        input.silence = ms * 16 - 1;
        input.confirm_live_turn(&mut events, false);
        input.silence += 1;
        input.confirm_live_turn(&mut events, true);
        assert!(events.is_empty() && input.speaking());
        input.confirm_live_turn(&mut events, false);
        input.confirm_live_turn(&mut events, false);
        assert_eq!(events.len(), 1);
        assert!(!input.speaking());
    }
    Ok(())
}

#[tokio::test]
async fn live_continuation_revokes_provisional_stt_even_after_45_seconds() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let models = Models::new(dir.path());
    let mut input = models.input()?;
    input.feed_with_pause_tolerance("normal");
    input.energy = true;
    input.speech = true;
    input.audio.resize(45 * 32000, 0);
    input.next_prefix = usize::MAX;
    input.checked = true;
    input.silence = 1800 * 16;
    input.provisional = Some(pending_transcript("first", 45000, true));
    let mut events = vec![];
    input.confirm_live_turn(&mut events, true);
    assert!(events.is_empty());
    let frame = [8192i16.to_le_bytes(); 512].concat();
    events.extend(input.process_frames(&frame).await?);
    input.confirm_live_turn(&mut events, false);
    assert!(events.is_empty() && input.provisional.is_none());
    assert!(input.speaking() && input.audio.len() > 45 * 32000);
    assert!(!input.checked);
    input.provisional = Some(pending_transcript("first second", 47000, true));
    input.silence = 1200 * 16;
    input.confirm_live_turn(&mut events, false);
    assert!(events.is_empty());
    input.silence = 1700 * 16;
    input.confirm_live_turn(&mut events, false);
    input.confirm_live_turn(&mut events, false);
    assert!(matches!(&events[..], [FeedEvent::Transcript { raw, .. }] if raw == "first second"));
    assert!(!input.speaking() && input.audio.is_empty());
    Ok(())
}

#[tokio::test]
#[ignore = "requires local model pack and ORT"]
async fn live_monologue_with_pauses_produces_one_transcript() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let models = Models::new(dir.path());
    let mut input = models.input()?;
    input.feed_with_pause_tolerance("normal");
    models.warm(Kind::Turn).await?;
    let wav = std::fs::read("../../tests/fixtures/live_audio/complete_question_ru.wav")?;
    let start = wav.windows(4).position(|w| w == b"data").unwrap() + 8;
    let pcm = &wav[start..];
    let voiced = |b: &[u8]| i16::from_le_bytes([b[0], b[1]]).unsigned_abs() > 350;
    let first = pcm.chunks_exact(2).position(voiced).unwrap() * 2;
    let last = pcm.chunks_exact(2).rposition(voiced).unwrap() * 2 + 2;
    let mut audio = vec![0; 8000];
    while audio.len() < 48 * 32000 {
        audio.extend_from_slice(&pcm[first..last]);
        audio.resize(audio.len() + 900 * 32, 0);
    }
    audio.resize(audio.len() + 3 * 32000, 0);
    let mut durations = Vec::new();
    for frame in audio.chunks(4096) {
        let events = input.feed_detailed(frame).await?;
        for event in events {
            if let FeedEvent::Transcript { audio_ms, .. } = event {
                durations.push(audio_ms);
            }
        }
    }
    assert!(!input.energy_fallback());
    assert_eq!(durations.len(), 1, "{durations:?}");
    assert!(durations[0] > 45000);
    Ok(())
}
