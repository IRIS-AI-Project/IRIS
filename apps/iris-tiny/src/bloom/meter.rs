//! Optional endpoint peak only. No capture stream or samples.
use std::time::{Duration, Instant};
use windows::Win32::{
    Media::Audio::{
        Endpoints::IAudioMeterInformation, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture,
        eCommunications,
    },
    System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    },
};
pub struct Meter {
    endpoint: Option<IAudioMeterInformation>,
    refresh: Instant,
    initialized: bool,
}
impl Meter {
    pub fn new() -> Self {
        let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        Self {
            endpoint: None,
            refresh: Instant::now(),
            initialized,
        }
    }
    pub fn peak(&mut self) -> f32 {
        unsafe {
            if Instant::now() >= self.refresh {
                self.refresh = Instant::now() + Duration::from_secs(8);
                self.endpoint = CoCreateInstance::<_, IMMDeviceEnumerator>(
                    &MMDeviceEnumerator,
                    None,
                    CLSCTX_ALL,
                )
                .and_then(|devices| devices.GetDefaultAudioEndpoint(eCapture, eCommunications))
                .and_then(|device| device.Activate(CLSCTX_ALL, None))
                .ok();
            }
            let peak = self
                .endpoint
                .as_ref()
                .and_then(|meter| meter.GetPeakValue().ok())
                .unwrap_or_default();
            ((peak - 0.018) * 3.2).clamp(0., 1.).sqrt()
        }
    }
}
impl Drop for Meter {
    fn drop(&mut self) {
        self.endpoint = None;
        if self.initialized {
            unsafe { CoUninitialize() }
        }
    }
}
