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
        Some(_) => anyhow::bail!("Use the Python Core entry point for stopped-core maintenance"),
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
