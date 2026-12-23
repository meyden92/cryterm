use std::{pin::pin, time::Duration};

use axum::{Json, extract::State, http::StatusCode};
use serde::Serialize;
use sqlx::{ConnectOptions, Connection, PgPool};
use tokio::{
    sync::Semaphore,
    time::{Instant, timeout, timeout_at},
};

use crate::SyncServer;

/// Covers the wait for a connection as well as the query.
pub const DATABASE_TIMEOUT: Duration = Duration::from_secs(2);

/// How long a check waits before it also looks for the reason of the delay.
const DIAGNOSIS_DELAY: Duration = Duration::from_secs(1);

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

pub async fn health(State(server): State<SyncServer>) -> (StatusCode, Json<Health>) {
    let (code, status) = match check(server.pool()).await {
        Ok(()) => (StatusCode::OK, Status::Ok),
        Err(reason) => {
            tracing::warn!("health check failed: {reason}");
            (StatusCode::SERVICE_UNAVAILABLE, Status::DatabaseUnavailable)
        }
    };
    (code, Json(Health { status }))
}

/// Queries Postgres, or gives the reason why that failed.
async fn check(pool: &PgPool) -> Result<(), String> {
    let deadline = Instant::now() + DATABASE_TIMEOUT;
    let mut query = pin!(sqlx::query("SELECT 1").execute(pool));

    let answer = match timeout(DIAGNOSIS_DELAY, &mut query).await {
        Ok(answer) => answer,
        Err(_) => {
            let (answer, connection) = tokio::join!(
                timeout_at(deadline, query),
                timeout_at(deadline, try_to_connect(pool)),
            );
            match (answer, connection) {
                (Ok(answer), _) => answer,
                (Err(_), Ok(Err(error))) => Err(error),
                (Err(_), _) => {
                    return Err(format!(
                        "no answer from Postgres within {DATABASE_TIMEOUT:?}"
                    ));
                }
            }
        }
    };
    answer.map(|_| ()).map_err(|error| describe(&error))
}

/// Connects once outside the pool, which retries a refused connection until the
/// time is up and never tells why. One attempt at a time, so that many requests
/// do not open many connections.
pub async fn try_to_connect(pool: &PgPool) -> sqlx::Result<()> {
    static ATTEMPT: Semaphore = Semaphore::const_new(1);
    let _permit = ATTEMPT.acquire().await;
    pool.connect_options().connect().await?.close().await
}

/// The reason for the log. The messages of Postgres name the user and the
/// database, so only the error code of those is used. A configuration error can
/// quote a character of the password.
pub fn describe(error: &sqlx::Error) -> String {
    match error {
        sqlx::Error::Database(error) => format!(
            "Postgres answered with error code {}",
            error.code().unwrap_or_default()
        ),
        sqlx::Error::Configuration(_) => {
            "DATABASE_URL has a user name or password with characters that cannot be used"
                .to_owned()
        }
        other => other.to_string(),
    }
}
