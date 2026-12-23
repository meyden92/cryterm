use std::{error::Error, io, time::Duration};

use cryterm_sync_protocol::{
    ErrorBody, ErrorCode, Info, MAX_VAULT_BODY, PROTOCOL, PROTOCOL_HEADER, SERVICE, ServerAddress,
};
use reqwest::{
    Method, RequestBuilder, Response, StatusCode,
    header::{CONTENT_TYPE, HeaderMap, HeaderValue},
    redirect::Policy,
};
use serde::{Serialize, de::DeserializeOwned};

use crate::{SyncError, Unreachable};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// How long the whole answer to a request may take.
pub const TIMEOUT: Duration = Duration::from_secs(30);

/// Checks that a Sync Server which this app can talk to answers at an address.
pub async fn probe(server: &ServerAddress) -> Result<(), SyncError> {
    let http = Http::new(server.clone())?;
    let info: Info = http
        .answer(
            http.request(Method::GET, "/info", None::<&()>)
                .timeout(TIMEOUT),
        )
        .await?;
    if info.service != SERVICE {
        return Err(SyncError::NoSyncServer);
    }
    check_protocol(info.protocol)
}

fn check_protocol(of_server: u32) -> Result<(), SyncError> {
    match of_server {
        PROTOCOL => Ok(()),
        ..PROTOCOL => Err(SyncError::UpdateServer),
        _ => Err(SyncError::UpdateApp),
    }
}

/// Requests to one Sync Server.
#[derive(Clone)]
pub struct Http {
    client: reqwest::Client,
    server: ServerAddress,
}

impl Http {
    #[expect(
        deprecated,
        reason = "ring lacks post-quantum algorithms, but the alternative is not allowed in the tree"
    )]
    pub fn new(server: ServerAddress) -> Result<Self, SyncError> {
        // Fails if it is installed already.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut headers = HeaderMap::new();
        headers.insert(PROTOCOL_HEADER, HeaderValue::from(PROTOCOL));
        let mut client = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .default_headers(headers)
            // Would take the token to another address.
            .redirect(Policy::none());
        // Only this device can be reached without encryption. Through a proxy,
        // the token would leave it in plain text.
        if server.as_str().starts_with("http://") {
            client = client.no_proxy();
        }
        // Nothing else that is set here can fail.
        let client = client
            .build()
            .map_err(|_| log(Unreachable::NoRootCertificates))?;
        Ok(Self { client, server })
    }

    pub fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<&impl Serialize>,
    ) -> RequestBuilder {
        let request = self
            .client
            .request(method, format!("{}{path}", self.server));
        match body {
            Some(body) => request
                .header(CONTENT_TYPE, "application/json")
                .body(serde_json::to_vec(body).expect("the types of the protocol have JSON")),
            None => request,
        }
    }

    /// Sends a request and reads the answer. One without a body counts as
    /// `null`.
    pub async fn answer<T: DeserializeOwned>(
        &self,
        request: RequestBuilder,
    ) -> Result<T, SyncError> {
        let response = open(request).await?;
        let status = response.status();
        let body = read(response).await?;
        if status == StatusCode::NO_CONTENT {
            return serde_json::from_str("null").map_err(|_| SyncError::NoSyncServer);
        }
        serde_json::from_slice(&body).map_err(|_| SyncError::NoSyncServer)
    }
}

/// Sends a request and returns the answer, unless it is an error.
pub async fn open(request: RequestBuilder) -> Result<Response, SyncError> {
    let response = request.send().await.map_err(unreachable)?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let body = read(response).await?;
    Err(match serde_json::from_slice(&body) {
        Ok(ErrorBody {
            error: ErrorCode::ProtocolMismatch,
            protocol: Some(protocol),
        }) => check_protocol(protocol)
            .err()
            .unwrap_or(SyncError::NoSyncServer),
        Ok(ErrorBody { error, .. }) => refused(error),
        // From a proxy that does not reach the Sync Server.
        Err(_) if status.is_server_error() => server_problem(),
        Err(_) => SyncError::NoSyncServer,
    })
}

/// Reads the body, but no more than the largest answer there is.
async fn read(mut response: Response) -> Result<Vec<u8>, SyncError> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(unreachable)? {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_VAULT_BODY {
            return Err(SyncError::NoSyncServer);
        }
    }
    Ok(body)
}

/// What an error that the Sync Server gives as its answer means for the app.
pub fn refused(error: ErrorCode) -> SyncError {
    match error {
        ErrorCode::DatabaseUnavailable => server_problem(),
        error => SyncError::Refused(error),
    }
}

fn server_problem() -> SyncError {
    log(Unreachable::ServerProblem)
}

/// Why there is no answer. The error itself would name the address.
pub fn unreachable(error: reqwest::Error) -> SyncError {
    log(if has_invalid_certificate(&error) {
        Unreachable::InvalidCertificate
    } else if error.is_timeout() {
        Unreachable::TimedOut
    } else {
        Unreachable::NoConnection
    })
}

pub fn log(reason: Unreachable) -> SyncError {
    tracing::info!("the sync server cannot be reached: {reason}");
    SyncError::Unreachable(reason)
}

fn has_invalid_certificate(error: &reqwest::Error) -> bool {
    let mut source = error.source();
    while let Some(cause) = source {
        if matches!(
            cause.downcast_ref(),
            // The second is how the operating system reports what it cannot
            // check, such as an algorithm it does not know.
            Some(rustls::Error::InvalidCertificate(_) | rustls::Error::General(_))
        ) {
            return true;
        }
        // `source` of an I/O error skips the error it was made from.
        let made_from = cause.downcast_ref().and_then(io::Error::get_ref);
        source = match made_from {
            Some(inner) => Some(inner),
            None => cause.source(),
        };
    }
    false
}
