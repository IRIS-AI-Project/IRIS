//! Windows programs are managed only from the main local WebView. The chat,
//! named pipe and command line may request navigation. Launching requires a
//! catalog key and the native confirmation dialog in the main window.
use crate::DesktopState;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, Window};

#[cfg(windows)]
#[path = "programs_windows.rs"]
mod platform;

#[derive(Clone, Serialize)]
pub(crate) struct Program {
    key: String,
    name: String,
    #[serde(skip)]
    path: PathBuf,
}

pub(crate) struct Programs {
    request: Mutex<Option<String>>,
    catalog: Mutex<Vec<Program>>,
    operation: Mutex<()>,
}

impl Programs {
    pub fn new() -> Self {
        Self {
            request: Mutex::new(std::env::args().any(|a| a == "--programs").then(String::new)),
            catalog: Mutex::default(),
            operation: Mutex::default(),
        }
    }
}

pub(crate) fn open(app: &AppHandle) {
    open_query(app, "");
}

pub(crate) fn open_query(app: &AppHandle, query: &str) {
    if app.state::<DesktopState>().runtime().safe_mode {
        return;
    }
    if let Ok(mut pending) = app.state::<Programs>().request.lock() {
        *pending = Some(query.chars().take(80).collect());
    }
    crate::show_or_create_main_window(app);
    // A cold WebView also checks the latch after installing its listener.
    let _ = app.emit_to("main", "iris-open-programs", ());
}

#[tauri::command]
pub(crate) fn take_programs_request(window: Window, app: AppHandle) -> Option<String> {
    if window.label() != "main" {
        return None;
    }
    let state = app.state::<Programs>();
    let request = state.request.lock().ok()?.take();
    request
}

fn allowed(window: &Window) -> Result<(), String> {
    let desktop = window.state::<DesktopState>();
    if window.label() != "main"
        || desktop.is_closing()
        || desktop.runtime().safe_mode
        || !window.is_visible().unwrap_or(false)
    {
        return Err("Откройте главное окно Iris в обычном режиме.".into());
    }
    Ok(())
}

#[derive(Copy, Clone, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Action {
    Launch,
    Install,
    Uninstall,
}

fn valid_package(id: &str) -> bool {
    id.len() <= 128
        && id.contains('.')
        && id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id.split('.').all(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'+'))
        })
}

fn package_args(action: Action, id: &str) -> Result<Vec<&str>, String> {
    if !valid_package(id) {
        return Err("Укажите полный идентификатор пакета WinGet.".into());
    }
    let verb = match action {
        Action::Install => "install",
        Action::Uninstall => "uninstall",
        Action::Launch => return Err("Для запуска выберите программу из меню «Пуск».".into()),
    };
    let mut args = vec![
        verb,
        "--id",
        id,
        "--exact",
        "--source",
        "winget",
        "--disable-interactivity",
    ];
    if action == Action::Install {
        args.push("--no-upgrade");
    }
    Ok(args)
}

fn search_args(query: &str, installed: bool) -> Result<Vec<&str>, String> {
    if query.len() > 128
        || query.chars().count() < 2
        || !query.starts_with(char::is_alphanumeric)
        || !query
            .chars()
            .all(|c| c.is_alphanumeric() || " ._+-".contains(c))
    {
        return Err("Введите название программы или ID пакета (от двух символов).".into());
    }
    Ok(vec![
        if installed { "list" } else { "search" },
        "--query",
        query,
        "--source",
        "winget",
        "--count",
        "25",
        "--disable-interactivity",
    ])
}

#[derive(Debug, Serialize, PartialEq)]
pub(crate) struct Package {
    name: String,
    id: String,
}

// The CLI table is localized and may truncate cells. Only accept a complete
// ID in its own column. Never guess an ID from the name or a truncated row.
fn parse_packages(output: &str) -> Vec<Package> {
    let mut lines = output
        .lines()
        .map(|line| line.rsplit('\r').next().unwrap_or("").trim_end());
    let mut header = "";
    for line in lines.by_ref() {
        if line.len() >= 5 && line.bytes().all(|b| b == b'-') {
            break;
        }
        header = line;
    }
    let Some((_, rest)) = header.trim_start().split_once(char::is_whitespace) else {
        return vec![];
    };
    let rest = rest.trim_start();
    if rest.is_empty() {
        return vec![];
    }
    let width = header[..header.len() - rest.len()].chars().count();
    lines
        .filter_map(|row| {
            let start = row.char_indices().nth(width)?.0;
            let name = row[..start].trim_end();
            if name.is_empty() || name.len() == start {
                return None;
            }
            let id = row[start..].split_whitespace().next()?;
            valid_package(id).then(|| Package {
                name: name.into(),
                id: id.into(),
            })
        })
        .take(25)
        .collect()
}

#[tauri::command]
pub(crate) async fn list_programs(window: Window, refresh: bool) -> Result<Vec<Program>, String> {
    allowed(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let state = window.state::<Programs>();
        let mut catalog = state.catalog.lock().map_err(|_| "Каталог недоступен")?;
        if refresh || catalog.is_empty() {
            *catalog = platform::discover()?;
        }
        Ok(catalog.clone())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn find_packages(
    window: Window,
    query: String,
    installed: bool,
) -> Result<Vec<Package>, String> {
    allowed(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let state = window.state::<Programs>();
        let _busy = state
            .operation
            .try_lock()
            .map_err(|_| "Дождитесь завершения текущей операции.")?;
        let args = search_args(query.trim(), installed)?;
        let output = platform::winget(&args, true)?;
        Ok(parse_packages(&output))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn program_action(
    window: Window,
    action: Action,
    target: String,
) -> Result<bool, String> {
    allowed(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let state = window.state::<Programs>();
        let _busy = state.operation.try_lock().map_err(|_| "Дождитесь завершения текущей операции.")?;
        let english = crate::interface_locale_from_settings(&crate::desktop_data_root(
            &window.state::<DesktopState>().root,
        )) == "en";
        match action {
            Action::Launch => {
                let program = state.catalog.lock().map_err(|_| "Каталог недоступен")?
                    .iter().find(|p| p.key == target).cloned()
                    .ok_or("Обновите список программ и выберите приложение заново.")?;
                let verb = if english { "Launch" } else { "Запустить" };
                let prompt = format!("{verb} «{}»?\n\n{}", program.name, program.path.display());
                if !platform::confirm(&window, &prompt, english)? { return Ok(false); }
                allowed(&window)?;
                platform::launch(&program.path)?;
            }
            Action::Install | Action::Uninstall => {
                let args = package_args(action, &target)?;
                let question = match (english, action) {
                    (true, Action::Install) => "Install this package? The installer may request administrator rights.",
                    (true, _) => "Uninstall this package? You may lose application data and settings.",
                    (false, Action::Install) => "Установить программу? Установщик может запросить права администратора.",
                    (false, _) => "Удалить программу? При удалении можно потерять её данные и настройки.",
                };
                let prompt = if english {
                    format!("{question}\n\nPackage  {target}\nSource  WinGet · winget\n\nCheck the exact package ID before confirming.")
                } else {
                    format!("{question}\n\nПакет  {target}\nИсточник  WinGet · winget\n\nПроверьте точный ID перед подтверждением.")
                };
                if !platform::confirm(&window, &prompt, english)? { return Ok(false); }
                allowed(&window)?;
                platform::winget(&args, false)?;
                if let Ok(mut catalog) = state.catalog.lock() { catalog.clear(); }
            }
        }
        Ok(true)
    }).await.map_err(|e| e.to_string())?
}

#[cfg(not(windows))]
mod platform {
    use super::*;
    const ERROR: &str = "Управление программами доступно в Windows.";
    pub fn discover() -> Result<Vec<Program>, String> {
        Err(ERROR.into())
    }
    pub fn launch(_: &std::path::Path) -> Result<(), String> {
        Err(ERROR.into())
    }
    pub fn confirm(_: &Window, _: &str, _: bool) -> Result<bool, String> {
        Err(ERROR.into())
    }
    pub fn winget(_: &[&str], _: bool) -> Result<String, String> {
        Err(ERROR.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_id_only_no_flags_paths_or_chained_commands() {
        for bad in [
            "",
            "Git",
            "--source.x",
            "a..b",
            "A.B --force",
            "A.B\n",
            "a.b&c",
            r"C:\evil.exe",
            "https://a.b",
            "A.💥",
            "a.b;c",
            "a.b|c",
            "a.",
        ] {
            assert!(package_args(Action::Install, bad).is_err());
            assert!(package_args(Action::Uninstall, bad).is_err());
        }
        assert!(package_args(Action::Launch, "Git.Git").is_err());
        assert_eq!(
            package_args(Action::Uninstall, "7zip.7zip").unwrap(),
            [
                "uninstall",
                "--id",
                "7zip.7zip",
                "--exact",
                "--source",
                "winget",
                "--disable-interactivity"
            ]
        );
        assert!(package_args(Action::Install, "Microsoft.VisualStudioCode")
            .unwrap()
            .contains(&"--no-upgrade"));
    }
    #[cfg(windows)]
    #[test]
    #[ignore = "read-only lookup contacts the WinGet catalog"]
    fn winget_catalog_smoke() {
        let output = platform::winget(&search_args("VLC", false).unwrap(), true).unwrap();
        assert!(parse_packages(&output)
            .iter()
            .any(|p| p.id == "VideoLAN.VLC"));
        // A machine may have no matching packages. Check CLI compatibility only.
        platform::winget(&search_args("VLC", true).unwrap(), true).unwrap();
    }
    #[test]
    fn localized_table_drops_partial_ids() {
        assert_eq!(parse_packages("progress\rИмя       ИД           Версия\n-----------------------------\nЯндекс    Ya.Browser   2.0\nGit       Git.Gi…      2.1\n"),
            [Package { name: "Яндекс".into(), id: "Ya.Browser".into() }]);
        assert!(parse_packages("Error: see https://example.com").is_empty());
        assert_eq!(
            search_args("Visual Studio", false).unwrap()[2],
            "Visual Studio"
        );
        assert_eq!(search_args("Git", true).unwrap()[0], "list");
        assert!(search_args("--manifest", false).is_err());
    }
}
