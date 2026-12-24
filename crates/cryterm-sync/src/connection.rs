use std::{net::SocketAddr, time::Duration};

use cryterm_sync_protocol::{DeviceToken, Event, KEEP_ALIVE, ServerAddress};
use reqwest::{
    Method, Response,
    header::{AUTHORIZATION, HeaderValue},
};
use serde::{Serialize, de::DeserializeOwned};
use tokio::time::{Instant, timeout, timeout_at};
use zeroize::Zeroizing;

use crate::{
    SyncError, Unreachable,
    http::{Http, TIMEOUT, log, open, unreachable},
};

/// How long the answer to a request that carries the Vault may take.
const VAULT_TIMEOUT: Duration = Duration::from_secs(120);

/// How long an event connection may be silent before it counts as broken.
const SILENCE: Duration = KEEP_ALIVE.saturating_mul(3);

/// The longest line of an event connection. Events only have IDs.
const MAX_LINE: usize = 4096;

/// What a device that has signed in uses to talk to the Sync Server.
#[derive(Clone)]
pub struct Connection {
    http: Http,
    authorization: HeaderValue,
}

impl Connection {
    pub fn new(server: ServerAddress, token: DeviceToken) -> Result<Self, SyncError> {
        let bearer = Zeroizing::new(format!("Bearer {}", token.encode().as_str()));
        let mut authorization = HeaderValue::from_str(&bearer).expect("Base64 fits a header");
        authorization.set_sensitive(true);
        Ok(Self {
            http: Http::new(server)?,
            authorization,
        })
    }

    /// Sends a request, such as `GET` with the path `/devices`. For an answer
    /// without a body use `()`, and an [`Option`] if there may be none.
    pub async fn send<B: Serialize, R: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<&B>,
    ) -> Result<R, SyncError> {
        let timeout = if path.starts_with("/vault") {
            VAULT_TIMEOUT
        } else {
            TIMEOUT
        };
        let request = self
            .http
            .request(method, path, body)
            .header(AUTHORIZATION, self.authorization.clone())
            .timeout(timeout);
        self.http.answer(request).await
    }

    /// Connects to the events of the user. Whatever happened before has to be
    /// fetched afterwards.
    pub async fn events(&self) -> Result<Events, SyncError> {
        let request = self
            .http
            .request(Method::GET, "/events", None::<&()>)
            .header(AUTHORIZATION, self.authorization.clone());
        let response = timeout(TIMEOUT, open(request))
            .await
            .unwrap_or_else(|_| Err(log(Unreachable::TimedOut)))?;
        Ok(Events {
            response,
            buffer: Vec::new(),
            last_heard: Instant::now(),
        })
    }
}

/// An open event connection.
pub struct Events {
    response: Response,
    /// What has arrived of the lines that are not read yet.
    buffer: Vec<u8>,
    last_heard: Instant,
}

impl Events {
    /// The Sync Server, or the proxy on the way there.
    pub fn peer(&self) -> Option<SocketAddr> {
        self.response.remote_addr()
    }

    /// Waits for the next event. After an error the connection is of no use any
    /// more. Nothing is lost if the caller stops waiting.
    pub async fn next(&mut self) -> Result<Event, SyncError> {
        loop {
            while let Some(end) = self.buffer.iter().position(|&byte| byte == b'\n') {
                let line: Vec<u8> = self.buffer.drain(..=end).collect();
                // Everything else is a sign of life or the end of an event.
                if let Some(json) = line.strip_prefix(b"data:") {
                    return serde_json::from_slice(json).map_err(|_| SyncError::NoSyncServer);
                }
            }
            if self.buffer.len() > MAX_LINE {
                return Err(SyncError::NoSyncServer);
            }
            let chunk = timeout_at(self.last_heard + SILENCE, self.response.chunk())
                .await
                .map_err(|_| log(Unreachable::TimedOut))?
                .map_err(unreachable)?
                .ok_or_else(|| log(Unreachable::NoConnection))?;
            self.last_heard = Instant::now();
            self.buffer.extend_from_slice(&chunk);
        }
    }
}
