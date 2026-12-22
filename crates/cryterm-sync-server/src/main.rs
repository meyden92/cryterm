use std::io::{IsTerminal, stderr};

use anyhow::Context;
use cryterm_sync_server::{Config, router};
use sqlx::PgPool;
use tokio::net::TcpListener;
use tracing_subscriber::{EnvFilter, filter::LevelFilter};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    init_logging()?;
    let config = Config::from_env()?;
    // Connects with the first query, so a missing Postgres does not keep the
    // Sync Server from starting.
    let pool = PgPool::connect_lazy(&config.database_url)?;

    let listener = TcpListener::bind(config.listen_addr)
        .await
        .with_context(|| format!("failed to listen on {}", config.listen_addr))?;
    tracing::info!("listening on {}", listener.local_addr()?);
    axum::serve(listener, router(pool))
        .with_graceful_shutdown(stop_requested()?)
        .await?;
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
fn init_logging() -> anyhow::Result<()> {
    let filter = EnvFilter::builder()
        .with_default_directive(LevelFilter::INFO.into())
        .from_env_lossy()
        // sqlx logs parameters of `DATABASE_URL` it does not know with their
        // value, which can be a misspelled or badly escaped password.
        .add_directive("sqlx_postgres::options::parse=off".parse()?);
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(stderr().is_terminal())
        .with_writer(stderr)
        .init();
    Ok(())
}
