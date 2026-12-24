use std::time::Duration;

use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use cryterm_sync_protocol::{ErrorBody, ErrorCode, PROTOCOL};

use tokio::time::timeout;

use crate::health::{DATABASE_TIMEOUT, describe};

/// Turns a request down. The answer tells nothing but the code.
#[derive(Debug)]
pub struct Refusal(pub ErrorCode);

impl From<sqlx::Error> for Refusal {
    fn from(error: sqlx::Error) -> Self {
        tracing::warn!("a query failed: {}", describe(&error));
        Self(ErrorCode::DatabaseUnavailable)
    }
}

/// How long Postgres may take to read or write a Vault of the largest size.
const VAULT_TIMEOUT: Duration = Duration::from_secs(20);

/// Gives up on queries that Postgres does not answer in time. The pool alone
/// would wait 30 s for a connection.
pub async fn in_time<T>(queries: impl Future<Output = Result<T, Refusal>>) -> Result<T, Refusal> {
    within(DATABASE_TIMEOUT, queries).await
}

/// Like [`in_time`], for queries that carry a whole Vault.
pub async fn in_time_for_a_vault<T>(
    queries: impl Future<Output = Result<T, Refusal>>,
) -> Result<T, Refusal> {
    within(VAULT_TIMEOUT, queries).await
}

async fn within<T>(
    limit: Duration,
    queries: impl Future<Output = Result<T, Refusal>>,
) -> Result<T, Refusal> {
    timeout(limit, queries).await.unwrap_or_else(|_| {
        tracing::warn!("no answer from Postgres within {limit:?}");
        Err(Refusal(ErrorCode::DatabaseUnavailable))
    })
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let Self(error) = self;
        let status = match error {
            ErrorCode::DatabaseUnavailable => StatusCode::SERVICE_UNAVAILABLE,
            ErrorCode::ProtocolMismatch
            | ErrorCode::DeviceExists
            | ErrorCode::VaultExists
            | ErrorCode::Stale
            | ErrorCode::Taken => StatusCode::CONFLICT,
            ErrorCode::UnknownDevice | ErrorCode::SignedOut => StatusCode::UNAUTHORIZED,
            ErrorCode::NotApproved
            | ErrorCode::AlreadyApproved
            | ErrorCode::Removed
            | ErrorCode::WrongUser
            | ErrorCode::WrongProof
            | ErrorCode::SignInTooOld
            | ErrorCode::TooManyDevices => StatusCode::FORBIDDEN,
            ErrorCode::InvalidRequest | ErrorCode::InvalidCode => StatusCode::BAD_REQUEST,
            ErrorCode::NoVault | ErrorCode::NotFound => StatusCode::NOT_FOUND,
            ErrorCode::Expired => StatusCode::GONE,
            ErrorCode::TooManyRecoveryAttempts => StatusCode::TOO_MANY_REQUESTS,
            ErrorCode::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            // The app learns these through the browser and not as an answer.
            ErrorCode::SignInFailed
            | ErrorCode::SignInServiceUnavailable
            | ErrorCode::NoOfflineAccess
            | ErrorCode::WrongClock
            | ErrorCode::TooManySignIns => StatusCode::BAD_GATEWAY,
        };
        let protocol = (error == ErrorCode::ProtocolMismatch).then_some(PROTOCOL);
        (status, Json(ErrorBody { error, protocol })).into_response()
    }
}
