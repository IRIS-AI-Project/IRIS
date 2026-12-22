use std::{
    future::IntoFuture,
    net::{Ipv4Addr, SocketAddrV4},
    time::Duration,
};

use anyhow::Result;
use iris_core::{config::Config, core::Core, http};
use tokio::{net::TcpListener, signal};

#[tokio::main(worker_threads = 2)]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("Iris Core: {error:#}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    match std::env::args_os()
        .nth(1)
        .as_deref()
        .and_then(|arg| arg.to_str())
    {
        Some("--version") => {
            println!("iris-core {}", iris_core::VERSION);
            return Ok(());
        }
        Some(flag @ ("--maintenance-model-directory" | "--maintenance-import" | "--maintenance-restore" | "--maintenance-remove-model")) => {
            let value = std::env::args_os()
                .nth(2)
                .map(|v| v.to_string_lossy().into_owned())
                .unwrap_or_default();
            let result = run_maintenance(flag, &value);
            match result {
                Ok(payload) => {
                    println!("{}", payload);
                    return Ok(());
                }
                Err(err) => {
                    println!("{}", serde_json::json!({"ok": false, "error": err.to_string()}));
                    std::process::exit(1);
                }
            }
        }
        Some(_) => anyhow::bail!("Unsupported iris-core CLI argument"),
        None => {}
    }
    let (config, credentials) = Config::from_env()?;
    let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, config.port)).await?;
    let core = Core::open(config, credentials)?;
    let shutdown = core.shutdown_token();
    let graceful = shutdown.clone();
    let signal_task = tokio::spawn(async move {
        if signal::ctrl_c().await.is_ok() {
            graceful.cancel();
        }
    });
    eprintln!(
        "Iris Core {} listening on {}",
        iris_core::VERSION,
        listener.local_addr()?
    );
    let server = axum::serve(listener, http::router(core.clone()))
        .with_graceful_shutdown(shutdown.clone().cancelled_owned())
        .into_future();
    tokio::pin!(server);
    let result = tokio::select! {
        result = &mut server => result,
        _ = shutdown.cancelled() => match tokio::time::timeout(Duration::from_secs(3), &mut server).await {
            Ok(result) => result,
            Err(_) => Ok(()),
        },
    };
    signal_task.abort();
    core.close().await?;
    result?;
    Ok(())
}

fn run_maintenance(flag: &str, value: &str) -> Result<serde_json::Value> {
    let data_root = std::env::var_os("NEUROASIST_APP_DATA_DIR")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| anyhow::anyhow!("NEUROASIST_APP_DATA_DIR is required"))?;
    std::fs::create_dir_all(&data_root)?;
    match flag {
        "--maintenance-model-directory" => {
            let target = std::path::PathBuf::from(value);
            if !target.is_absolute() {
                anyhow::bail!("Model directory must be absolute");
            }
            std::fs::create_dir_all(&target)?;
            let loc = serde_json::json!({"directory": target.to_string_lossy()});
            std::fs::write(data_root.join("models-location.json"), serde_json::to_vec_pretty(&loc)?)?;
            Ok(serde_json::json!({"ok": true, "directory": target.to_string_lossy()}))
        }
        "--maintenance-import" => {
            let src = std::path::PathBuf::from(value);
            let name = src
                .file_name()
                .ok_or_else(|| anyhow::anyhow!("Invalid backup filename"))?
                .to_string_lossy()
                .into_owned();
            if !name.ends_with(".zip") {
                anyhow::bail!("Backup must be a .zip file");
            }
            let backups = data_root.join("backups");
            std::fs::create_dir_all(&backups)?;
            let dest = backups.join(&name);
            if src != dest {
                std::fs::copy(&src, &dest)?;
            }
            Ok(serde_json::json!({"ok": true, "name": name}))
        }
        "--maintenance-restore" => {
            let archive = data_root.join("backups").join(value);
            if !archive.exists() {
                anyhow::bail!("Backup archive not found");
            }
            let file = std::fs::File::open(&archive)?;
            let mut zip = zip::ZipArchive::new(file)?;
            for i in 0..zip.len() {
                let mut entry = zip.by_index(i)?;
                let Some(rel) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
                    continue;
                };
                if rel.as_os_str().is_empty() {
                    continue;
                }
                let out_path = data_root.join(rel);
                if entry.is_dir() {
                    std::fs::create_dir_all(&out_path)?;
                } else {
                    if let Some(parent) = out_path.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    let mut out = std::fs::File::create(&out_path)?;
                    std::io::copy(&mut entry, &mut out)?;
                }
            }
            Ok(serde_json::json!({"ok": true, "restored": value}))
        }
        "--maintenance-remove-model" => {
            let models_dir = std::fs::read(data_root.join("models-location.json"))
                .ok()
                .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
                .and_then(|v| v["directory"].as_str().map(std::path::PathBuf::from))
                .unwrap_or_else(|| data_root.join("models"));
            if value.is_empty()
                || value.contains(['/', '\\', '.'])
                || !value.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                anyhow::bail!("Invalid model id");
            }
            let target = models_dir.join(value);
            if target.exists() {
                std::fs::remove_dir_all(&target)?;
            }
            Ok(serde_json::json!({"ok": true, "removed": value}))
        }
        _ => anyhow::bail!("Unsupported maintenance operation"),
    }
}
