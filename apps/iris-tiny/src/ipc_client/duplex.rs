//! Synchronous handles serialize writes behind the subscription's pending read.
//! Use independent overlapped operations on one authenticated connection.
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::Foundation::{ERROR_IO_PENDING, HANDLE};
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OVERLAPPED, ReadFile, WriteFile};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Threading::CreateEventW;

#[derive(Clone)]
pub(super) struct Duplex {
    file: Arc<File>,
    cancelled: Arc<AtomicBool>,
}

impl Duplex {
    pub(super) fn connect(name: &str) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(FILE_FLAG_OVERLAPPED)
            .open(name)?;
        Ok(Self {
            file: Arc::new(file),
            cancelled: Arc::default(),
        })
    }

    pub(super) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        unsafe {
            CancelIoEx(self.file.as_raw_handle(), null());
        }
    }

    fn transfer(&self, issue: impl FnOnce(HANDLE, *mut OVERLAPPED) -> i32) -> io::Result<usize> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let event = unsafe { CreateEventW(null(), 1, 0, null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        let event = unsafe { OwnedHandle::from_raw_handle(event) };
        let mut op = OVERLAPPED {
            hEvent: event.as_raw_handle(),
            ..Default::default()
        };
        let handle = self.file.as_raw_handle();
        if issue(handle, &mut op) == 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                return Err(err);
            }
        }
        // Shutdown may have raced submission. Even after cancellation, retain
        // the buffer, event and OVERLAPPED until Windows reports completion.
        let mut bytes = 0;
        unsafe {
            if self.cancelled.load(Ordering::Acquire) {
                CancelIoEx(handle, &op);
            }
            if GetOverlappedResult(handle, &op, &mut bytes, 1) == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(bytes as usize)
    }
}

impl Read for Duplex {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.transfer(|h, op| unsafe {
            ReadFile(
                h,
                buf.as_mut_ptr(),
                buf.len().min(u32::MAX as usize) as u32,
                null_mut(),
                op,
            )
        })
    }
}

impl Write for Duplex {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.transfer(|h, op| unsafe {
            WriteFile(
                h,
                buf.as_ptr(),
                buf.len().min(u32::MAX as usize) as u32,
                null_mut(),
                op,
            )
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iris_ipc::pipe::{accept_blocking, create_restricted_pipe_server};
    use std::{sync::mpsc, thread, time::Duration};

    #[test]
    fn idle_subscription_allows_commands_and_cancels_cleanly() {
        let name = format!(r"\\.\pipe\iris-tiny-duplex-{}", std::process::id());
        let server = create_restricted_pipe_server(&name, true).unwrap();
        let mut client = Duplex::connect(&name).unwrap();
        accept_blocking(&server).unwrap();
        let mut server = server.into_file();
        let mut reader = client.clone();
        let (tx, rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            tx.send(()).unwrap();
            assert!(reader.read_exact(&mut [0]).is_err());
            tx.send(()).unwrap();
        });
        let limit = Duration::from_secs(3);
        rx.recv_timeout(limit).unwrap();
        thread::sleep(Duration::from_millis(60));
        let (sent, received) = mpsc::channel();
        let writer = thread::spawn(move || {
            client.write_all(b"mute").unwrap();
            sent.send(client).unwrap();
        });
        let client = received
            .recv_timeout(limit)
            .expect("write blocked behind idle read");
        let mut cmd = [0; 4];
        server.read_exact(&mut cmd).unwrap();
        assert_eq!(&cmd, b"mute");
        client.cancel();
        rx.recv_timeout(limit).expect("subscription did not stop");
        worker.join().unwrap();
        writer.join().unwrap();
    }
}
