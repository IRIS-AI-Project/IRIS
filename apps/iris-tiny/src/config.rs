use serde::{Deserialize, Serialize};
use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::Storage::FileSystem::{
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};
use windows_sys::Win32::System::Registry::*;

use crate::win::{checked, wide};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "IrisTiny";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Autonomy {
    Off,
    #[default]
    Calm,
    Normal,
    Active,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    pub iris: Option<PathBuf>,
    pub bloom_desktop: bool,
    pub bloom_voice: bool,
    pub bloom_music: bool,
    pub bloom_autonomy: Autonomy,
    pub bloom_adaptation_disabled: bool,
    pub avatar_position: Option<[i32; 2]>,
    pub clock_position: Option<[i32; 2]>,
    pub clock_visible: bool,
    pub calendar_position: Option<[i32; 2]>,
    pub calendar_visible: bool,
    pub memory_position: Option<[i32; 2]>,
    pub memory_visible: bool,
}

pub struct Config {
    pub exe: PathBuf,
    pub settings: Settings,
    pub(crate) settings_path: PathBuf,
    preview_iris: Option<PathBuf>,
}

impl Config {
    pub fn load() -> io::Result<Self> {
        let exe = std::env::current_exe()?;
        let dir = exe
            .parent()
            .ok_or_else(|| io::Error::other("Путь к Iris Tiny"))?;
        let settings_path = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .ok_or_else(|| io::Error::other("Папка LocalAppData недоступна"))?
            .join("IrisTiny")
            .join("settings.json");
        let settings = match std::fs::read(&settings_path) {
            Ok(data) => serde_json::from_slice(&data)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Settings::default(),
            Err(error) => return Err(error),
        };
        let preview_iris = std::fs::read(dir.join("iris-tiny.local.json"))
            .ok()
            .and_then(|data| serde_json::from_slice::<Settings>(&data).ok())
            .and_then(|settings| settings.iris);
        Ok(Self {
            settings_path,
            preview_iris,
            settings,
            exe,
        })
    }

    pub fn save(&self) -> io::Result<()> {
        let dir = self.settings_path.parent().expect("settings directory");
        std::fs::create_dir_all(dir)?;
        let draft = dir.join("settings.tmp");
        std::fs::write(&draft, serde_json::to_vec_pretty(&self.settings)?)?;
        // Settings readers only see complete JSON, including after an interrupted write.
        unsafe {
            checked(MoveFileExW(
                wide(&draft).as_ptr(),
                wide(&self.settings_path).as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            ))
        }
    }

    pub fn iris(&self) -> Option<PathBuf> {
        let target = self
            .settings
            .iris
            .clone()
            .or_else(|| self.preview_iris.clone())
            .unwrap_or_else(|| self.exe.with_file_name("Iris.exe"));
        valid_iris(&target).then_some(target)
    }
}

pub fn valid_iris(path: &Path) -> bool {
    path.is_absolute()
        && path
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("Iris.exe"))
        && path.is_file()
}

pub fn launch_iris(path: &Path) -> io::Result<()> {
    launch_iris_with_args(path, &[])
}

pub fn launch_iris_with_args(path: &Path, args: &[&str]) -> io::Result<()> {
    if !valid_iris(path) {
        return Err(io::Error::new(io::ErrorKind::NotFound, "Выберите Iris.exe"));
    }
    Command::new(path)
        .args(args)
        .current_dir(path.parent().expect("absolute Iris path"))
        .spawn()?;
    Ok(())
}

fn startup_command(exe: &Path) -> OsString {
    let mut command = OsString::from("\"");
    command.push(exe);
    command.push("\" --startup");
    command
}

pub fn has_autostart(exe: &Path) -> bool {
    let mut stored = [0u16; 261];
    let mut bytes = size_of_val(&stored) as u32;
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(RUN_KEY).as_ptr(),
            wide(RUN_NAME).as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            stored.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    let length = stored
        .iter()
        .position(|&value| value == 0)
        .unwrap_or(stored.len());
    result == ERROR_SUCCESS && OsString::from_wide(&stored[..length]) == startup_command(exe)
}

pub fn set_autostart(exe: &Path, enabled: bool) -> io::Result<()> {
    let command = startup_command(exe);
    if enabled && command.encode_wide().count() > 260 {
        return Err(io::Error::other(
            "Путь слишком длинный для автозапуска Windows",
        ));
    }
    unsafe {
        let mut key = std::ptr::null_mut();
        let status = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            wide(RUN_KEY).as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut key,
        );
        if status != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        let value = wide(RUN_NAME);
        let status = if enabled {
            let data = wide(&command);
            RegSetValueExW(
                key,
                value.as_ptr(),
                0,
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * size_of::<u16>()) as u32,
            )
        } else {
            RegDeleteValueW(key, value.as_ptr())
        };
        RegCloseKey(key);
        match status {
            ERROR_SUCCESS | ERROR_FILE_NOT_FOUND if !enabled => Ok(()),
            ERROR_SUCCESS => Ok(()),
            error => Err(io::Error::from_raw_os_error(error as i32)),
        }
    }
}

pub fn startup_requested() -> bool {
    std::env::args_os().nth(1).as_deref() == Some(OsStr::new("--startup"))
}
