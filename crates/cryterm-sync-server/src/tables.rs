use std::time::Duration;

use sqlx::{
    PgPool,
    migrate::{MigrateError, Migrator},
    postgres::{PgConnectOptions, PgPoolOptions},
};
use tokio::time::{sleep, timeout};

use crate::health::{DATABASE_TIMEOUT, describe, try_to_connect};

static MIGRATOR: Migrator = sqlx::migrate!();

const RETRY_DELAY: Duration = Duration::from_secs(1);

/// Only against a Postgres that stops answering midway. No migration may take
/// this long, because it would start over each time.
const MIGRATION_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Creates or updates the tables as soon as Postgres answers.
pub async fn prepare(pool: &PgPool) {
    let mut logged = String::new();
    while let Err(reason) = migrate(pool).await {
        // Not once a second as long as nothing changes
        if reason != logged {
            tracing::warn!("cannot prepare the tables yet: {reason}");
            logged = reason;
        }
        sleep(RETRY_DELAY).await;
    }
    tracing::info!("the tables are ready");
}

async fn migrate(pool: &PgPool) -> Result<(), String> {
    // A pool alone would wait 30 s and not tell why it cannot connect.
    timeout(DATABASE_TIMEOUT, try_to_connect(pool))
        .await
        .map_err(|_| format!("no answer from Postgres within {DATABASE_TIMEOUT:?}"))?
        .map_err(|error| describe(&error))?;
    // sqlx keeps its lock on the database when a migration fails, until the
    // connection closes. In the shared pool it would stay open and block the
    // next attempt.
    let own_pool = PgPoolOptions::new()
        .max_connections(1)
        .connect_lazy_with(PgConnectOptions::clone(&pool.connect_options()));
    timeout(MIGRATION_TIMEOUT, MIGRATOR.run(&own_pool))
        .await
        .map_err(|_| format!("not finished within {MIGRATION_TIMEOUT:?}"))?
        .map_err(|error| match error {
            MigrateError::Execute(error) | MigrateError::ExecuteMigration(error, _) => {
                describe(&error)
            }
            other => other.to_string(),
        })
}
