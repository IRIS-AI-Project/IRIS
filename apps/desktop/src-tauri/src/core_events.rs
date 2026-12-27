//! Lightweight background event listener connecting Tauri directly to Iris Core's
//! `/ws/events` stream so reminders, `ui.open_main`, and tray state keep working
//! even when the main WebView2 window is destroyed.

use crate::DesktopState;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tauri_plugin_notification::NotificationExt;

pub fn spawn(app: AppHandle) {
    std::thread::Builder::new()
        .name("iris-core-events".into())
        .spawn(move || loop {
            let state = app.state::<DesktopState>();
            if state.is_closing() {
                break;
            }
            let runtime = state.runtime();
            if runtime.core_status != "ready" {
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
            let addr = runtime.api_base_url.trim_start_matches("http://");
            let path = format!("/ws/events?token={}", runtime.api_token);
            let _ = listen_once(&app, addr, &path);
            if app.state::<DesktopState>().is_closing() {
                break;
            }
            std::thread::sleep(Duration::from_millis(1200));
        })
        .ok();
}

fn listen_once(app: &AppHandle, addr: &str, path: &str) -> std::io::Result<()> {
    let stream = TcpStream::connect(addr)?;
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut writer = stream.try_clone()?;
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    writer.write_all(request.as_bytes())?;
    writer.flush()?;

    let mut reader = BufReader::new(stream);
    let mut status = String::new();
    reader.read_line(&mut status)?;
    if !status.contains("101") {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Other,
            "WebSocket upgrade rejected",
        ));
    }
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
    }

    while !app.state::<DesktopState>().is_closing() {
        let mut header = [0u8; 2];
        match reader.read_exact(&mut header) {
            Ok(()) => {}
            Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) => {
                continue;
            }
            Err(e) => return Err(e),
        }
        let opcode = header[0] & 0x0F;
        let masked = (header[1] & 0x80) != 0;
        let mut len = (header[1] & 0x7F) as u64;
        if len == 126 {
            let mut b = [0u8; 2];
            reader.read_exact(&mut b)?;
            len = u16::from_be_bytes(b) as u64;
        } else if len == 127 {
            let mut b = [0u8; 8];
            reader.read_exact(&mut b)?;
            len = u64::from_be_bytes(b);
        }
        if len > 256 * 1024 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "WS event frame too large",
            ));
        }
        let mask = if masked {
            let mut m = [0u8; 4];
            reader.read_exact(&mut m)?;
            Some(m)
        } else {
            None
        };
        let mut payload = vec![0u8; len as usize];
        reader.read_exact(&mut payload)?;
        if let Some(m) = mask {
            for (i, byte) in payload.iter_mut().enumerate() {
                *byte ^= m[i & 3];
            }
        }
        if opcode == 0x8 {
            break; // Close
        }
        if opcode == 0x9 {
            // Ping -> Pong
            let mut pong = Vec::with_capacity(6 + payload.len());
            pong.push(0x8A);
            pong.push(0x80 | (payload.len().min(125) as u8));
            pong.extend_from_slice(&[0, 0, 0, 0]);
            pong.extend_from_slice(&payload[..payload.len().min(125)]);
            let _ = writer.write_all(&pong);
            let _ = writer.flush();
            continue;
        }
        if opcode != 0x1 {
            continue;
        }
        if let Ok(event) = serde_json::from_slice::<serde_json::Value>(&payload) {
            handle_event(app, &event);
        }
    }
    Ok(())
}

fn handle_event(app: &AppHandle, event: &serde_json::Value) {
    let kind = event["event_type"]
        .as_str()
        .or_else(|| event["type"].as_str())
        .unwrap_or("");
    match kind {
        "ui.open_editor" => {
            let meta = &event["metadata"];
            if let (Some(revision), Ok(intent)) = (
                meta["editor_revision"].as_u64(),
                serde_json::from_value(meta["editor_intent"].clone()),
            ) {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(error) = crate::text_editor::open_for_voice(app.clone(), revision, intent).await {
                        let _ = app.notification().builder().title("Редактор текста · Iris").body(error).show();
                    }
                });
            }
        }
        "ui.open_programs" => {
            let query = event["metadata"]["query"].as_str().unwrap_or("");
            crate::programs::open_query(app, query);
        }
        "ui.open_main" => {
            crate::show_or_create_main_window(app);
        }
        "reminder.due" => {
            let main_focused = app
                .get_webview_window("main")
                .and_then(|w| w.is_focused().ok())
                .unwrap_or(false);
            if !main_focused {
                let body = event["metadata"]["title"]
                    .as_str()
                    .or_else(|| event["metadata"]["text"].as_str())
                    .or_else(|| event["payload"]["title"].as_str())
                    .or_else(|| event["payload"]["text"].as_str())
                    .or_else(|| event["message"].as_str())
                    .unwrap_or("Напоминание Iris");
                let _ = app
                    .notification()
                    .builder()
                    .title("Iris · Напоминание")
                    .body(body)
                    .show();
            }
        }
        _ => {}
    }
}
