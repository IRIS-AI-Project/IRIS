//! One-shot frame deadlines on the existing UI thread. No global clock
//! resolution changes, timer thread or polling when both views are hidden.
use std::{
    io,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::Win32::{Foundation::*, System::Threading::*, UI::WindowsAndMessaging::*};

pub struct FrameClock {
    timer: HANDLE,
    due: Option<Instant>,
    period: Duration,
}
impl FrameClock {
    pub fn new() -> io::Result<Self> {
        let create = |flags| unsafe {
            CreateWaitableTimerExW(
                null(),
                null(),
                flags,
                TIMER_MODIFY_STATE | SYNCHRONIZATION_SYNCHRONIZE,
            )
        };
        let mut timer = create(CREATE_WAITABLE_TIMER_HIGH_RESOLUTION);
        if timer.is_null() {
            timer = create(0)
        }
        if timer.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            timer,
            due: None,
            period: Duration::ZERO,
        })
    }
    pub fn schedule(&mut self, start: Instant, ms: u32) -> io::Result<()> {
        if ms == 0 {
            if self.due.take().is_some() {
                unsafe {
                    CancelWaitableTimer(self.timer);
                }
            }
            return Ok(());
        }
        let period = Duration::from_millis(ms as u64);
        let now = Instant::now();
        // Keep phase across ordinary wake-up jitter, skip missed deadlines.
        let mut due = match self.due {
            Some(deadline) if self.period == period && deadline <= start => deadline + period,
            _ => start + period,
        };
        if due <= now {
            due = now + Duration::from_millis(1)
        }
        self.period = period;
        self.due = Some(due);
        let remaining = -(((due - now).as_nanos() / 100).max(1) as i64);
        if unsafe { SetWaitableTimer(self.timer, &remaining, 0, None, null(), 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    // None means a frame is due. Messages are still dispatched normally.
    pub fn next(&self) -> io::Result<Option<MSG>> {
        let mut msg = MSG::default();
        unsafe {
            if self.due.is_none() {
                if GetMessageW(&mut msg, null_mut(), 0, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                return Ok(Some(msg));
            }
            loop {
                match MsgWaitForMultipleObjectsEx(
                    1,
                    &self.timer,
                    INFINITE,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                ) {
                    WAIT_OBJECT_0 => return Ok(None),
                    WAIT_FAILED => return Err(io::Error::last_os_error()),
                    _ => {
                        if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                            return Ok(Some(msg));
                        }
                    }
                }
            }
        }
    }
}
impl Drop for FrameClock {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.timer);
        }
    }
}
