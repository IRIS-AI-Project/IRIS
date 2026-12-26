//! Windows Named Pipe server and client helpers with current-user DACL and session check.

/// Builds an SDDL string that grants full access solely to the specified user SID.
pub fn current_user_sddl(user_sid: &str) -> String {
    format!("D:P(A;;GA;;;{user_sid})")
}

#[cfg(windows)]
mod imp {
    use super::current_user_sddl;
    use crate::MAX_FRAME_BYTES;
    use std::ffi::OsStr;
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, RawHandle};
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND,
        ERROR_INSUFFICIENT_BUFFER, ERROR_MORE_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED,
        GetLastError, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
        PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT, WaitNamedPipeW,
    };
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentProcessId, OpenProcessToken,
    };

    fn to_wide(value: &str) -> Vec<u16> {
        OsStr::new(value).encode_wide().chain(Some(0)).collect()
    }

    pub fn current_user_sid_string() -> io::Result<String> {
        unsafe {
            let mut token: HANDLE = null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut needed: u32 = 0;
            let _ = GetTokenInformation(token, TokenUser, null_mut(), 0, &mut needed);
            if GetLastError() != ERROR_INSUFFICIENT_BUFFER || needed == 0 {
                CloseHandle(token);
                return Err(io::Error::last_os_error());
            }
            let mut buf = vec![0u8; needed as usize];
            let ok = GetTokenInformation(
                token,
                TokenUser,
                buf.as_mut_ptr().cast(),
                needed,
                &mut needed,
            );
            CloseHandle(token);
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            let user = &*(buf.as_ptr().cast::<TOKEN_USER>());
            let mut sid_ptr: *mut u16 = null_mut();
            if ConvertSidToStringSidW(user.User.Sid, &mut sid_ptr) == 0 || sid_ptr.is_null() {
                return Err(io::Error::last_os_error());
            }
            let mut len = 0usize;
            while *sid_ptr.add(len) != 0 {
                len += 1;
            }
            let sid = String::from_utf16_lossy(std::slice::from_raw_parts(sid_ptr, len));
            LocalFree(sid_ptr.cast());
            Ok(sid)
        }
    }

    struct SecurityDescriptor(PSECURITY_DESCRIPTOR);
    impl Drop for SecurityDescriptor {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    LocalFree(self.0);
                }
            }
        }
    }

    fn restricted_security_descriptor() -> io::Result<SecurityDescriptor> {
        let sid = current_user_sid_string()?;
        let sddl = to_wide(&current_user_sddl(&sid));
        let mut sd: PSECURITY_DESCRIPTOR = null_mut();
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                null_mut(),
            )
        };
        if ok == 0 || sd.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(SecurityDescriptor(sd))
    }

    pub struct PipeServer {
        handle: HANDLE,
    }

    unsafe impl Send for PipeServer {}

    impl Drop for PipeServer {
        fn drop(&mut self) {
            if !self.handle.is_null() && self.handle != INVALID_HANDLE_VALUE {
                unsafe {
                    let _ = DisconnectNamedPipe(self.handle);
                    CloseHandle(self.handle);
                }
            }
        }
    }

    impl PipeServer {
        pub fn raw_handle(&self) -> RawHandle {
            self.handle as RawHandle
        }

        pub fn into_file(mut self) -> File {
            let h = self.handle;
            self.handle = INVALID_HANDLE_VALUE;
            unsafe { File::from_raw_handle(h as RawHandle) }
        }
    }

    /// Creates a restricted Named Pipe server instance allowing only the current user SID
    /// and rejecting remote network clients.
    pub fn create_restricted_pipe_server(name: &str, first_instance: bool) -> io::Result<PipeServer> {
        let wide_name = to_wide(name);
        let sd = restricted_security_descriptor()?;
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: 0,
        };
        let open_mode = PIPE_ACCESS_DUPLEX
            | if first_instance {
                windows_sys::Win32::Storage::FileSystem::FILE_FLAG_FIRST_PIPE_INSTANCE
            } else {
                0
            };
        let pipe_mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
        let max_buf = (MAX_FRAME_BYTES.min(64 * 1024)) as u32;
        let handle = unsafe {
            CreateNamedPipeW(
                wide_name.as_ptr(),
                open_mode,
                pipe_mode,
                16,
                max_buf,
                max_buf,
                0,
                &sa,
            )
        };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(PipeServer { handle })
    }

    pub fn create_restricted_pipe_server_overlapped(
        name: &str,
        first_instance: bool,
    ) -> io::Result<PipeServer> {
        let wide_name = to_wide(name);
        let sd = restricted_security_descriptor()?;
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: 0,
        };
        let open_mode = PIPE_ACCESS_DUPLEX
            | FILE_FLAG_OVERLAPPED
            | if first_instance {
                windows_sys::Win32::Storage::FileSystem::FILE_FLAG_FIRST_PIPE_INSTANCE
            } else {
                0
            };
        let pipe_mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
        let max_buf = (MAX_FRAME_BYTES.min(64 * 1024)) as u32;
        let handle = unsafe {
            CreateNamedPipeW(
                wide_name.as_ptr(),
                open_mode,
                pipe_mode,
                16,
                max_buf,
                max_buf,
                0,
                &sa,
            )
        };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(PipeServer { handle })
    }

    pub fn accept_blocking(server: &PipeServer) -> io::Result<()> {
        let ok = unsafe { ConnectNamedPipe(server.handle, null_mut()) };
        if ok != 0 {
            return Ok(());
        }
        let err = unsafe { GetLastError() };
        if err == ERROR_PIPE_CONNECTED {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(err as i32))
        }
    }

    /// Verifies that the connected Named Pipe client runs in the same Windows session as the server.
    pub fn verify_client_session(handle: RawHandle) -> io::Result<u32> {
        unsafe {
            let mut client_pid: u32 = 0;
            if GetNamedPipeClientProcessId(handle as HANDLE, &mut client_pid) == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut server_session: u32 = 0;
            let mut client_session: u32 = 0;
            if ProcessIdToSessionId(GetCurrentProcessId(), &mut server_session) == 0 {
                return Err(io::Error::last_os_error());
            }
            if ProcessIdToSessionId(client_pid, &mut client_session) == 0 {
                return Err(io::Error::last_os_error());
            }
            if server_session != client_session {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "IPC client session does not match server session",
                ));
            }
            Ok(client_pid)
        }
    }

    /// Opens a client connection to an existing Iris Core Named Pipe with a short wait.
    pub fn connect_client(name: &str, timeout_ms: u32) -> io::Result<File> {
        let wide_name = to_wide(name);
        loop {
            match OpenOptions::new().read(true).write(true).open(name) {
                Ok(file) => {
                    let _ = file.as_raw_handle();
                    return Ok(file);
                }
                Err(err) => match err.raw_os_error().map(|e| e as u32) {
                    Some(ERROR_PIPE_BUSY) => {
                        let waited = unsafe { WaitNamedPipeW(wide_name.as_ptr(), timeout_ms) };
                        if waited == 0 {
                            return Err(io::Error::last_os_error());
                        }
                    }
                    Some(ERROR_FILE_NOT_FOUND)
                    | Some(ERROR_ACCESS_DENIED)
                    | Some(ERROR_BROKEN_PIPE)
                    | Some(ERROR_MORE_DATA) => return Err(err),
                    _ => return Err(err),
                },
            }
        }
    }

    pub fn disconnect_handle(handle: RawHandle) {
        unsafe {
            let _ = DisconnectNamedPipe(handle as HANDLE);
        }
    }

    pub fn _keep_imports() {
        let _ = (null::<u8>(), null_mut::<u8>());
    }
}

#[cfg(windows)]
pub use imp::{
    PipeServer, accept_blocking, connect_client, create_restricted_pipe_server,
    create_restricted_pipe_server_overlapped, current_user_sid_string, disconnect_handle,
    verify_client_session,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{IpcMessage, IpcRequest, IrisBloomPhase, PROTOCOL_VERSION, read_frame, write_frame};

    #[test]
    fn sddl_restricts_to_single_sid() {
        assert_eq!(
            current_user_sddl("S-1-5-21-100-200-300-1001"),
            "D:P(A;;GA;;;S-1-5-21-100-200-300-1001)"
        );
    }

    #[cfg(windows)]
    #[test]
    fn restricted_named_pipe_roundtrip_and_session_check() {
        let name = format!(r"\\.\pipe\IrisCore.test.{}", std::process::id());
        let sid = current_user_sid_string().unwrap();
        assert!(sid.starts_with("S-1-"));

        let server = create_restricted_pipe_server(&name, true).unwrap();
        let name_client = name.clone();
        let client_thread = std::thread::spawn(move || {
            let mut client = connect_client(&name_client, 2000).unwrap();
            write_frame(
                &mut client,
                &IpcRequest::Hello {
                    protocol_version: PROTOCOL_VERSION,
                    client: "unit-test".into(),
                    pid: std::process::id(),
                },
            )
            .unwrap();
            let reply: IpcMessage = read_frame(&mut client).unwrap();
            match reply {
                IpcMessage::HelloAck { protocol_version, core_generation } => {
                    assert_eq!(protocol_version, PROTOCOL_VERSION);
                    assert_eq!(core_generation, "gen-test");
                }
                other => panic!("unexpected reply: {other:?}"),
            }
            let event: IpcMessage = read_frame(&mut client).unwrap();
            assert!(matches!(event, IpcMessage::StateEvent { phase: IrisBloomPhase::Listening, .. }));
        });

        accept_blocking(&server).unwrap();
        let mut pipe = server.into_file();
        let pid = verify_client_session(std::os::windows::io::AsRawHandle::as_raw_handle(&pipe)).unwrap();
        assert_eq!(pid, std::process::id());

        let hello: IpcRequest = read_frame(&mut pipe).unwrap();
        assert!(matches!(hello, IpcRequest::Hello { protocol_version: 1, .. }));
        write_frame(
            &mut pipe,
            &IpcMessage::HelloAck {
                protocol_version: PROTOCOL_VERSION,
                core_generation: "gen-test".into(),
            },
        )
        .unwrap();
        write_frame(
            &mut pipe,
            &IpcMessage::StateEvent {
                phase: IrisBloomPhase::Listening,
                iris_speaking: false,
                voice_active: true,
                native_voice_active: true,
                muted: false,
                sound_muted: false,
                speech_energy: 0.0,
                user_speaking: false,
                emotion: None,
                generation: 1,
                speech_text: None,
                speech_duration_ms: 0,
                speech_segment_id: 0,
            },
        )
        .unwrap();
        client_thread.join().unwrap();
    }
}
