//! Native Windows WASAPI audio capture & playback with device hotplug, resampling,
//! lock-free ring buffers, instantaneous barge-in flush, and a `VirtualAudio` test backend.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AudioDeviceInfo {
    pub device_id: String,
    pub label: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AudioDevices {
    pub inputs: Vec<AudioDeviceInfo>,
    pub outputs: Vec<AudioDeviceInfo>,
    pub native: bool,
}

/// Linear streaming mono resampler (zero allocation per frame).
pub struct LinearResampler {
    src_rate: f64,
    dst_rate: f64,
    phase: f64,
    prev: f32,
    has_prev: bool,
}

impl LinearResampler {
    pub fn new(src_rate: u32, dst_rate: u32) -> Self {
        Self {
            src_rate: src_rate.max(1) as f64,
            dst_rate: dst_rate.max(1) as f64,
            phase: 0.0,
            prev: 0.0,
            has_prev: false,
        }
    }

    pub fn set_rates(&mut self, src_rate: u32, dst_rate: u32) {
        if self.src_rate != src_rate.max(1) as f64 || self.dst_rate != dst_rate.max(1) as f64 {
            self.src_rate = src_rate.max(1) as f64;
            self.dst_rate = dst_rate.max(1) as f64;
            self.phase = 0.0;
            self.has_prev = false;
        }
    }

    pub fn process_f32(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if input.is_empty() {
            return;
        }
        if (self.src_rate - self.dst_rate).abs() < 1e-3 {
            out.extend_from_slice(input);
            self.prev = *input.last().unwrap();
            self.has_prev = true;
            return;
        }
        let step = self.src_rate / self.dst_rate;
        let mut pos = self.phase;
        while pos < input.len() as f64 {
            let idx = pos.floor() as isize;
            let frac = (pos - idx as f64) as f32;
            let s0 = if idx < 0 {
                if self.has_prev { self.prev } else { input[0] }
            } else {
                input[idx as usize]
            };
            let s1 = if (idx + 1) as usize >= input.len() {
                *input.last().unwrap()
            } else if idx + 1 < 0 {
                self.prev
            } else {
                input[(idx + 1) as usize]
            };
            out.push(s0 + (s1 - s0) * frac);
            pos += step;
        }
        self.phase = pos - input.len() as f64;
        self.prev = *input.last().unwrap();
        self.has_prev = true;
    }

    pub fn process_f32_to_i16(&mut self, input: &[f32], out: &mut Vec<i16>) {
        if input.is_empty() {
            return;
        }
        if (self.src_rate - self.dst_rate).abs() < 1e-3 {
            for &s in input {
                out.push((s.clamp(-1.0, 1.0) * 32767.0) as i16);
            }
            self.prev = *input.last().unwrap();
            self.has_prev = true;
            return;
        }
        let step = self.src_rate / self.dst_rate;
        let mut pos = self.phase;
        while pos < input.len() as f64 {
            let idx = pos.floor() as isize;
            let frac = (pos - idx as f64) as f32;
            let s0 = if idx < 0 {
                if self.has_prev { self.prev } else { input[0] }
            } else {
                input[idx as usize]
            };
            let s1 = if (idx + 1) as usize >= input.len() {
                *input.last().unwrap()
            } else if idx + 1 < 0 {
                self.prev
            } else {
                input[(idx + 1) as usize]
            };
            let v = s0 + (s1 - s0) * frac;
            out.push((v.clamp(-1.0, 1.0) * 32767.0) as i16);
            pos += step;
        }
        self.phase = pos - input.len() as f64;
        self.prev = *input.last().unwrap();
        self.has_prev = true;
    }
}

/// Stateful streaming PCM16 normalizer converting arbitrary WebSocket input
/// (`8_000..=96_000` Hz, mono or interleaved stereo `pcm_s16le`) into canonical
/// 16 kHz mono `pcm_s16le` while preserving fractional phase across frame boundaries.
pub struct StreamingPcm16Normalizer {
    src_rate: u32,
    channels: u16,
    passthrough: bool,
    lowpass: bool,
    lp_prev1: f32,
    lp_prev2: f32,
    resampler: LinearResampler,
    mono_f32: Vec<f32>,
    out_i16: Vec<i16>,
}

impl StreamingPcm16Normalizer {
    pub fn new(src_rate: u32, channels: u16) -> anyhow::Result<Self> {
        anyhow::ensure!(
            (8_000..=96_000).contains(&src_rate),
            "PCM source sample rate must be between 8000 and 96000 Hz (got {src_rate})"
        );
        anyhow::ensure!(
            matches!(channels, 1 | 2),
            "PCM channel count must be 1 or 2 (got {channels})"
        );
        Ok(Self {
            src_rate,
            channels,
            passthrough: src_rate == 16_000 && channels == 1,
            lowpass: src_rate >= 32_000,
            lp_prev1: 0.0,
            lp_prev2: 0.0,
            resampler: LinearResampler::new(src_rate, 16_000),
            mono_f32: Vec::new(),
            out_i16: Vec::new(),
        })
    }

    pub fn source_sample_rate(&self) -> u32 {
        self.src_rate
    }

    pub fn channels(&self) -> u16 {
        self.channels
    }

    pub fn resampled(&self) -> bool {
        self.src_rate != 16_000
    }

    pub fn feed(&mut self, pcm16: &[u8]) -> anyhow::Result<Vec<u8>> {
        anyhow::ensure!(pcm16.len() % 2 == 0, "PCM16 frame has an odd byte length");
        let frame_bytes = 2 * usize::from(self.channels);
        anyhow::ensure!(
            pcm16.len() % frame_bytes == 0,
            "PCM16 frame is not aligned to {frame_bytes}-byte frames"
        );
        if pcm16.is_empty() {
            return Ok(Vec::new());
        }
        if self.passthrough {
            return Ok(pcm16.to_vec());
        }

        let frames = pcm16.len() / frame_bytes;
        self.mono_f32.clear();
        self.mono_f32.reserve(frames);
        for chunk in pcm16.chunks_exact(frame_bytes) {
            let s = if self.channels == 1 {
                i16::from_le_bytes([chunk[0], chunk[1]]) as f32 / 32768.0
            } else {
                let l = i16::from_le_bytes([chunk[0], chunk[1]]) as f32 / 32768.0;
                let r = i16::from_le_bytes([chunk[2], chunk[3]]) as f32 / 32768.0;
                0.5 * (l + r)
            };
            if self.lowpass {
                // Lightweight stateful 3-tap anti-aliasing FIR [0.25, 0.5, 0.25]
                let filtered = 0.25 * self.lp_prev2 + 0.5 * self.lp_prev1 + 0.25 * s;
                self.lp_prev2 = self.lp_prev1;
                self.lp_prev1 = s;
                self.mono_f32.push(filtered);
            } else {
                self.mono_f32.push(s);
            }
        }

        self.out_i16.clear();
        self.resampler
            .process_f32_to_i16(&self.mono_f32, &mut self.out_i16);
        let mut out = Vec::with_capacity(self.out_i16.len() * 2);
        for s in &self.out_i16 {
            out.extend_from_slice(&s.to_le_bytes());
        }
        Ok(out)
    }
}

/// Bounded ring buffer for PCM16 chunks exchanged between capture/playback threads and Tokio.
pub struct PcmRing {
    buf: Vec<i16>,
    head: usize,
    tail: usize,
    len: usize,
}

impl PcmRing {
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            buf: vec![0; capacity.max(1024)],
            head: 0,
            tail: 0,
            len: 0,
        }
    }

    pub fn push_slice(&mut self, data: &[i16]) {
        let cap = self.buf.len();
        for &s in data {
            self.buf[self.tail] = s;
            self.tail = (self.tail + 1) % cap;
            if self.len == cap {
                self.head = (self.head + 1) % cap;
            } else {
                self.len += 1;
            }
        }
    }

    pub fn pop_into(&mut self, out: &mut [i16]) -> usize {
        let cap = self.buf.len();
        let n = out.len().min(self.len);
        for slot in out.iter_mut().take(n) {
            *slot = self.buf[self.head];
            self.head = (self.head + 1) % cap;
        }
        self.len -= n;
        n
    }

    pub fn clear(&mut self) {
        self.head = 0;
        self.tail = 0;
        self.len = 0;
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

#[derive(Debug, Clone)]
pub struct PlaybackChunk {
    pub epoch: u64,
    pub utterance_id: String,
    pub segment_id: usize,
    pub text: String,
    pub duration_seconds: f64,
    pub pcm_44k: Arc<[u8]>,
}

#[derive(Debug, Clone)]
pub enum AudioEvent {
    PlaybackStarted {
        utterance_id: String,
    },
    SegmentStarted {
        utterance_id: String,
        segment_id: usize,
        text: String,
        duration_seconds: f64,
    },
    PlaybackFinished {
        utterance_id: String,
    },
    PlaybackInterrupted {
        utterance_id: Option<String>,
    },
    DeviceChanged {
        kind: &'static str,
        detail: String,
    },
    DeviceError {
        kind: &'static str,
        message: String,
    },
}

/// Cached voice DSP settings read lock-free / cheaply on each audio frame.
#[derive(Debug, Clone)]
pub struct VoiceDspSettings {
    pub profile: crate::audio_dsp::MicProfile,
    pub echo_mode: String,
    pub interruption_sensitivity: String,
    pub pause_tolerance: String,
}

impl Default for VoiceDspSettings {
    fn default() -> Self {
        Self {
            profile: crate::audio_dsp::MicProfile::Balanced,
            echo_mode: "auto".to_owned(),
            interruption_sensitivity: "balanced".to_owned(),
            pause_tolerance: "natural".to_owned(),
        }
    }
}

/// Snapshot of what the user actually heard before an interruption occurred.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpokenSnapshot {
    pub utterance_id: String,
    pub spoken_text: String,
    pub full_enqueued_text: String,
    pub interrupted_mid_segment: bool,
}

/// Slices `text` at a clean word boundary matching `fraction` (`0.0..=1.0`).
pub(crate) fn slice_spoken_prefix(text: &str, fraction: f64) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() || fraction <= 0.05 {
        return String::new();
    }
    if fraction >= 0.92 {
        return trimmed.to_owned();
    }
    let total_chars = trimmed.chars().count();
    let target_chars = (total_chars as f64 * fraction).ceil() as usize;
    let mut result = String::new();
    let mut acc_chars = 0usize;
    for word in trimmed.split_whitespace() {
        let w_len = word.chars().count();
        if !result.is_empty() && acc_chars + w_len > target_chars {
            break;
        }
        if !result.is_empty() {
            result.push(' ');
            acc_chars += 1;
        }
        result.push_str(word);
        acc_chars += w_len;
        if acc_chars >= target_chars {
            break;
        }
    }
    if result.is_empty() && fraction > 0.12 {
        if let Some(first) = trimmed.split_whitespace().next() {
            return first.to_owned();
        }
    }
    result
}

#[derive(Debug, Default)]
struct PlaybackProgress {
    utterance_id: String,
    enqueued_segments: Vec<String>,
    completed_segments: Vec<String>,
    active_segment: Option<(String, usize, usize)>,
    output_rate: u32,
}

impl PlaybackProgress {
    fn reset(&mut self) {
        self.utterance_id.clear();
        self.enqueued_segments.clear();
        self.completed_segments.clear();
        self.active_segment = None;
    }

    fn record_enqueued(&mut self, utterance_id: &str, text: &str) {
        if self.utterance_id != utterance_id {
            self.reset();
            self.utterance_id = utterance_id.to_owned();
        }
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            self.enqueued_segments.push(trimmed.to_owned());
        }
    }

    fn start_segment(&mut self, utterance_id: &str, text: &str, total_samples: usize, rate: u32) {
        if self.utterance_id != utterance_id {
            self.reset();
            self.utterance_id = utterance_id.to_owned();
        } else if let Some((prev_text, _, _)) = self.active_segment.take() {
            if !prev_text.is_empty() {
                self.completed_segments.push(prev_text);
            }
        }
        if rate > 0 {
            self.output_rate = rate;
        }
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            self.active_segment = Some((trimmed.to_owned(), total_samples.max(1), 0));
        }
    }

    fn add_played(&mut self, count: usize) {
        if let Some((_, total, ref mut rendered)) = self.active_segment {
            *rendered = rendered.saturating_add(count).min(total);
        }
    }

    fn finish(&mut self) {
        if let Some((text, _, _)) = self.active_segment.take() {
            if !text.is_empty() {
                self.completed_segments.push(text);
            }
        }
    }

    fn take_snapshot(&mut self) -> Option<SpokenSnapshot> {
        if self.utterance_id.is_empty()
            || (self.enqueued_segments.is_empty() && self.active_segment.is_none())
        {
            self.reset();
            return None;
        }
        let mut spoken_parts = self.completed_segments.clone();
        let mut interrupted_mid = false;
        if let Some((ref seg_text, total, rendered)) = self.active_segment {
            // Account for ~80 ms of hardware render latency so words still in the
            // audio driver buffer are not treated as already heard.
            let latency_samples = (self.output_rate.max(16_000) as usize * 80) / 1000;
            let heard_samples = rendered.saturating_sub(latency_samples);
            let fraction = (heard_samples as f64 / total.max(1) as f64).clamp(0.0, 1.0);
            if fraction < 0.92 {
                interrupted_mid = true;
            }
            let prefix = slice_spoken_prefix(seg_text, fraction);
            if !prefix.is_empty() {
                spoken_parts.push(prefix);
            }
        }
        let snapshot = SpokenSnapshot {
            utterance_id: self.utterance_id.clone(),
            spoken_text: spoken_parts.join(" "),
            full_enqueued_text: self.enqueued_segments.join(" "),
            interrupted_mid_segment: interrupted_mid,
        };
        self.reset();
        Some(snapshot)
    }
}

/// Shared lock-free / lightweight coordination state for native and virtual audio engines.
pub struct AudioShared {
    pub playback_epoch: AtomicU64,
    pub volume_bits: AtomicU32,
    last_volume_bits: AtomicU32,
    // Odd epochs are muted. A complete off/on cycle invalidates old packets.
    capture_epoch: AtomicU64,
    pub capture_changed: tokio::sync::Notify,
    pub speaking: AtomicBool,
    pub speech_energy_bits: AtomicU32,
    pub device_generation: AtomicU64,
    pub input_device: Mutex<String>,
    pub output_device: Mutex<String>,
    pub mic_profile: Mutex<String>,
    pub dsp_settings: Mutex<VoiceDspSettings>,
    pub playback_queue: Mutex<VecDeque<PlaybackChunk>>,
    playback_progress: Mutex<PlaybackProgress>,
    pub echo_ref_16k: Mutex<PcmRing>,
    pub events: broadcast::Sender<AudioEvent>,
    playback_waker: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl AudioShared {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            playback_epoch: AtomicU64::new(1),
            volume_bits: AtomicU32::new(1.0f32.to_bits()),
            last_volume_bits: AtomicU32::new(1.0f32.to_bits()),
            capture_epoch: AtomicU64::new(0),
            capture_changed: tokio::sync::Notify::new(),
            speaking: AtomicBool::new(false),
            speech_energy_bits: AtomicU32::new(0.0f32.to_bits()),
            device_generation: AtomicU64::new(0),
            input_device: Mutex::new(String::new()),
            output_device: Mutex::new(String::new()),
            mic_profile: Mutex::new("balanced".to_owned()),
            dsp_settings: Mutex::new(VoiceDspSettings::default()),
            playback_queue: Mutex::new(VecDeque::with_capacity(32)),
            playback_progress: Mutex::new(PlaybackProgress::default()),
            echo_ref_16k: Mutex::new(PcmRing::with_capacity(16_000 * 2)),
            events: broadcast::channel(64).0,
            playback_waker: Mutex::new(None),
        })
    }

    pub fn dsp_settings(&self) -> VoiceDspSettings {
        self.dsp_settings
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn set_playback_waker(&self, waker: Option<Arc<dyn Fn() + Send + Sync>>) {
        if let Ok(mut slot) = self.playback_waker.lock() {
            *slot = waker;
        }
    }

    fn wake_playback(&self) {
        if let Ok(slot) = self.playback_waker.lock() {
            if let Some(ref waker) = *slot {
                waker();
            }
        }
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume_bits.load(Ordering::Relaxed)).clamp(0.0, 1.5)
    }

    pub fn set_volume(&self, volume: f32) {
        let volume = volume.clamp(0.0, 1.5);
        if volume > 0.001 {
            self.last_volume_bits.store(volume.to_bits(), Ordering::Release);
        }
        self.volume_bits.store(volume.to_bits(), Ordering::Release);
    }

    pub fn sound_muted(&self) -> bool {
        self.volume() <= 0.001
    }

    pub fn restored_volume(&self) -> f32 {
        f32::from_bits(self.last_volume_bits.load(Ordering::Acquire))
    }

    pub fn speech_energy(&self) -> f32 {
        f32::from_bits(self.speech_energy_bits.load(Ordering::Relaxed))
    }

    pub fn set_muted(&self, muted: bool) -> bool {
        let changed = self.capture_epoch.fetch_update(Ordering::AcqRel, Ordering::Acquire, |epoch| {
            ((epoch & 1 != 0) != muted).then(|| epoch.wrapping_add(1))
        }).is_ok();
        if changed {
            self.capture_changed.notify_one();
        }
        changed
    }

    pub fn capture_session(&self) -> Option<u64> {
        let epoch = self.capture_epoch.load(Ordering::Acquire);
        (epoch & 1 == 0).then_some(epoch)
    }

    pub fn is_muted(&self) -> bool {
        self.capture_session().is_none()
    }

    pub fn is_speaking(&self) -> bool {
        self.speaking.load(Ordering::Acquire)
    }

    pub fn current_epoch(&self) -> u64 {
        self.playback_epoch.load(Ordering::Acquire)
    }

    pub fn has_pending_playback(&self) -> bool {
        self.is_speaking()
            || self
                .playback_queue
                .lock()
                .ok()
                .is_some_and(|q| !q.is_empty())
    }

    pub fn on_render_segment_started(
        &self,
        utterance_id: &str,
        text: &str,
        total_output_samples: usize,
        output_rate: u32,
    ) {
        if let Ok(mut progress) = self.playback_progress.lock() {
            progress.start_segment(utterance_id, text, total_output_samples, output_rate);
        }
    }

    pub fn on_render_samples_played(&self, count: usize) {
        if count > 0 {
            if let Ok(mut progress) = self.playback_progress.lock() {
                progress.add_played(count);
            }
        }
    }

    pub fn on_render_playback_finished(&self) {
        if let Ok(mut progress) = self.playback_progress.lock() {
            progress.finish();
        }
    }

    /// Immediately invalidates any queued or in-flight playback audio (barge-in stop)
    /// and returns a snapshot of what the user actually heard so Iris can adapt silently.
    pub fn interrupt_playback_with_snapshot(
        &self,
        utterance_id: Option<String>,
    ) -> Option<SpokenSnapshot> {
        self.interrupt_and_capture(utterance_id).1
    }

    /// The epoch and snapshot must describe the same interruption. A new
    /// turn may already be queued when the async cancellation task runs.
    pub(crate) fn interrupt_and_capture(
        &self,
        utterance_id: Option<String>,
    ) -> (u64, Option<SpokenSnapshot>) {
        let mut queue = self.playback_queue.lock().unwrap_or_else(|e| e.into_inner());
        let was_active = self.speaking.swap(false, Ordering::AcqRel) || !queue.is_empty();
        let next = self.playback_epoch.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        let queued_id = queue.front().map(|chunk| chunk.utterance_id.clone());
        queue.clear();
        let snapshot = self.playback_progress.lock().ok().and_then(|mut progress| {
            if was_active {
                progress.take_snapshot()
            } else {
                progress.reset();
                None
            }
        });
        self.speech_energy_bits.store(0.0f32.to_bits(), Ordering::Release);
        if let Ok(mut echo) = self.echo_ref_16k.lock() {
            echo.clear();
        }
        if was_active {
            let utterance_id = snapshot.as_ref().map(|s| s.utterance_id.clone())
                .or(queued_id).or(utterance_id);
            let _ = self.events.send(AudioEvent::PlaybackInterrupted { utterance_id });
        }
        (next, snapshot)
    }

    /// Immediately invalidates any queued or in-flight playback audio (barge-in stop).
    pub fn interrupt_playback(&self, utterance_id: Option<String>) -> u64 {
        self.interrupt_and_capture(utterance_id).0
    }

    pub fn enqueue_playback(&self, utterance_id: String, pcm_44k: Arc<[u8]>, epoch: u64) -> bool {
        let duration_seconds = pcm_44k.len() as f64 / (44_100.0 * 2.0);
        self.enqueue_playback_segment(
            utterance_id,
            0,
            String::new(),
            duration_seconds,
            pcm_44k,
            epoch,
        )
    }

    pub fn enqueue_playback_segment(
        &self,
        utterance_id: String,
        segment_id: usize,
        text: String,
        duration_seconds: f64,
        pcm_44k: Arc<[u8]>,
        epoch: u64,
    ) -> bool {
        if let Ok(mut queue) = self.playback_queue.lock() {
            // Check while holding the same lock used by interruption.
            if epoch != self.playback_epoch.load(Ordering::Acquire) {
                return false;
            }
            // Bound queue to ~30s of 44.1 kHz PCM16 (~2.6 MB) to prevent unbounded growth.
            while queue.len() > 64 {
                queue.pop_front();
            }
            queue.push_back(PlaybackChunk {
                epoch,
                utterance_id: utterance_id.clone(),
                segment_id,
                text: text.clone(),
                duration_seconds,
                pcm_44k,
            });
            if let Ok(mut progress) = self.playback_progress.lock() {
                progress.record_enqueued(&utterance_id, &text);
            }
            drop(queue);
            self.wake_playback();
            return true;
        }
        false
    }

    pub fn read_echo_ref(&self, out: &mut [i16]) -> usize {
        if let Ok(mut echo) = self.echo_ref_16k.lock() {
            echo.pop_into(out)
        } else {
            0
        }
    }

    pub fn push_echo_ref(&self, samples_16k: &[i16]) {
        if let Ok(mut echo) = self.echo_ref_16k.lock() {
            echo.push_slice(samples_16k);
        }
    }
}

/// In-memory virtual audio transport for deterministic offline tests (no real mic/speakers).
#[derive(Clone)]
pub struct VirtualAudio {
    pub shared: Arc<AudioShared>,
    pub rendered: Arc<Mutex<Vec<i16>>>,
}

impl VirtualAudio {
    pub fn new() -> Self {
        Self {
            shared: AudioShared::new(),
            rendered: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Drains queued 44.1 kHz playback chunks matching the current epoch into `rendered`.
    pub fn drain_playback(&self) -> usize {
        let mut drained = 0usize;
        let epoch = self.shared.current_epoch();
        let volume = self.shared.volume();
        let mut resampler = LinearResampler::new(44_100, 16_000);
        let mut tmp_f32 = Vec::new();
        let mut tmp_16k = Vec::new();
        let mut out = self.rendered.lock().unwrap();
        while let Some(chunk) = self.shared.playback_queue.lock().unwrap().pop_front() {
            if chunk.epoch != epoch {
                continue;
            }
            let _ = self.shared.events.send(AudioEvent::PlaybackStarted {
                utterance_id: chunk.utterance_id.clone(),
            });
            if !chunk.text.is_empty() {
                let _ = self.shared.events.send(AudioEvent::SegmentStarted {
                    utterance_id: chunk.utterance_id.clone(),
                    segment_id: chunk.segment_id,
                    text: chunk.text,
                    duration_seconds: chunk.duration_seconds,
                });
            }
            tmp_f32.clear();
            tmp_16k.clear();
            for pair in chunk.pcm_44k.chunks_exact(2) {
                let s = (i16::from_le_bytes([pair[0], pair[1]]) as f32 / 32768.0 * volume)
                    .clamp(-1.0, 1.0);
                out.push((s * 32767.0) as i16);
                tmp_f32.push(s);
                drained += 1;
            }
            resampler.process_f32_to_i16(&tmp_f32, &mut tmp_16k);
            self.shared.push_echo_ref(&tmp_16k);
            let _ = self.shared.events.send(AudioEvent::PlaybackFinished {
                utterance_id: chunk.utterance_id,
            });
        }
        drained
    }
}

#[cfg(windows)]
mod wasapi_impl {
    use super::*;
    use std::time::{Duration, Instant};
    use tokio::sync::mpsc::error::TrySendError;
    use tokio::sync::mpsc::Sender as AsyncSender;
    use windows::core::{GUID, PCWSTR};
    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
    use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{
        AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
        AUDCLNT_STREAMOPTIONS_RAW, AudioCategory_Communications, AudioClientProperties,
        DEVICE_STATE_ACTIVE, EDataFlow, ERole, IAudioCaptureClient, IAudioClient, IAudioClient2,
        IAudioRenderClient, IMMDevice, IMMDeviceEnumerator,
        MMDeviceEnumerator, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eCapture, eCommunications,
        eConsole, eMultimedia, eRender,
    };
    use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
        CoUninitialize, STGM_READ,
    };
    use windows::Win32::System::Threading::{
        CreateEventW, SetEvent, WaitForMultipleObjects,
    };

    struct ComGuard;
    impl ComGuard {
        fn init() -> Option<Self> {
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if hr.is_ok() || hr.0 == 0x0000_0001 {
                Some(Self)
            } else {
                None
            }
        }
    }
    impl Drop for ComGuard {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }

    struct EventHandle(HANDLE);
    unsafe impl Send for EventHandle {}
    unsafe impl Sync for EventHandle {}
    impl EventHandle {
        fn new(manual_reset: bool) -> Option<Self> {
            let h = unsafe { CreateEventW(None, manual_reset, false, None) }.ok()?;
            Some(Self(h))
        }
        fn signal(&self) {
            unsafe {
                let _ = SetEvent(self.0);
            }
        }
    }
    impl Drop for EventHandle {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    #[derive(Clone, Copy)]
    enum SampleEnc {
        U8,
        I16,
        I24,
        I32,
        F32,
        F64,
    }

    impl SampleEnc {
        fn bytes(self) -> usize {
            match self {
                Self::U8 => 1,
                Self::I16 => 2,
                Self::I24 => 3,
                Self::I32 | Self::F32 => 4,
                Self::F64 => 8,
            }
        }
        unsafe fn read_f32(self, p: *const u8) -> f32 {
            unsafe {
                match self {
                    Self::U8 => (f32::from(*p) - 128.0) / 128.0,
                    Self::I16 => f32::from(p.cast::<i16>().read_unaligned()) / 32768.0,
                    Self::I24 => {
                        let v = i32::from(*p)
                            | (i32::from(*p.add(1)) << 8)
                            | (i32::from(*p.add(2)) << 16);
                        ((v << 8) >> 8) as f32 / 8_388_608.0
                    }
                    Self::I32 => p.cast::<i32>().read_unaligned() as f32 / 2_147_483_648.0,
                    Self::F32 => p.cast::<f32>().read_unaligned(),
                    Self::F64 => p.cast::<f64>().read_unaligned() as f32,
                }
            }
        }
        unsafe fn write_f32(self, p: *mut u8, sample: f32) {
            let v = if sample.is_finite() {
                sample.clamp(-1.0, 1.0)
            } else {
                0.0
            };
            unsafe {
                match self {
                    Self::U8 => *p = ((v * 127.0) + 128.0) as u8,
                    Self::I16 => p.cast::<i16>().write_unaligned((v * 32767.0) as i16),
                    Self::I24 => {
                        let i = (v * 8_388_607.0) as i32;
                        *p = (i & 0xFF) as u8;
                        *p.add(1) = ((i >> 8) & 0xFF) as u8;
                        *p.add(2) = ((i >> 16) & 0xFF) as u8;
                    }
                    Self::I32 => p.cast::<i32>().write_unaligned((v * 2_147_483_647.0) as i32),
                    Self::F32 => p.cast::<f32>().write_unaligned(v),
                    Self::F64 => p.cast::<f64>().write_unaligned(v as f64),
                }
            }
        }
    }

    struct WaveFmt {
        rate: u32,
        channels: usize,
        stride: usize,
        enc: SampleEnc,
    }

    impl WaveFmt {
        unsafe fn from_ptr(ptr: *const WAVEFORMATEX) -> Option<Self> {
            let w = unsafe { ptr.as_ref()? };
            let mut tag = w.wFormatTag;
            if tag == 0xFFFE {
                if w.cbSize < 22 {
                    return None;
                }
                let ext = unsafe { ptr.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned() };
                const PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
                const FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
                tag = match ext.SubFormat {
                    PCM => 1,
                    FLOAT => 3,
                    _ => return None,
                };
            }
            let enc = match (tag, w.wBitsPerSample) {
                (1, 8) => SampleEnc::U8,
                (1, 16) => SampleEnc::I16,
                (1, 24) => SampleEnc::I24,
                (1, 32) => SampleEnc::I32,
                (3, 32) => SampleEnc::F32,
                (3, 64) => SampleEnc::F64,
                _ => return None,
            };
            let channels = usize::from(w.nChannels);
            let stride = usize::from(w.nBlockAlign);
            let rate = w.nSamplesPerSec;
            if channels == 0 || stride < channels * enc.bytes() || rate == 0 {
                return None;
            }
            Some(Self {
                rate,
                channels,
                stride,
                enc,
            })
        }
    }

    fn device_id(device: &IMMDevice) -> Option<String> {
        unsafe {
            let pw = device.GetId().ok()?;
            let s = pw.to_string().ok();
            CoTaskMemFree(Some(pw.0.cast()));
            s
        }
    }

    fn device_label(device: &IMMDevice, fallback: &str) -> String {
        unsafe {
            let Ok(store) = device.OpenPropertyStore(STGM_READ) else {
                return fallback.to_owned();
            };
            let Ok(prop) = store.GetValue(&PKEY_Device_FriendlyName) else {
                return fallback.to_owned();
            };
            let Ok(pw) = PropVariantToStringAlloc(&prop) else {
                return fallback.to_owned();
            };
            let s = pw.to_string().ok().filter(|v| !v.trim().is_empty());
            CoTaskMemFree(Some(pw.0.cast()));
            s.unwrap_or_else(|| fallback.to_owned())
        }
    }

    fn list_flow(
        enumerator: &IMMDeviceEnumerator,
        flow: EDataFlow,
        role: ERole,
        fallback: &str,
    ) -> Vec<AudioDeviceInfo> {
        let mut out = Vec::new();
        let default_id = unsafe { enumerator.GetDefaultAudioEndpoint(flow, role) }
            .ok()
            .and_then(|d| device_id(&d));
        let Ok(col) = (unsafe { enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) }) else {
            return out;
        };
        let count = unsafe { col.GetCount() }.unwrap_or(0);
        for i in 0..count {
            let Ok(dev) = (unsafe { col.Item(i) }) else {
                continue;
            };
            let Some(id) = device_id(&dev) else {
                continue;
            };
            let label = device_label(&dev, &format!("{fallback} {}", i + 1));
            let is_default = default_id.as_deref() == Some(id.as_str());
            out.push(AudioDeviceInfo {
                device_id: id,
                label,
                is_default,
            });
        }
        out
    }

    pub fn enumerate_devices() -> AudioDevices {
        let Some(_com) = ComGuard::init() else {
            return AudioDevices {
                inputs: vec![],
                outputs: vec![],
                native: false,
            };
        };
        let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
            (unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) })
        else {
            return AudioDevices {
                inputs: vec![],
                outputs: vec![],
                native: false,
            };
        };
        AudioDevices {
            inputs: list_flow(&enumerator, eCapture, eCommunications, "Микрофон"),
            outputs: list_flow(&enumerator, eRender, eMultimedia, "Устройство вывода"),
            native: true,
        }
    }

    fn open_endpoint(
        enumerator: &IMMDeviceEnumerator,
        flow: EDataFlow,
        role: ERole,
        wanted_id: &str,
    ) -> Option<(IMMDevice, String)> {
        let wanted = wanted_id.trim();
        if !wanted.is_empty() {
            let wide: Vec<u16> = wanted.encode_utf16().chain(Some(0)).collect();
            if let Ok(dev) = unsafe { enumerator.GetDevice(PCWSTR(wide.as_ptr())) } {
                let id = device_id(&dev).unwrap_or_else(|| wanted.to_owned());
                return Some((dev, id));
            }
            // Fallback: match active endpoint by case-insensitive friendly label.
            let wanted_lc = wanted.to_lowercase();
            if let Ok(col) = unsafe { enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) } {
                let count = unsafe { col.GetCount() }.unwrap_or(0);
                for i in 0..count {
                    if let Ok(dev) = unsafe { col.Item(i) } {
                        let label = device_label(&dev, "");
                        if !label.is_empty() && label.to_lowercase() == wanted_lc {
                            let id = device_id(&dev).unwrap_or_else(|| wanted.to_owned());
                            return Some((dev, id));
                        }
                    }
                }
            }
        }
        let dev = unsafe { enumerator.GetDefaultAudioEndpoint(flow, role) }
            .or_else(|_| unsafe { enumerator.GetDefaultAudioEndpoint(flow, eConsole) })
            .ok()?;
        let id = device_id(&dev)?;
        Some((dev, id))
    }

    pub struct WasapiHandle {
        shared: Arc<AudioShared>,
        stop: Arc<AtomicBool>,
        stop_event: Arc<EventHandle>,
        capture_reload_event: Arc<EventHandle>,
        playback_reload_event: Arc<EventHandle>,
        capture_thread: Option<std::thread::JoinHandle<()>>,
        playback_thread: Option<std::thread::JoinHandle<()>>,
    }

    impl WasapiHandle {
        pub fn reload_capture(&self) {
            self.capture_reload_event.signal();
        }

        pub fn reload_playback(&self) {
            self.playback_reload_event.signal();
        }

        pub fn reload_devices(&self) {
            self.capture_reload_event.signal();
            self.playback_reload_event.signal();
        }

        pub fn stop(mut self) {
            self.shared.set_playback_waker(None);
            self.stop.store(true, Ordering::Release);
            self.stop_event.signal();
            if let Some(t) = self.capture_thread.take() {
                let _ = t.join();
            }
            if let Some(t) = self.playback_thread.take() {
                let _ = t.join();
            }
        }
    }

    impl Drop for WasapiHandle {
        fn drop(&mut self) {
            self.shared.set_playback_waker(None);
            self.stop.store(true, Ordering::Release);
            self.stop_event.signal();
            if let Some(t) = self.capture_thread.take() {
                let _ = t.join();
            }
            if let Some(t) = self.playback_thread.take() {
                let _ = t.join();
            }
        }
    }

    /// Spawns event-driven WASAPI capture and playback threads.
    /// Zero busy-polling: threads sleep on `WaitForMultipleObjects` between audio buffers,
    /// and playback suspends `IAudioClient::Stop()` when idle.
    pub fn start_wasapi(
        shared: Arc<AudioShared>,
        mic_tx: AsyncSender<(u64, Vec<i16>)>,
    ) -> Option<WasapiHandle> {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_event = Arc::new(EventHandle::new(true)?);
        let capture_reload_event = Arc::new(EventHandle::new(false)?);
        let playback_reload_event = Arc::new(EventHandle::new(false)?);
        let playback_wake = Arc::new(EventHandle::new(false)?);

        let waker_ev = playback_wake.clone();
        shared.set_playback_waker(Some(Arc::new(move || waker_ev.signal())));

        let cap_stop = stop.clone();
        let cap_stop_ev = stop_event.clone();
        let cap_reload_ev = capture_reload_event.clone();
        let cap_shared = shared.clone();
        let capture_thread = std::thread::Builder::new()
            .name("iris-wasapi-cap".into())
            .spawn(move || {
                run_capture(cap_shared, mic_tx, cap_stop, cap_stop_ev, cap_reload_ev);
            })
            .ok()?;

        let play_stop = stop.clone();
        let play_stop_ev = stop_event.clone();
        let play_reload_ev = playback_reload_event.clone();
        let play_shared = shared.clone();
        let playback_thread = std::thread::Builder::new()
            .name("iris-wasapi-play".into())
            .spawn(move || {
                run_playback(
                    play_shared,
                    play_stop,
                    play_stop_ev,
                    play_reload_ev,
                    playback_wake,
                );
            })
            .ok()?;

        Some(WasapiHandle {
            shared,
            stop,
            stop_event,
            capture_reload_event,
            playback_reload_event,
            capture_thread: Some(capture_thread),
            playback_thread: Some(playback_thread),
        })
    }

    fn run_capture(
        shared: Arc<AudioShared>,
        mic_tx: AsyncSender<(u64, Vec<i16>)>,
        stop: Arc<AtomicBool>,
        stop_event: Arc<EventHandle>,
        reload_event: Arc<EventHandle>,
    ) {
        let Some(_com) = ComGuard::init() else {
            let _ = shared.events.send(AudioEvent::DeviceError {
                kind: "input",
                message: "COM unavailable for WASAPI capture".into(),
            });
            return;
        };
        let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
            (unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) })
        else {
            return;
        };
        let Some(data_event) = EventHandle::new(false) else {
            return;
        };
        let mut backoff = Duration::from_millis(150);
        let mut mono_f32 = Vec::with_capacity(4096);
        let mut out_16k = Vec::with_capacity(2048);

        while !stop.load(Ordering::Acquire) {
            let Some(session) = shared.capture_session() else {
                // Release the WASAPI client entirely, including the Windows mic indicator.
                unsafe { let _ = WaitForMultipleObjects(&[stop_event.0, reload_event.0], false, 1000); }
                continue;
            };
            let wanted = shared
                .input_device
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            let profile = shared
                .mic_profile
                .lock()
                .map(|g| g.clone())
                .unwrap_or_else(|_| "balanced".into());
            let Some((device, active_id)) =
                open_endpoint(&enumerator, eCapture, eCommunications, &wanted)
            else {
                let _ = shared.events.send(AudioEvent::DeviceError {
                    kind: "input",
                    message: "No audio input device available".into(),
                });
                let wait = [stop_event.0];
                unsafe {
                    let _ = WaitForMultipleObjects(&wait, false, backoff.as_millis() as u32);
                }
                backoff = (backoff * 2).min(Duration::from_secs(2));
                continue;
            };
            let ok = (|| -> Result<(), String> {
                let try_init_capture = |use_raw: bool, buffer_hns: i64| -> Result<(IAudioClient, WaveFmt), String> {
                    let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
                        .map_err(|e| format!("WASAPI capture Activate failed: {e}"))?;
                    if use_raw {
                        if let Ok(client2) = windows::core::Interface::cast::<IAudioClient2>(&client) {
                            let props = AudioClientProperties {
                                cbSize: std::mem::size_of::<AudioClientProperties>() as u32,
                                bIsOffload: false.into(),
                                eCategory: AudioCategory_Communications,
                                Options: AUDCLNT_STREAMOPTIONS_RAW,
                            };
                            unsafe {
                                let _ = client2.SetClientProperties(&props);
                            }
                        }
                    } else if let Ok(client2) = windows::core::Interface::cast::<IAudioClient2>(&client) {
                        let props = AudioClientProperties {
                            cbSize: std::mem::size_of::<AudioClientProperties>() as u32,
                            bIsOffload: false.into(),
                            eCategory: AudioCategory_Communications,
                            Options: Default::default(),
                        };
                        unsafe {
                            let _ = client2.SetClientProperties(&props);
                        }
                    }
                    let wave = unsafe { client.GetMixFormat() }
                        .map_err(|e| format!("WASAPI capture GetMixFormat failed: {e}"))?;
                    let fmt = unsafe { WaveFmt::from_ptr(wave) };
                    let init_res = match fmt {
                        Some(_) => unsafe {
                            client.Initialize(
                                AUDCLNT_SHAREMODE_SHARED,
                                AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                                buffer_hns,
                                0,
                                wave,
                                None,
                            )
                        },
                        None => {
                            unsafe { CoTaskMemFree(Some(wave.cast())) };
                            return Err("WASAPI capture mix format unsupported".into());
                        }
                    };
                    unsafe { CoTaskMemFree(Some(wave.cast())) };
                    init_res.map_err(|e| format!("WASAPI capture Initialize(raw={use_raw}, buf={buffer_hns}) failed: {e}"))?;
                    Ok((client, fmt.unwrap()))
                };

                let want_raw = profile == "headset";
                let (client, fmt) = try_init_capture(want_raw, 400_000)
                    .or_else(|_| try_init_capture(want_raw, 0))
                    .or_else(|err| {
                        if want_raw {
                            try_init_capture(false, 400_000).or_else(|_| try_init_capture(false, 0))
                        } else {
                            Err(err)
                        }
                    })?;
                unsafe { client.SetEventHandle(data_event.0) }
                    .map_err(|e| format!("WASAPI capture SetEventHandle failed: {e}"))?;
                let capture: IAudioCaptureClient = unsafe { client.GetService() }
                    .map_err(|e| format!("WASAPI capture GetService failed: {e}"))?;
                if shared.capture_session() != Some(session) {
                    return Ok(());
                }
                unsafe { client.Start() }
                    .map_err(|e| format!("WASAPI capture Start failed: {e}"))?;
                let mut resampler = LinearResampler::new(fmt.rate, 16_000);
                backoff = Duration::from_millis(150);
                let _ = shared.events.send(AudioEvent::DeviceChanged {
                    kind: "input",
                    detail: active_id.clone(),
                });

                let handles = [stop_event.0, reload_event.0, data_event.0];
                let mut last_default_check = Instant::now();
                while !stop.load(Ordering::Acquire) {
                    let res = unsafe { WaitForMultipleObjects(&handles, false, 1500) };
                    if res == WAIT_OBJECT_0 {
                        break;
                    }
                    if res.0 == WAIT_OBJECT_0.0 + 1 {
                        // Explicit device change requested.
                        break;
                    }
                    // Periodically verify system default when using default endpoint.
                    if wanted.is_empty() && last_default_check.elapsed() > Duration::from_secs(2) {
                        last_default_check = Instant::now();
                        if let Some((_, cur)) =
                            open_endpoint(&enumerator, eCapture, eCommunications, "")
                        {
                            if cur != active_id {
                                break;
                            }
                        }
                    }
                    if shared.capture_session() != Some(session) {
                        break;
                    }
                    while shared.capture_session() == Some(session) {
                        let next = match unsafe { capture.GetNextPacketSize() } {
                            Ok(n) => n,
                            Err(e) => return Err(format!("WASAPI capture GetNextPacketSize failed: {e}")),
                        };
                        if next == 0 {
                            break;
                        }
                        let mut ptr = std::ptr::null_mut();
                        let mut frames = 0u32;
                        let mut flags = 0u32;
                        if let Err(e) = unsafe { capture.GetBuffer(&mut ptr, &mut frames, &mut flags, None, None) }
                        {
                            return Err(format!("WASAPI capture GetBuffer failed: {e}"));
                        }
                        mono_f32.clear();
                        let silent =
                            (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || ptr.is_null();
                        if silent {
                            mono_f32.resize(frames as usize, 0.0);
                        } else {
                            mono_f32.reserve(frames as usize);
                            for f in 0..frames as usize {
                                let base = unsafe { ptr.add(f * fmt.stride) };
                                let mut sum = 0.0f32;
                                for ch in 0..fmt.channels {
                                    sum += unsafe { fmt.enc.read_f32(base.add(ch * fmt.enc.bytes())) };
                                }
                                mono_f32.push(sum / fmt.channels as f32);
                            }
                        }
                        let _ = unsafe { capture.ReleaseBuffer(frames) };
                        out_16k.clear();
                        resampler.process_f32_to_i16(&mono_f32, &mut out_16k);
                        if !out_16k.is_empty() {
                            match mic_tx.try_send((session, out_16k.clone())) {
                                Ok(()) | Err(TrySendError::Full(_)) => {}
                                Err(TrySendError::Closed(_)) => {
                                    let _ = unsafe { client.Stop() };
                                    return Ok(());
                                }
                            }
                        }
                    }
                }
                let _ = unsafe { client.Stop() };
                Ok(())
            })();
            if let Err(err_msg) = ok && !stop.load(Ordering::Acquire) {
                let _ = shared.events.send(AudioEvent::DeviceError {
                    kind: "input",
                    message: err_msg,
                });
                let wait = [stop_event.0];
                unsafe {
                    let _ = WaitForMultipleObjects(&wait, false, backoff.as_millis() as u32);
                }
                backoff = (backoff * 2).min(Duration::from_secs(2));
            }
        }
    }

    fn run_playback(
        shared: Arc<AudioShared>,
        stop: Arc<AtomicBool>,
        stop_event: Arc<EventHandle>,
        reload_event: Arc<EventHandle>,
        playback_wake: Arc<EventHandle>,
    ) {
        let Some(_com) = ComGuard::init() else {
            return;
        };
        let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
            (unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) })
        else {
            return;
        };
        let Some(data_event) = EventHandle::new(false) else {
            return;
        };
        let mut backoff = Duration::from_millis(150);

        while !stop.load(Ordering::Acquire) {
            let wanted = shared
                .output_device
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            let Some((device, active_id)) =
                open_endpoint(&enumerator, eRender, eMultimedia, &wanted)
            else {
                let wait = [stop_event.0];
                unsafe {
                    let _ = WaitForMultipleObjects(&wait, false, backoff.as_millis() as u32);
                }
                backoff = (backoff * 2).min(Duration::from_secs(2));
                continue;
            };
            let _ = unsafe { device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) };
            let ok = (|| -> Result<(), String> {
                let try_init_render = |buffer_hns: i64| -> Result<(IAudioClient, WaveFmt), String> {
                    let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
                        .map_err(|e| format!("WASAPI render Activate failed: {e}"))?;
                    let wave = unsafe { client.GetMixFormat() }
                        .map_err(|e| format!("WASAPI render GetMixFormat failed: {e}"))?;
                    let fmt = unsafe { WaveFmt::from_ptr(wave) };
                    let init_res = match fmt {
                        Some(_) => unsafe {
                            client.Initialize(
                                AUDCLNT_SHAREMODE_SHARED,
                                AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                                buffer_hns,
                                0,
                                wave,
                                None,
                            )
                        },
                        None => {
                            unsafe { CoTaskMemFree(Some(wave.cast())) };
                            return Err("WASAPI render mix format unsupported".into());
                        }
                    };
                    unsafe { CoTaskMemFree(Some(wave.cast())) };
                    init_res.map_err(|e| format!("WASAPI render Initialize(buf={buffer_hns}) failed: {e}"))?;
                    Ok((client, fmt.unwrap()))
                };
                let (client, fmt) = try_init_render(400_000).or_else(|_| try_init_render(0))?;
                unsafe { client.SetEventHandle(data_event.0) }
                    .map_err(|e| format!("WASAPI render SetEventHandle failed: {e}"))?;
                let buffer_frames = unsafe { client.GetBufferSize() }
                    .map_err(|e| format!("WASAPI render GetBufferSize failed: {e}"))? as usize;
                let render: IAudioRenderClient = unsafe { client.GetService() }
                    .map_err(|e| format!("WASAPI render GetService failed: {e}"))?;
                unsafe { client.Start() }
                    .map_err(|e| format!("WASAPI render Start failed: {e}"))?;
                let mut resampler = LinearResampler::new(44_100, fmt.rate);
                let mut pending_out: VecDeque<f32> = VecDeque::with_capacity(fmt.rate as usize);
                let mut segment_markers: VecDeque<(usize, String, usize, String, f64, usize)> =
                    VecDeque::with_capacity(16);
                let mut current_utterance: Option<String> = None;
                let mut current_epoch = shared.current_epoch();
                let mut echo_resampler = LinearResampler::new(fmt.rate, 16_000);
                let mut tmp_f32 = Vec::with_capacity(4096);
                let mut tmp_rendered = Vec::with_capacity(4096);
                let mut tmp_16k = Vec::with_capacity(2048);
                let mut tmp_out = Vec::with_capacity(4096);
                let mut gain_smooth = shared.volume();
                let mut silent_since: Option<Instant> = None;
                let mut suspended = false;
                backoff = Duration::from_millis(150);

                let _ = shared.events.send(AudioEvent::DeviceChanged {
                    kind: "output",
                    detail: active_id.clone(),
                });
                let active_handles = [stop_event.0, reload_event.0, data_event.0];
                let idle_handles = [stop_event.0, reload_event.0, playback_wake.0];
                let mut last_default_check = Instant::now();

                while !stop.load(Ordering::Acquire) {
                    let res = if suspended {
                        unsafe { WaitForMultipleObjects(&idle_handles, false, 5000) }
                    } else {
                        unsafe { WaitForMultipleObjects(&active_handles, false, 1000) }
                    };
                    if res == WAIT_OBJECT_0 || res.0 == WAIT_OBJECT_0.0 + 1 {
                        break;
                    }
                    if suspended {
                        if res.0 == WAIT_OBJECT_0.0 + 2 {
                            let _ = unsafe { client.Start() };
                            suspended = false;
                            silent_since = None;
                        } else if wanted.is_empty() && last_default_check.elapsed() > Duration::from_secs(2) {
                            last_default_check = Instant::now();
                            if let Some((_, cur)) =
                                open_endpoint(&enumerator, eRender, eMultimedia, "")
                            {
                                if cur != active_id {
                                    break;
                                }
                            }
                            continue;
                        } else {
                            continue;
                        }
                    }
                    if wanted.is_empty() && last_default_check.elapsed() > Duration::from_secs(2) {
                        last_default_check = Instant::now();
                        if let Some((_, cur)) =
                            open_endpoint(&enumerator, eRender, eMultimedia, "")
                        {
                            if cur != active_id {
                                break;
                            }
                        }
                    }

                    let epoch = shared.current_epoch();
                    if epoch != current_epoch {
                        // Instant barge-in flush: drop buffered samples and reset hardware render queue.
                        pending_out.clear();
                        segment_markers.clear();
                        current_utterance = None;
                        current_epoch = epoch;
                        silent_since = None;
                        shared.speaking.store(false, Ordering::Release);
                        shared
                            .speech_energy_bits
                            .store(0.0f32.to_bits(), Ordering::Release);
                        let _ = unsafe { client.Stop() };
                        let _ = unsafe { client.Reset() };
                        let _ = unsafe { client.Start() };
                        continue;
                    }

                    let padding = match unsafe { client.GetCurrentPadding() } {
                        Ok(p) => p as usize,
                        Err(e) => return Err(format!("WASAPI render GetCurrentPadding failed: {e}")),
                    };
                    let avail = buffer_frames.saturating_sub(padding);
                    if avail == 0 {
                        continue;
                    }

                    // Pull more queued 44.1 kHz TTS segments if needed.
                    while pending_out.len() < avail {
                        let next_chunk = shared.playback_queue.lock().ok().and_then(|mut q| {
                            // An interruption may have queued a new epoch since the
                            // snapshot above. Leave it for the next render pass.
                            if shared.current_epoch() == epoch {
                                q.pop_front()
                            } else {
                                None
                            }
                        });
                        let Some(chunk) = next_chunk else {
                            break;
                        };
                        if chunk.epoch != epoch {
                            continue;
                        }
                        if current_utterance.as_deref() != Some(chunk.utterance_id.as_str()) {
                            current_utterance = Some(chunk.utterance_id.clone());
                            shared.speaking.store(true, Ordering::Release);
                            let _ = shared.events.send(AudioEvent::PlaybackStarted {
                                utterance_id: chunk.utterance_id.clone(),
                            });
                        }
                        let marker_offset = pending_out.len();
                        tmp_f32.clear();
                        tmp_out.clear();
                        for pair in chunk.pcm_44k.chunks_exact(2) {
                            tmp_f32.push(i16::from_le_bytes([pair[0], pair[1]]) as f32 / 32768.0);
                        }
                        resampler.process_f32(&tmp_f32, &mut tmp_out);
                        if !chunk.text.is_empty() {
                            segment_markers.push_back((
                                marker_offset,
                                chunk.utterance_id.clone(),
                                chunk.segment_id,
                                chunk.text,
                                chunk.duration_seconds,
                                tmp_out.len(),
                            ));
                        }
                        pending_out.extend(tmp_out.iter().copied());
                    }

                    let ptr = match unsafe { render.GetBuffer(avail as u32) } {
                        Ok(p) => p,
                        Err(e) => return Err(format!("WASAPI render GetBuffer failed: {e}")),
                    };
                    let target_gain = shared.volume();
                    if target_gain <= 0.001 {
                        gain_smooth = 0.0;
                    }
                    let mut energy_sq = 0.0f32;
                    let mut had_audio = false;
                    let mut rendered_count = 0usize;
                    tmp_rendered.clear();
                    tmp_rendered.reserve(avail);
                    for f in 0..avail {
                        let sample = if let Some(s) = pending_out.pop_front() {
                            while let Some((offset, _, _, _, _, _)) = segment_markers.front() {
                                if *offset == 0 {
                                    if let Some((_, utt_id, seg_id, text, dur, total_samples)) =
                                        segment_markers.pop_front()
                                    {
                                        shared.on_render_segment_started(
                                            &utt_id,
                                            &text,
                                            total_samples,
                                            fmt.rate,
                                        );
                                        let _ = shared.events.send(AudioEvent::SegmentStarted {
                                            utterance_id: utt_id,
                                            segment_id: seg_id,
                                            text,
                                            duration_seconds: dur,
                                        });
                                    }
                                } else {
                                    break;
                                }
                            }
                            for marker in &mut segment_markers {
                                marker.0 = marker.0.saturating_sub(1);
                            }
                            had_audio = true;
                            rendered_count += 1;
                            gain_smooth += (target_gain - gain_smooth) * 0.01;
                            let out = (s * gain_smooth).clamp(-1.0, 1.0);
                            energy_sq += out * out;
                            out
                        } else {
                            0.0
                        };
                        tmp_rendered.push(sample);
                        let base = unsafe { ptr.add(f * fmt.stride) };
                        for ch in 0..fmt.channels {
                            unsafe { fmt.enc.write_f32(base.add(ch * fmt.enc.bytes()), sample) };
                        }
                    }
                    let _ = unsafe {
                        render.ReleaseBuffer(
                            avail as u32,
                            if had_audio { 0 } else { AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 },
                        )
                    };
                    if had_audio {
                        silent_since = None;
                        shared.on_render_samples_played(rendered_count);
                        // Align echo reference strictly to the rendered buffer leaving the speakers.
                        tmp_16k.clear();
                        echo_resampler.process_f32_to_i16(&tmp_rendered, &mut tmp_16k);
                        shared.push_echo_ref(&tmp_16k);
                        let rms = (energy_sq / avail as f32).sqrt();
                        shared
                            .speech_energy_bits
                            .store(rms.to_bits(), Ordering::Release);
                    } else {
                        let since = *silent_since.get_or_insert_with(Instant::now);
                        let queue_empty = shared.playback_queue.lock().ok().is_some_and(|q| q.is_empty());
                        if queue_empty && since.elapsed() >= Duration::from_millis(220) {
                            if let Some(utt) = current_utterance.take() {
                                shared.on_render_playback_finished();
                                shared.speaking.store(false, Ordering::Release);
                                shared
                                    .speech_energy_bits
                                    .store(0.0f32.to_bits(), Ordering::Release);
                                let _ = shared.events.send(AudioEvent::PlaybackFinished {
                                    utterance_id: utt,
                                });
                            }
                        }
                        if since.elapsed() >= Duration::from_millis(1500) && queue_empty {
                            let _ = unsafe { client.Stop() };
                            suspended = true;
                        }
                    }
                }
                let _ = unsafe { client.Stop() };
                Ok(())
            })();
            if let Err(err_msg) = ok && !stop.load(Ordering::Acquire) {
                let _ = shared.events.send(AudioEvent::DeviceError {
                    kind: "output",
                    message: err_msg,
                });
                let wait = [stop_event.0];
                unsafe {
                    let _ = WaitForMultipleObjects(&wait, false, backoff.as_millis() as u32);
                }
                backoff = (backoff * 2).min(Duration::from_secs(2));
            }
        }
    }
}

#[cfg(windows)]
pub use wasapi_impl::{WasapiHandle, enumerate_devices, start_wasapi};

#[cfg(not(windows))]
pub fn enumerate_devices() -> AudioDevices {
    AudioDevices::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampler_converts_44100_to_16000_length() {
        let mut r = LinearResampler::new(44_100, 16_000);
        let input: Vec<f32> = (0..44_100).map(|i| (i as f32 * 0.05).sin()).collect();
        let mut out = Vec::new();
        r.process_f32_to_i16(&input, &mut out);
        assert!((out.len() as i32 - 16_000).abs() <= 2);
    }

    #[test]
    fn streaming_normalizer_passthrough_and_resampling() {
        // 16 kHz mono passthrough
        let mut n16 = StreamingPcm16Normalizer::new(16_000, 1).unwrap();
        assert!(!n16.resampled());
        let raw_16: Vec<u8> = (0..320i16).flat_map(|i| i.to_le_bytes()).collect();
        assert_eq!(n16.feed(&raw_16).unwrap(), raw_16);

        // Odd byte length rejected
        assert!(n16.feed(&[0u8; 3]).is_err());

        // 48 kHz mono -> 16 kHz across 20 ms split chunks (960 samples = 1920 bytes)
        let mut n48 = StreamingPcm16Normalizer::new(48_000, 1).unwrap();
        assert!(n48.resampled());
        let freq = 440.0f32;
        let samples_48: Vec<i16> = (0..48_000)
            .map(|i| ((2.0 * std::f32::consts::PI * freq * i as f32 / 48_000.0).sin() * 16_000.0) as i16)
            .collect();
        let bytes_48: Vec<u8> = samples_48.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut out_48 = Vec::new();
        for chunk in bytes_48.chunks(1920) {
            out_48.extend_from_slice(&n48.feed(chunk).unwrap());
        }
        let out_samples_48: Vec<i16> = out_48
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        assert!((out_samples_48.len() as i32 - 16_000).abs() <= 4);
        // Zero-crossing count for 440 Hz over 1 s should be ~880.
        let zc = out_samples_48
            .windows(2)
            .filter(|w| (w[0] < 0 && w[1] >= 0) || (w[0] >= 0 && w[1] < 0))
            .count();
        assert!((zc as i32 - 880).abs() <= 10, "unexpected zero crossings: {zc}");

        // 44.1 kHz stereo -> 16 kHz mono
        let mut n44 = StreamingPcm16Normalizer::new(44_100, 2).unwrap();
        let bytes_44: Vec<u8> = (0..44_100)
            .flat_map(|i| {
                let s = ((i as f32 * 0.05).sin() * 12_000.0) as i16;
                let b = s.to_le_bytes();
                [b[0], b[1], b[0], b[1]]
            })
            .collect();
        let mut out_44 = Vec::new();
        for chunk in bytes_44.chunks(4000) {
            out_44.extend_from_slice(&n44.feed(chunk).unwrap());
        }
        let out_len_44 = out_44.len() / 2;
        assert!((out_len_44 as i32 - 16_000).abs() <= 8);
    }

    #[test]
    fn virtual_audio_barge_in_drops_stale_chunks() {
        let v = VirtualAudio::new();
        let e1 = v.shared.current_epoch();
        let pcm: Arc<[u8]> = vec![10u8; 2048].into();
        assert!(v.shared.enqueue_playback("utt-1".into(), pcm.clone(), e1));
        let e2 = v.shared.interrupt_playback(Some("utt-1".into()));
        assert!(e2 > e1);
        assert!(!v.shared.enqueue_playback("utt-1".into(), pcm.clone(), e1));
        assert!(v.shared.enqueue_playback("utt-2".into(), pcm, e2));
        let drained = v.drain_playback();
        assert_eq!(drained, 1024);
    }

    #[test]
    fn only_a_real_interruption_notifies_the_playing_utterance_once() {
        let shared = AudioShared::new();
        let mut events = shared.events.subscribe();
        let epoch = shared.interrupt_playback(None);
        assert!(events.try_recv().is_err());
        assert!(shared.enqueue_playback("current".into(), vec![0, 0].into(), epoch));
        let (stopped, _) = shared.interrupt_and_capture(Some("older".into()));
        assert!(matches!(events.try_recv(), Ok(AudioEvent::PlaybackInterrupted {
            utterance_id: Some(id)
        }) if id == "current"));
        assert_ne!(shared.interrupt_playback(None), stopped);
        assert!(events.try_recv().is_err());
    }

    #[test]
    fn concurrent_interrupt_cannot_leave_stale_chunks() {
        let shared = AudioShared::new();
        let writer = Arc::clone(&shared);
        let thread = std::thread::spawn(move || {
            let pcm: Arc<[u8]> = vec![0, 0].into();
            for _ in 0..10_000 {
                let epoch = writer.current_epoch();
                writer.enqueue_playback("test".into(), Arc::clone(&pcm), epoch);
            }
        });
        for _ in 0..1_000 {
            shared.interrupt_playback(None);
        }
        thread.join().unwrap();
        let epoch = shared.current_epoch();
        assert!(
            shared
                .playback_queue
                .lock()
                .unwrap()
                .iter()
                .all(|chunk| chunk.epoch == epoch)
        );
    }

    #[test]
    fn virtual_audio_emits_segment_started_with_metadata() {
        let v = VirtualAudio::new();
        let mut rx = v.shared.events.subscribe();
        let epoch = v.shared.current_epoch();
        let pcm: Arc<[u8]> = vec![5u8; 8820].into();
        assert!(v.shared.enqueue_playback_segment(
            "utt-seg".into(),
            2,
            "Привет, мир!".into(),
            0.1,
            pcm,
            epoch,
        ));
        assert_eq!(v.drain_playback(), 4410);
        let mut saw_segment = false;
        while let Ok(ev) = rx.try_recv() {
            if let AudioEvent::SegmentStarted {
                utterance_id,
                segment_id,
                text,
                duration_seconds,
            } = ev
            {
                assert_eq!(utterance_id, "utt-seg");
                assert_eq!(segment_id, 2);
                assert_eq!(text, "Привет, мир!");
                assert!((duration_seconds - 0.1).abs() < 1e-6);
                saw_segment = true;
            }
        }
        assert!(saw_segment, "expected SegmentStarted event");
    }

    #[test]
    fn slice_spoken_prefix_respects_word_boundaries() {
        let s = "Привет, сейчас расскажу как это работает под капотом.";
        assert_eq!(slice_spoken_prefix(s, 0.0), "");
        assert_eq!(slice_spoken_prefix(s, 0.04), "");
        assert_eq!(slice_spoken_prefix(s, 1.0), s);
        let partial = slice_spoken_prefix(s, 0.35);
        assert!(partial.starts_with("Привет, сейчас"));
        assert!(s.starts_with(&partial));
        assert!(partial.len() < s.len());
    }

    #[test]
    fn interrupt_playback_with_snapshot_captures_partial_and_unheard() {
        let shared = AudioShared::new();
        let epoch = shared.current_epoch();
        let pcm: Arc<[u8]> = vec![0u8; 4410].into();
        assert!(shared.enqueue_playback_segment(
            "utt-42".into(),
            0,
            "Первая часть ответа про систему.".into(),
            1.0,
            pcm.clone(),
            epoch,
        ));
        assert!(shared.enqueue_playback_segment(
            "utt-42".into(),
            1,
            "Вторая часть которую не услышали.".into(),
            1.0,
            pcm,
            epoch,
        ));
        shared.speaking.store(true, Ordering::Release);
        shared.on_render_segment_started(
            "utt-42",
            "Первая часть ответа про систему.",
            48_000,
            48_000,
        );
        // Simulate 580 ms rendered (minus ~80 ms latency -> ~500 ms heard -> ~50% of seg 0).
        shared.on_render_samples_played(27_840);

        let snap = shared
            .interrupt_playback_with_snapshot(None)
            .expect("expected snapshot");
        assert_eq!(snap.utterance_id, "utt-42");
        assert!(snap.interrupted_mid_segment);
        assert!(!snap.spoken_text.is_empty());
        assert!(snap.spoken_text.starts_with("Первая"));
        assert!(snap.full_enqueued_text.contains("Вторая часть"));
        assert!(!shared.has_pending_playback());
    }
}
