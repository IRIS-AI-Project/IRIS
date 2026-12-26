#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod app;
#[cfg(windows)]
#[path = "../../bloom_menu.rs"]
mod bloom_menu;
#[cfg(windows)]
mod bloom;
#[cfg(windows)]
mod config;
#[cfg(windows)]
mod glass;
#[cfg(windows)]
mod ipc_client;
#[cfg(windows)]
mod panel;
#[cfg(windows)]
mod quick;
#[cfg(windows)]
mod selection;
#[cfg(windows)]
mod speech_bubble;
#[cfg(windows)]
mod tools_window;
#[cfg(windows)]
mod widget;
#[cfg(windows)]
mod win;

#[cfg(windows)]
fn main() {
    if let Err(error) = app::run()
        && !config::startup_requested()
    {
        win::report(
            std::ptr::null_mut(),
            format!("Не удалось запустить Iris Tiny.\n\n{error}"),
        );
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Iris Tiny requires Windows.");
}
