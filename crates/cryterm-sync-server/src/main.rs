use std::{
    io::{IsTerminal, stderr},
    time::Duration,
};

use anyhow::Context;
use cryterm_sync_server::{Config, router};
use sqlx::PgPool;
use tokio::{net::TcpListener, sync::oneshot, time::sleep};
use tracing_subscriber::{
    EnvFilter,
    filter::{LevelFilter, filter_fn},
    layer::SubscriberExt,
    util::SubscriberInitExt,
};

/// How long open requests may take once the Sync Server has to stop. Its own
/// answers take 2 s at most, and Docker kills the process after 10 s.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    init_logging();
    let config = Config::from_env()?;
    // Connects with the first query, so a missing Postgres does not keep the
    // Sync Server from starting.
    let pool = PgPool::connect_lazy(&config.database_url)?;

    let listener = TcpListener::bind(config.listen_addr)
        .await
        .with_context(|| format!("failed to listen on {}", config.listen_addr))?;
    tracing::info!("listening on {}", listener.local_addr()?);
    let stop_requested = stop_requested()?;
    let (stopping, stopped) = oneshot::channel();
    let server = axum::serve(listener, router(pool)).with_graceful_shutdown(async {
        stop_requested.await;
        // Fails when nobody waits any more.
        let _ = stopping.send(());
    });
    let time_is_up = async {
        // An error means that the server has ended on its own.
        let _ = stopped.await;
        sleep(STOP_TIMEOUT).await;
    };
    tokio::select! {
        result = server.into_future() => result?,
        () = time_is_up => tracing::warn!("closed connections with an unfinished request"),
    }
    tracing::info!("stopped");
    Ok(())
}

/// Resolves on Ctrl+C, and on `SIGTERM` where it exists. From this call on the
/// signals no longer end the process on their own.
#[cfg(unix)]
fn stop_requested() -> std::io::Result<impl Future<Output = ()>> {
    use tokio::signal::unix::{SignalKind, signal};

    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
        }
    })
}

#[cfg(windows)]
fn stop_requested() -> std::io::Result<impl Future<Output = ()>> {
    let mut interrupt = tokio::signal::windows::ctrl_c()?;
    Ok(async move {
        interrupt.recv().await;
    })
}

/// Logs to stderr at the level set by `RUST_LOG`, `info` by default.
fn init_logging() {
    let level = EnvFilter::builder()
        .with_default_directive(LevelFilter::INFO.into())
        .from_env_lossy();
    // While it reads `DATABASE_URL` and the password file, sqlx logs unknown
    // parameters and malformed lines as they are, which can be a password. A
    // filter of its own, because `RUST_LOG` could override a directive.
    let no_credentials =
        filter_fn(|metadata| !metadata.target().starts_with("sqlx_postgres::options"));
    tracing_subscriber::registry()
        .with(level)
        .with(no_credentials)
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(stderr().is_terminal())
                .with_writer(stderr),
        )
        .init();
}
