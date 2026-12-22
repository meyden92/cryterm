use std::time::Duration;

use axum::{Json, extract::State, http::StatusCode};
use serde::Serialize;
use sqlx::PgPool;
use tokio::time::timeout;

/// Covers the wait for a connection as well as the query.
const DATABASE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Serialize)]
pub struct Health {
    status: Status,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Ok,
    DatabaseUnavailable,
}

pub async fn health(State(pool): State<PgPool>) -> (StatusCode, Json<Health>) {
    let query = sqlx::query("SELECT 1").execute(&pool);
    let failure = match timeout(DATABASE_TIMEOUT, query).await {
        Ok(Ok(_)) => return (StatusCode::OK, Json(Health { status: Status::Ok })),
        Ok(Err(error)) => describe(&error),
        Err(_) => format!("no answer from Postgres within {DATABASE_TIMEOUT:?}"),
    };
    tracing::warn!("health check failed: {failure}");
    let health = Health {
        status: Status::DatabaseUnavailable,
    };
    (StatusCode::SERVICE_UNAVAILABLE, Json(health))
}

/// The reason for the log. The messages of Postgres name the user and the
/// database, so only the error code of those is used.
fn describe(error: &sqlx::Error) -> String {
    match error {
        sqlx::Error::Database(error) => format!(
            "Postgres answered with error code {}",
            error.code().unwrap_or_default()
        ),
        other => other.to_string(),
    }
}
