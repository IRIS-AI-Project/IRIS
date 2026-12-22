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
            let target = if target.ends_with("Iris-models") { target } else { target.join("Iris-models") };
            std::fs::create_dir_all(&target)?;
            tempfile::tempfile_in(&target)?.sync_all()?;
            let loc = serde_json::json!({"directory": target.to_string_lossy()});
            let mut draft = tempfile::NamedTempFile::new_in(&data_root)?;
            serde_json::to_writer_pretty(&mut draft, &loc)?;
            draft.as_file().sync_all()?;
            draft.persist(data_root.join("models-location.json"))?;
            Ok(serde_json::json!({"ok": true, "directory": target.to_string_lossy()}))
        }
        "--maintenance-import" => {
            iris_core::backup::maintenance_import(&data_root, std::path::Path::new(value))
        }
        "--maintenance-restore" => {
            iris_core::backup::maintenance_restore(&data_root, value)
        }
        "--maintenance-remove-model" => {
            let location = data_root.join("models-location.json");
            let models_dir = if location.try_exists()? {
                let v: serde_json::Value = serde_json::from_slice(&std::fs::read(location)?)?;
                let dir = std::path::PathBuf::from(v["directory"].as_str().unwrap_or_default());
                anyhow::ensure!(dir.is_absolute(), "Invalid model directory");
                dir
            } else {
                data_root.join("models")
            };
            iris_core::catalog::remove(&models_dir, value)?;
            Ok(serde_json::json!({"ok": true, "removed": value}))
        }
        _ => anyhow::bail!("Unsupported maintenance operation"),
    }
}
