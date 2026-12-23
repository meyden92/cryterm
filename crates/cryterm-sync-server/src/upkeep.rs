//! What the Sync Server does on its own: it creates the tables, and then once
//! an hour asks the Sign-in Service about the users and deletes what expired.

use std::time::Duration;

use tokio::time::sleep;

use crate::{
    SyncServer,
    access::UserId,
    refusal::{Refusal, in_time},
    sign_in_service::Refreshed,
    tables,
};

const INTERVAL: Duration = Duration::from_secs(60 * 60);

/// How long to wait before storing a refresh token is tried again.
const STORE_INTERVAL: Duration = Duration::from_secs(5);

/// Runs until the Sync Server stops. It finishes a check that has begun,
/// because a refresh token whose successor is lost shuts the user out.
pub async fn run(server: SyncServer) {
    tokio::select! {
        () = tables::prepare(server.pool()) => {}
        () = server.events().closed() => return,
    }
    server.set_ready();
    loop {
        server.check_access().await;
        // The reason is logged, and the next time comes in an hour.
        let _ = delete_expired(&server).await;
        tokio::select! {
            () = sleep(INTERVAL) => {}
            () = server.events().closed() => return,
        }
    }
}

impl SyncServer {
    /// Asks the Sign-in Service for every user whether they may still sign in,
    /// and blocks those who may not. Runs once an hour on its own.
    pub async fn check_access(&self) {
        let users = in_time(async {
            Ok(sqlx::query_as(
                "SELECT id, refresh_token FROM users WHERE refresh_token IS NOT NULL ORDER BY id",
            )
            .fetch_all(self.pool())
            .await?)
        });
        let Ok(users) = users.await else { return };
        let users: Vec<(i64, String)> = users;
        for (user, refresh_token) in users {
            if self.events().is_closed() {
                return;
            }
            // The reason is logged. Nothing changes for a user as long as the
            // Sign-in Service gives no clear answer.
            let _ = self.check_user(UserId(user), &refresh_token).await;
        }
    }

    async fn check_user(&self, user: UserId, refresh_token: &str) -> Result<(), Refusal> {
        let refreshed = self.sign_in_service().refresh(refresh_token).await?;
        // The user can have signed in anew meanwhile, and that counts more.
        match refreshed {
            Refreshed::Token(new) => loop {
                let stored = in_time(async {
                    sqlx::query(
                        "UPDATE users SET refresh_token = COALESCE($1, refresh_token),
                                          checked_at = now()
                         WHERE id = $2 AND refresh_token = $3",
                    )
                    .bind(&new)
                    .bind(user.0)
                    .bind(refresh_token)
                    .execute(self.pool())
                    .await?;
                    Ok(())
                });
                // The old token can be used up, so giving up would shut the
                // user out, and going on would do the same to the next ones.
                match stored.await {
                    Err(_) if !self.events().is_closed() => tokio::select! {
                        () = sleep(STORE_INTERVAL) => {}
                        // Once more, and then it is lost.
                        () = self.events().closed() => {}
                    },
                    result => return result,
                }
            },
            Refreshed::Refused => {
                let blocked = in_time(async {
                    Ok(sqlx::query(
                        "UPDATE users SET refresh_token = NULL, blocked = true
                         WHERE id = $1 AND refresh_token = $2",
                    )
                    .bind(user.0)
                    .bind(refresh_token)
                    .execute(self.pool())
                    .await?)
                });
                if blocked.await?.rows_affected() > 0 {
                    tracing::info!("blocked a user, because the sign-in service refused them");
                    self.events().disconnect_user(user);
                }
                Ok(())
            }
        }
    }
}

async fn delete_expired(server: &SyncServer) -> Result<(), Refusal> {
    in_time(async {
        // Together with the 60 s for the one-time code.
        sqlx::query("DELETE FROM sign_ins WHERE started_at < now() - interval '11 minutes'")
            .execute(server.pool())
            .await?;
        sqlx::query(
            "DELETE FROM devices
             WHERE state = 'waiting' AND vault_id IS NULL
                 AND signed_in_at < now() - interval '30 days'",
        )
        .execute(server.pool())
        .await?;
        sqlx::query("DELETE FROM approvals WHERE started_at < now() - interval '10 minutes'")
            .execute(server.pool())
            .await?;
        Ok(())
    })
    .await
}
