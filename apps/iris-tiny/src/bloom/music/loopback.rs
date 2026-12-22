//! Shared-mode capture of the default render endpoint. Samples stay in memory.
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::{
    Media::Audio::{
        AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT,
        AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR, AUDCLNT_SHAREMODE_SHARED,
        AUDCLNT_STREAMFLAGS_LOOPBACK, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
        MMDeviceEnumerator, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eMultimedia, eRender,
    },
    System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
        CoUninitialize,
    },
};
use windows::core::GUID;
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

pub(super) struct Sample {
    pub values: [f32; 2],
    pub rate: u32,
    pub start: Instant,
    pub offset: u32,
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

#[derive(Clone, Copy)]
enum Encoding {
    Float32,
    Float64,
    Pcm16,
    Pcm24,
    Pcm32,
    Pcm8,
}

impl Encoding {
    fn bytes(self) -> usize {
        match self {
            Self::Pcm8 => 1,
            Self::Pcm16 => 2,
            Self::Pcm24 => 3,
            Self::Float32 | Self::Pcm32 => 4,
            Self::Float64 => 8,
        }
    }

    unsafe fn read(self, data: *const u8) -> f32 {
        unsafe {
            match self {
                Self::Pcm8 => (f32::from(*data) - 128.0) / 128.0,
                Self::Pcm16 => f32::from(data.cast::<i16>().read_unaligned()) / 32768.0,
                Self::Pcm24 => {
                    let value = i32::from(*data)
                        | (i32::from(*data.add(1)) << 8)
                        | (i32::from(*data.add(2)) << 16);
                    ((value << 8) >> 8) as f32 / 8388608.0
                }
                Self::Pcm32 => data.cast::<i32>().read_unaligned() as f32 / 2147483648.0,
                Self::Float32 => data.cast::<f32>().read_unaligned(),
                Self::Float64 => data.cast::<f64>().read_unaligned() as f32,
            }
        }
    }
}

struct Format {
    rate: u32,
    channels: usize,
    stride: usize,
    encoding: Encoding,
}

impl Format {
    unsafe fn from_wave(pointer: *const WAVEFORMATEX) -> Option<Self> {
        let wave = unsafe { pointer.as_ref()? };
        let mut tag = wave.wFormatTag;
        if tag == 0xfffe {
            if wave.cbSize < 22 {
                return None;
            }
            let extended = unsafe { pointer.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned() };
            const PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
            const FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
            tag = match extended.SubFormat {
                PCM => 1,
                FLOAT => 3,
                _ => return None,
            };
        }
        let encoding = match (tag, wave.wBitsPerSample) {
            (1, 8) => Encoding::Pcm8,
            (1, 16) => Encoding::Pcm16,
            (1, 24) => Encoding::Pcm24,
            (1, 32) => Encoding::Pcm32,
            (3, 32) => Encoding::Float32,
            (3, 64) => Encoding::Float64,
            _ => return None,
        };
        let channels = usize::from(wave.nChannels);
        let stride = usize::from(wave.nBlockAlign);
        let rate = wave.nSamplesPerSec;
        if channels == 0 || stride < channels * encoding.bytes() || rate == 0 {
            return None;
        }
        Some(Self {
            rate,
            channels,
            stride,
            encoding,
        })
    }

    unsafe fn read_frame(&self, data: *const u8) -> [f32; 2] {
        let read = |channel| {
            let value = unsafe {
                self.encoding
                    .read(data.add(channel * self.encoding.bytes()))
            };
            if value.is_finite() {
                value.clamp(-1., 1.)
            } else {
                0.
            }
        };
        if self.channels == 1 {
            return [read(0); 2];
        }
        // Keep left and right separate through band analysis so stereo
        // effects and instruments out of phase survive the loopback mix.
        let mut sides = [0.; 2];
        for channel in 0..self.channels {
            sides[channel % 2] += read(channel);
        }
        [
            sides[0] / self.channels.div_ceil(2) as f32,
            sides[1] / (self.channels / 2) as f32,
        ]
    }
}

struct Stream {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    format: Format,
}

impl Stream {
    unsafe fn open(devices: &IMMDeviceEnumerator) -> Option<(Self, String)> {
        unsafe {
            let device = devices.GetDefaultAudioEndpoint(eRender, eMultimedia).ok()?;
            let id = device.GetId().ok()?;
            let name = id.to_string().ok();
            CoTaskMemFree(Some(id.0.cast()));
            let name = name?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).ok()?;
            let wave = client.GetMixFormat().ok()?;
            let format = Format::from_wave(wave);
            let initialized = format.as_ref().map(|_| {
                client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_LOOPBACK,
                    1_000_000,
                    0,
                    wave,
                    None,
                )
            });
            CoTaskMemFree(Some(wave.cast()));
            initialized?.ok()?;
            let capture = client.GetService::<IAudioCaptureClient>().ok()?;
            client.Start().ok()?;
            Some((
                Self {
                    client,
                    capture,
                    format: format?,
                },
                name,
            ))
        }
    }

    unsafe fn drain(
        &self,
        stop: &AtomicBool,
        frequency: u64,
        next_position: &mut Option<u64>,
        consume: &mut impl FnMut(Option<Sample>),
    ) -> windows::core::Result<bool> {
        let mut received = false;
        unsafe {
            while !stop.load(Ordering::Relaxed) && self.capture.GetNextPacketSize()? > 0 {
                let mut data = std::ptr::null_mut();
                let mut frames = 0;
                let mut flags = 0;
                let mut stamp = 0;
                let mut position = 0;
                self.capture.GetBuffer(
                    &mut data,
                    &mut frames,
                    &mut flags,
                    Some(&mut position),
                    Some(&mut stamp),
                )?;
                if frames == 0 {
                    break;
                }
                received = true;
                let rate = self.format.rate;
                let timestamp_error = flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0;
                if flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0
                    && (timestamp_error
                        || next_position.is_none_or(|next| {
                            position < next || position - next > u64::from(rate / 12)
                        }))
                {
                    consume(None);
                }
                *next_position = (!timestamp_error).then_some(position + u64::from(frames));
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null();
                let now = Instant::now();
                // WASAPI expresses the first frame's QPC position in 100 ns units.
                let mut ticks = 0;
                let start = if frequency != 0
                    && stamp != 0
                    && !timestamp_error
                    && QueryPerformanceCounter(&mut ticks) != 0
                {
                    let elapsed = (ticks as u128 * 10_000_000 / frequency as u128) as u64;
                    now - Duration::from_nanos(elapsed.saturating_sub(stamp).min(2_000_000) * 100)
                } else {
                    now - Duration::from_secs_f64(f64::from(frames) / f64::from(rate))
                };
                for frame in 0..frames {
                    let values = if silent {
                        [0.; 2]
                    } else {
                        self.format
                            .read_frame(data.add(frame as usize * self.format.stride))
                    };
                    consume(Some(Sample {
                        values,
                        rate,
                        start,
                        offset: frame,
                    }));
                }
                self.capture.ReleaseBuffer(frames)?;
            }
        }
        Ok(received)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

unsafe fn default_id(devices: &IMMDeviceEnumerator) -> Option<String> {
    unsafe {
        let device = devices.GetDefaultAudioEndpoint(eRender, eMultimedia).ok()?;
        let id = device.GetId().ok()?;
        let name = id.to_string().ok();
        CoTaskMemFree(Some(id.0.cast()));
        name
    }
}

fn wait(stop: &AtomicBool, duration: Duration) {
    let until = Instant::now() + duration;
    while !stop.load(Ordering::Relaxed) && Instant::now() < until {
        std::thread::park_timeout(until.saturating_duration_since(Instant::now()));
    }
}

pub(super) fn run(stop: &AtomicBool, mut consume: impl FnMut(Option<Sample>)) {
    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        return;
    }
    let _apartment = Apartment;
    let mut frequency = 0;
    unsafe { QueryPerformanceFrequency(&mut frequency) };
    while !stop.load(Ordering::Relaxed) {
        let devices = unsafe {
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        };
        if let Ok(devices) = devices {
            if let Some((stream, id)) = unsafe { Stream::open(&devices) } {
                consume(None);
                let mut check_device = Instant::now();
                let mut last_packet = Instant::now();
                let mut inactive = false;
                let mut next_position = None;
                while !stop.load(Ordering::Relaxed) {
                    let now = Instant::now();
                    if now >= check_device {
                        if unsafe { default_id(&devices) }.as_ref() != Some(&id) {
                            break;
                        }
                        check_device = now + Duration::from_secs(1);
                    }
                    match unsafe {
                        stream.drain(
                            stop,
                            frequency.max(0) as u64,
                            &mut next_position,
                            &mut consume,
                        )
                    } {
                        Ok(true) => {
                            last_packet = now;
                            inactive = false;
                        }
                        Ok(false) => {
                            if !inactive
                                && now.duration_since(last_packet) > Duration::from_millis(650)
                            {
                                consume(None);
                                next_position = None;
                                inactive = true;
                            }
                            wait(stop, Duration::from_millis(if inactive { 32 } else { 10 }));
                        }
                        Err(_) => break,
                    }
                }
                consume(None);
            }
        }
        wait(stop, Duration::from_millis(500));
    }
}
