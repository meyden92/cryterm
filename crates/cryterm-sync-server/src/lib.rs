//! The Sync Server: the self-hosted service that will carry the Vault between
//! devices. It only reports its health so far.

mod config;
mod health;

use axum::{Router, routing::get};
use sqlx::PgPool;

pub use config::{Config, ConfigError};

/// The HTTP interface of the Sync Server.
pub fn router(pool: PgPool) -> Router {
    Router::new()
        .route("/health", get(health::health))
        .with_state(pool)
}
