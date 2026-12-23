use axum::{
    Json,
    extract::{FromRequest, Request},
    http::StatusCode,
};
use cryterm_sync_protocol::ErrorCode;
use serde::de::DeserializeOwned;

use crate::refusal::Refusal;

/// The JSON body of a request. Unlike [`Json`] it turns down a bad one with an
/// error code, and does not quote it.
pub struct Body<T>(pub T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequest<S> for Body<T> {
    type Rejection = Refusal;

    async fn from_request(request: Request, state: &S) -> Result<Self, Refusal> {
        match Json::from_request(request, state).await {
            Ok(Json(body)) => Ok(Self(body)),
            Err(error) if error.status() == StatusCode::PAYLOAD_TOO_LARGE => {
                Err(Refusal(ErrorCode::TooLarge))
            }
            Err(_) => Err(Refusal(ErrorCode::InvalidRequest)),
        }
    }
}
