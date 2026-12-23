use axum::Json;
use cryterm_sync_protocol::{Info, PROTOCOL, SERVICE};

/// `GET /info`, for an app of any version.
pub async fn info() -> Json<Info> {
    Json(Info {
        service: SERVICE.to_owned(),
        protocol: PROTOCOL,
        version: env!("CARGO_PKG_VERSION").to_owned(),
    })
}
