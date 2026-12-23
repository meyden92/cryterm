use std::time::Duration;

use cryterm_sync_protocol::{
    DeviceId, DeviceState, DeviceToken, ErrorBody, ErrorCode, Event, PROTOCOL, PROTOCOL_HEADER,
    VaultId,
};
use cryterm_sync_server::UserId;
use reqwest::{
    Method, StatusCode,
    header::{AUTHORIZATION, HeaderMap, HeaderValue},
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::time::timeout;

use crate::{ISSUER, TestServer, random};

/// A user the Sign-in Service was never asked about.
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

/// The answer to a request, or its status and error code.
pub type Answer<T> = Result<T, (StatusCode, ErrorCode)>;

/// An open event connection.
pub struct TestEvents(reqwest::Response);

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

    /// Sends a request of this device and returns the body of the answer, which
    /// is empty for `204`.
    pub async fn send(
        &self,
        server: &TestServer,
        method: Method,
        path: &str,
        body: Option<&impl Serialize>,
    ) -> Answer<Vec<u8>> {
        let url = format!("{}{path}", server.url());
        let mut request = self.client().request(method, url);
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await.expect("an answer");
        let status = response.status();
        let body = response.bytes().await.expect("a body").to_vec();
        if status.is_success() {
            assert_eq!(status == StatusCode::NO_CONTENT, body.is_empty());
            return Ok(body);
        }
        let ErrorBody { error, .. } = serde_json::from_slice(&body).expect("an error code");
        Err((status, error))
    }

    /// Connects this device to `GET /events`.
    pub async fn events(&self, server: &TestServer) -> TestEvents {
        let url = format!("{}/events", server.url());
        let response = self.client().get(url).send().await.expect("an answer");
        assert_eq!(response.status(), StatusCode::OK);
        TestEvents(response)
    }
}

impl TestEvents {
    /// The next event, `None` once the connection has ended.
    pub async fn next(&mut self) -> Option<Event> {
        let chunk = timeout(Duration::from_secs(5), self.0.chunk())
            .await
            .expect("an event")
            .expect("a proper end")?;
        let json = chunk.strip_prefix(b"data: ").expect("an event");
        Some(serde_json::from_slice(json).expect("a known event"))
    }
}

impl TestUser {
    pub(crate) async fn create(pool: PgPool) -> Self {
        let subject = format!("{:032x}", u128::from_ne_bytes(random()));
        let id =
            sqlx::query_scalar("INSERT INTO users (issuer, subject) VALUES ($1, $2) RETURNING id")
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
