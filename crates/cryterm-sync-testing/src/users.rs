use cryterm_sync_protocol::{
    DeviceId, DeviceState, DeviceToken, PROTOCOL, PROTOCOL_HEADER, VaultId,
};
use cryterm_sync_server::UserId;
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use crate::{ISSUER, random};

/// A user who signed in at some point.
pub struct TestUser {
    pub id: UserId,
    /// The Vault that approved and removed devices belong to. The Sync Server
    /// has none stored.
    pub vault: VaultId,
    pool: PgPool,
}

/// What a device proves itself with.
#[derive(Clone, Debug)]
pub struct TestCredentials {
    pub id: DeviceId,
    pub token: DeviceToken,
}

impl TestCredentials {
    /// Sends what the app sends with every request of this device.
    pub fn client(&self) -> reqwest::Client {
        let bearer = format!("Bearer {}", self.token.encode().as_str());
        let mut headers = HeaderMap::new();
        headers.insert(PROTOCOL_HEADER, HeaderValue::from(PROTOCOL));
        headers.insert(AUTHORIZATION, HeaderValue::try_from(bearer).unwrap());
        reqwest::Client::builder()
            .default_headers(headers)
            .no_proxy()
            .build()
            .expect("a client")
    }
}

impl TestUser {
    pub(crate) async fn create(pool: PgPool) -> Self {
        let subject = format!("{:032x}", u128::from_ne_bytes(random()));
        let id = sqlx::query_scalar(
            "INSERT INTO users (issuer, subject, refresh_token)
             VALUES ($1, $2, 'refresh-token') RETURNING id",
        )
        .bind(ISSUER)
        .bind(subject)
        .fetch_one(&pool)
        .await
        .expect("the tables exist");
        Self {
            id: UserId(id),
            vault: VaultId(random()),
            pool,
        }
    }

    pub async fn device(&self, state: DeviceState) -> TestCredentials {
        let id = DeviceId(random());
        let token = DeviceToken::new(random());
        let (state, vault, unlock_secret) = match state {
            DeviceState::Waiting => ("waiting", None, Some(random::<32>())),
            DeviceState::Approved => ("approved", Some(self.vault.0), Some(random::<32>())),
            DeviceState::Removed => ("removed", Some(self.vault.0), None),
        };
        sqlx::query(
            "INSERT INTO devices (id, user_id, state, vault_id, public_key, token_hash, unlock_secret)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(id.0)
        .bind(self.id.0)
        .bind(state)
        .bind(vault)
        .bind(random::<32>())
        .bind(Sha256::digest(token.expose()).as_slice())
        .bind(unlock_secret)
        .execute(&self.pool)
        .await
        .expect("the tables exist");
        TestCredentials { id, token }
    }

    /// Whether the Sign-in Service no longer lets the user in.
    pub async fn set_blocked(&self, blocked: bool) {
        sqlx::query("UPDATE users SET blocked = $1 WHERE id = $2")
            .bind(blocked)
            .bind(self.id.0)
            .execute(&self.pool)
            .await
            .expect("the tables exist");
    }
}
