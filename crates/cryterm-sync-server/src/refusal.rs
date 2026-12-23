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

/// Gives up on queries that Postgres does not answer in time. The pool alone
/// would wait 30 s for a connection.
pub async fn in_time<T>(queries: impl Future<Output = Result<T, Refusal>>) -> Result<T, Refusal> {
    timeout(DATABASE_TIMEOUT, queries)
        .await
        .unwrap_or_else(|_| {
            tracing::warn!("no answer from Postgres within {DATABASE_TIMEOUT:?}");
            Err(Refusal(ErrorCode::DatabaseUnavailable))
        })
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let Self(error) = self;
        let status = match error {
            ErrorCode::DatabaseUnavailable => StatusCode::SERVICE_UNAVAILABLE,
            ErrorCode::ProtocolMismatch | ErrorCode::DeviceExists => StatusCode::CONFLICT,
            ErrorCode::UnknownDevice | ErrorCode::SignedOut => StatusCode::UNAUTHORIZED,
            ErrorCode::NotApproved
            | ErrorCode::AlreadyApproved
            | ErrorCode::Removed
            | ErrorCode::WrongUser
            | ErrorCode::TooManyDevices => StatusCode::FORBIDDEN,
            ErrorCode::InvalidRequest | ErrorCode::InvalidCode => StatusCode::BAD_REQUEST,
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
