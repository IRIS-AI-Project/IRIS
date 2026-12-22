//! Local Windows signals. Audio endpoint IDs and user activity are never stored.
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::PROPERTYKEY,
        Media::Audio::{
            DEVICE_STATE, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
            IMMNotificationClient_Impl, MMDeviceEnumerator, eMultimedia, eRender,
        },
        System::Com::{
            CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
        },
    },
    core::{PCWSTR, Result, implement},
};
use windows_sys::Win32::{
    Foundation::HWND,
    System::{
        Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS},
        RemoteDesktop::{
            NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification,
            WTSUnRegisterSessionNotification,
        },
    },
    UI::WindowsAndMessaging::{
        PBT_APMPOWERSTATUSCHANGE, PBT_APMRESUMEAUTOMATIC, WM_POWERBROADCAST, WM_WTSSESSION_CHANGE,
        WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    AudioChanged,
    PowerConnected,
    SessionLocked,
    SessionUnlocked,
}

#[implement(IMMNotificationClient)]
struct AudioNotifications {
    changed: Arc<AtomicBool>,
}

impl IMMNotificationClient_Impl for AudioNotifications_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        Ok(())
    }

    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }

    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }

    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> Result<()> {
        if flow == eRender && role == eMultimedia {
            self.changed.store(true, Ordering::Relaxed);
        }
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

struct AudioRegistration {
    devices: Option<IMMDeviceEnumerator>,
    client: Option<IMMNotificationClient>,
    initialized: bool,
}

impl AudioRegistration {
    fn new(changed: Arc<AtomicBool>) -> Self {
        // The window thread may already have a COM apartment.
        let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        let mut registration = Self {
            devices: None,
            client: None,
            initialized,
        };
        let devices = unsafe {
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        };
        if let Ok(devices) = devices {
            let client: IMMNotificationClient = AudioNotifications { changed }.into();
            if unsafe { devices.RegisterEndpointNotificationCallback(&client) }.is_ok() {
                registration.devices = Some(devices);
                registration.client = Some(client);
            }
        }
        registration
    }
}

impl Drop for AudioRegistration {
    fn drop(&mut self) {
        if let (Some(devices), Some(client)) = (&self.devices, &self.client) {
            let _ = unsafe { devices.UnregisterEndpointNotificationCallback(client) };
        }
        self.client.take();
        self.devices.take();
        if self.initialized {
            unsafe { CoUninitialize() };
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Power {
    ac: Option<bool>,
    low: bool,
}

impl Power {
    fn read(previous: Self) -> Option<Self> {
        let mut status = SYSTEM_POWER_STATUS::default();
        if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
            return None;
        }
        let ac = match status.ACLineStatus {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        };
        let low = if status.BatteryFlag == 255 || status.BatteryFlag & 128 != 0 {
            false
        } else if ac == Some(true) {
            false
        } else if status.BatteryLifePercent <= 100 {
            // Separate thresholds avoid repeated reactions near the boundary.
            status.BatteryLifePercent <= if previous.low { 25 } else { 20 }
        } else {
            status.BatteryFlag & 2 != 0
        };
        Some(Self { ac, low })
    }
}

pub struct Environment {
    hwnd: HWND,
    session_registered: bool,
    _audio: AudioRegistration,
    audio_changed: Arc<AtomicBool>,
    power: Power,
    next_power_check: Instant,
}

impl Environment {
    /// Create and drop on the window thread.
    pub fn new(hwnd: HWND) -> Self {
        let audio_changed = Arc::new(AtomicBool::new(false));
        Self {
            hwnd,
            session_registered: unsafe {
                WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) != 0
            },
            _audio: AudioRegistration::new(audio_changed.clone()),
            audio_changed,
            power: Power::read(Power::default()).unwrap_or_default(),
            next_power_check: Instant::now() + Duration::from_secs(30),
        }
    }

    pub fn battery_low(&self) -> bool {
        self.power.low
    }

    fn update_power(&mut self) -> Option<Event> {
        let previous = self.power;
        self.power = Power::read(previous)?;
        (previous.ac == Some(false) && self.power.ac == Some(true)).then_some(Event::PowerConnected)
    }

    pub fn handle_message(&mut self, msg: u32, wparam: usize) -> Option<Event> {
        match (msg, wparam as u32) {
            (WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK) => Some(Event::SessionLocked),
            (WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK) => Some(Event::SessionUnlocked),
            (WM_POWERBROADCAST, PBT_APMPOWERSTATUSCHANGE | PBT_APMRESUMEAUTOMATIC) => {
                self.update_power()
            }
            _ => None,
        }
    }

    /// Call from the existing behavior tick. The audio callback only sets a flag.
    pub fn poll(&mut self, now: Instant) -> [Option<Event>; 2] {
        let audio = self
            .audio_changed
            .swap(false, Ordering::Relaxed)
            .then_some(Event::AudioChanged);
        let mut power = None;
        // Some devices do not broadcast battery percentage changes.
        if now >= self.next_power_check {
            self.next_power_check = now + Duration::from_secs(30);
            power = self.update_power();
        }
        [audio, power]
    }

    pub fn detach_session(&mut self) {
        if self.session_registered {
            unsafe { WTSUnRegisterSessionNotification(self.hwnd) };
            self.session_registered = false;
        }
    }
}

impl Drop for Environment {
    fn drop(&mut self) {
        self.detach_session();
    }
}
