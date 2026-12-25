use super::Program;
use std::io::Read;
use std::os::windows::{ffi::OsStrExt, fs::MetadataExt, process::CommandExt};
use std::path::{Component, Path, PathBuf, Prefix};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use windows::core::{Interface, GUID, PCWSTR};
use windows::Win32::{
    Storage::FileSystem::{GetDriveTypeW, FILE_ATTRIBUTE_REPARSE_POINT},
    System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ,
    },
    System::WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE},
    UI::{
        Shell::{
            FOLDERID_CommonPrograms, FOLDERID_LocalAppData, FOLDERID_Programs, FOLDERID_System,
            IShellLinkW, SHGetKnownFolderPath, ShellLink, KF_FLAG_DEFAULT,
        },
        WindowsAndMessaging::{MessageBoxW, IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO},
    },
};

fn known_folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        path.map(PathBuf::from)
    }
}

fn local_exe(path: &Path) -> bool {
    if !path.is_absolute()
        || !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return false;
    }
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return false;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return false;
    };
    let drive = [letter as u16, b':' as u16, b'\\' as u16, 0];
    if !matches!(
        unsafe { GetDriveTypeW(PCWSTR(drive.as_ptr())) },
        DRIVE_FIXED | DRIVE_REMOVABLE
    ) {
        return false;
    }
    if parts.next() != Some(Component::RootDir)
        || !parts.all(|part| {
            matches!(part, Component::Normal(name) if !name.to_string_lossy().chars().any(|c|
            c.is_control() || matches!(c, ':' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')))
        })
    {
        return false;
    }
    // Reject redirects before touching the next component. Repeat on launch
    // because a link or its destination may have changed since discovery.
    let mut current = PathBuf::new();
    for part in path.components() {
        current.push(part);
        if matches!(part, Component::Normal(_)) {
            let Ok(meta) = current.symlink_metadata() else {
                return false;
            };
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
                return false;
            }
            if current == path {
                return meta.is_file();
            }
            if !meta.is_dir() {
                return false;
            }
        }
    }
    false
}

// Resolve once, without following shortcut arguments, URLs or document links.
// Never run a .lnk supplied by the UI or execute a shortcut's argument string.
fn executable(link: &Path) -> Option<PathBuf> {
    unsafe {
        let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = shell.cast().ok()?;
        let name: Vec<_> = link.as_os_str().encode_wide().chain([0]).collect();
        file.Load(PCWSTR(name.as_ptr()), STGM_READ).ok()?;
        let mut args = [0; 1024];
        shell.GetArguments(&mut args).ok()?;
        if args[0] != 0 {
            return None;
        }
        let mut path = [0; 4096];
        shell.GetPath(&mut path, std::ptr::null_mut(), 0).ok()?;
        let len = path.iter().position(|v| *v == 0)?;
        let path = PathBuf::from(String::from_utf16(&path[..len]).ok()?);
        local_exe(&path).then_some(path)
    }
}

fn scan(dir: &Path, depth: u8, budget: &mut usize, entries: &mut Vec<Program>) {
    if depth == 0 || *budget == 0 {
        return;
    }
    let Ok(items) = dir.read_dir() else { return };
    for item in items.flatten() {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let Ok(meta) = item.metadata() else { continue };
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            continue;
        }
        let link = item.path();
        if meta.is_dir() {
            scan(&link, depth - 1, budget, entries);
        } else if link
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
        {
            let Some(name) = link.file_stem().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.chars().any(|c| {
                c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            }) {
                continue;
            }
            if let Some(path) = executable(&link) {
                let exe = path
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase();
                let display = name.to_lowercase();
                if ["unins", "uninstall", "удал", "setup", "install"]
                    .iter()
                    .any(|s| exe.starts_with(s) || display.starts_with(s))
                {
                    continue;
                }
                entries.push(Program {
                    name: name.into(),
                    path,
                    key: crate::random_token(),
                });
            }
        }
    }
}

pub(super) fn discover() -> Result<Vec<Program>, String> {
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe {
                CoUninitialize();
            }
        }
    }
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(|e| e.to_string())?;
    }
    let _apartment = Apartment;
    let mut entries = vec![];
    let mut budget = 2048;
    for id in [FOLDERID_Programs, FOLDERID_CommonPrograms] {
        if let Some(dir) = known_folder(&id) {
            scan(&dir, 6, &mut budget, &mut entries);
        }
    }
    if let Some(system) = known_folder(&FOLDERID_System) {
        for (name, exe) in [("Блокнот", "notepad.exe"), ("Калькулятор", "calc.exe")]
        {
            let path = system.join(exe);
            if local_exe(&path) {
                entries.push(Program {
                    name: name.into(),
                    path,
                    key: crate::random_token(),
                });
            }
        }
    }
    entries.sort_by_cached_key(|p| (p.name.to_lowercase(), p.path.clone()));
    entries.dedup_by(|a, b| a.name == b.name && a.path == b.path);
    Ok(entries)
}

pub(super) fn confirm(window: &tauri::Window, prompt: &str, english: bool) -> Result<bool, String> {
    let owner = window.hwnd().map_err(|e| e.to_string())?;
    let text: Vec<_> = prompt.encode_utf16().chain([0]).collect();
    Ok(unsafe {
        MessageBoxW(
            Some(owner),
            PCWSTR(text.as_ptr()),
            if english {
                windows::core::w!("Iris · Programs")
            } else {
                windows::core::w!("Iris · Программы")
            },
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING,
        ) == IDYES
    })
}

pub(super) fn launch(path: &Path) -> Result<(), String> {
    if !local_exe(path) {
        return Err("Программа недоступна. Обновите список.".into());
    }
    Command::new(path)
        .current_dir(path.parent().ok_or("Недопустимый путь")?)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Не удалось запустить программу. {e}"))
}

const MISSING: &str = "WinGet недоступен. Проверьте «Установщик приложений» и псевдоним winget.exe в настройках Windows.";

pub(super) fn winget(args: &[&str], lookup: bool) -> Result<String, String> {
    // Use the Windows App Installer execution alias, never PATH or the working directory.
    let folder = known_folder(&FOLDERID_LocalAppData)
        .ok_or(MISSING)?
        .join(r"Microsoft\WindowsApps");
    let mut process = Command::new(folder.join("winget.exe"));
    process
        .args(args)
        .current_dir(&folder)
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(if lookup {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    let mut child = process.spawn().map_err(|e| format!("{MISSING} {e}"))?;
    let output = child.stdout.take().map(|mut stdout| {
        std::thread::spawn(move || {
            let mut bytes = vec![];
            let _ = stdout.by_ref().take(256 * 1024).read_to_end(&mut bytes);
            bytes
        })
    });
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        // Never interrupt a running installer or uninstaller.
        if lookup && start.elapsed() >= Duration::from_secs(30) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(
                "WinGet не ответил за 30 секунд. Проверьте подключение и повторите поиск.".into(),
            );
        }
        std::thread::sleep(Duration::from_millis(if lookup { 80 } else { 350 }));
    };
    let bytes = output
        .and_then(|thread| thread.join().ok())
        .unwrap_or_default();
    if status.success() {
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    } else {
        let code = status.code().unwrap_or(-1) as u32;
        match code {
            0x8A150014 if lookup => Ok(String::new()),
            0x8A150014 => Err("Пакет с таким ID не найден. Проверьте регистр и источник.".into()),
            0x8A15002B => Err("Обновление не требуется. Возможно, программа уже установлена.".into()),
            _ => Err(format!("WinGet вернул код 0x{code:08X}. Проверьте доступность пакета и условия установки в WinGet.")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_relative_network_and_non_executables() {
        for path in [
            "cmd.exe",
            r"\\server\share\tool.exe",
            r"C:\tool.cmd",
            r"C:\tool.lnk",
        ] {
            assert!(!local_exe(Path::new(path)));
        }
    }
    #[test]
    fn local_catalog_exposes_keys_not_paths() {
        let entries = discover().unwrap();
        assert!(!entries.is_empty());
        for entry in entries {
            assert!(local_exe(&entry.path));
            assert_eq!(entry.key.len(), 64);
            assert!(serde_json::to_value(entry).unwrap().get("path").is_none());
        }
    }
}
