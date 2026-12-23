use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use cryterm_sync_protocol::{ErrorBody, ErrorCode, PROTOCOL};

use crate::health::describe;

/// Turns a request down. The answer tells nothing but the code.
#[derive(Debug)]
pub struct Refusal(pub ErrorCode);

impl From<sqlx::Error> for Refusal {
    fn from(error: sqlx::Error) -> Self {
        tracing::warn!("a query failed: {}", describe(&error));
        Self(ErrorCode::DatabaseUnavailable)
    }
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let Self(error) = self;
        let status = match error {
            ErrorCode::DatabaseUnavailable => StatusCode::SERVICE_UNAVAILABLE,
            ErrorCode::ProtocolMismatch => StatusCode::CONFLICT,
            ErrorCode::UnknownDevice | ErrorCode::SignedOut => StatusCode::UNAUTHORIZED,
            ErrorCode::NotApproved | ErrorCode::AlreadyApproved | ErrorCode::Removed => {
                StatusCode::FORBIDDEN
            }
        };
        let protocol = (error == ErrorCode::ProtocolMismatch).then_some(PROTOCOL);
        (status, Json(ErrorBody { error, protocol })).into_response()
    }
}
