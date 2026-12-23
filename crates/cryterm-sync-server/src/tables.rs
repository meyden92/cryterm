use std::time::Duration;

use sqlx::{
    PgPool,
    migrate::{MigrateError, Migrator},
};
use tokio::time::{sleep, timeout};

use crate::health::{DATABASE_TIMEOUT, describe, try_to_connect};

static MIGRATOR: Migrator = sqlx::migrate!();

const RETRY_DELAY: Duration = Duration::from_secs(1);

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
    // The pool alone would wait 30 s and not tell why it cannot connect.
    timeout(DATABASE_TIMEOUT, try_to_connect(pool))
        .await
        .map_err(|_| format!("no answer from Postgres within {DATABASE_TIMEOUT:?}"))?
        .map_err(|error| describe(&error))?;
    MIGRATOR.run(pool).await.map_err(|error| match error {
        MigrateError::Execute(error) | MigrateError::ExecuteMigration(error, _) => describe(&error),
        other => other.to_string(),
    })
}
