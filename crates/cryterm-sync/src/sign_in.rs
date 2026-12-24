use std::{collections::HashMap, net::Ipv4Addr, time::Duration};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use cryterm_sync_protocol::{
    DeviceId, ErrorCode, PublicKey, ServerAddress, SignInComplete, SignInReturn, SignInStart,
    SignedIn, SigningIn, UnlockSecret,
};
use cryterm_vault::DeviceKeys;
use futures_util::{StreamExt, stream::FuturesUnordered};
use reqwest::Method;
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::{Instant, sleep, timeout, timeout_at},
};
use url::Url;

use crate::{
    SyncError,
    http::{Http, TIMEOUT, refused},
};

/// How long the user may take in the browser. The Sync Server does not wait
/// longer either.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// How long a program may take to send its request to the local port.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// The longest request that is read at the local port.
const MAX_REQUEST: u64 = 16 * 1024;

/// The most programs that may be connected to the local port at once.
const MAX_CONNECTIONS: usize = 16;

/// Why somebody signs in.
pub enum SignInFor {
    /// The device is not known to the Sync Server and will wait for its
    /// approval.
    NewDevice {
        id: DeviceId,
        public_key: PublicKey,
        unlock_secret: UnlockSecret,
    },
    /// The known device wants its unlock secret back.
    Unlocking { id: DeviceId },
}

impl SignInFor {
    pub fn new_device(keys: &DeviceKeys) -> Self {
        Self::NewDevice {
            id: keys.id,
            public_key: keys.private_key.public_key(),
            unlock_secret: keys.unlock_secret.clone(),
        }
    }
}

/// Signing in through the browser. Dropping it cancels and closes the local
/// port.
pub struct SignIn {
    http: Http,
    /// Where the browser returns to.
    listener: TcpListener,
    browser_url: String,
    state: String,
    verifier: String,
    device: SigningIn,
    deadline: Instant,
}

impl SignIn {
    pub async fn start(server: ServerAddress, device: SignInFor) -> Result<Self, SyncError> {
        // Only fails if the machine has no free port.
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(|error| {
                tracing::warn!("cannot wait for the browser: {error}");
                SyncError::Cancelled
            })?;
        let port = listener.local_addr().expect("the port is known").port();
        let (state, verifier) = (random_text(), random_text());
        let (device, known) = match device {
            SignInFor::NewDevice {
                id,
                public_key,
                unlock_secret,
            } => {
                let new = SigningIn::New {
                    id,
                    public_key,
                    unlock_secret,
                };
                (new, None)
            }
            SignInFor::Unlocking { id } => (SigningIn::Known { id }, Some(id)),
        };
        let start = SignInStart {
            challenge: Sha256::digest(&verifier).into(),
            port: port.try_into().expect("a bound port is not 0"),
            state: state.clone(),
            device: known,
        };
        Ok(Self {
            browser_url: format!("{server}/sign-in?{}", start.to_query()),
            http: Http::new(server)?,
            listener,
            state,
            verifier,
            device,
            deadline: Instant::now() + SIGN_IN_TIMEOUT,
        })
    }

    /// The address to open in the browser.
    pub fn browser_url(&self) -> &str {
        &self.browser_url
    }

    /// Waits until the browser returns and completes the sign-in.
    pub async fn finish(self) -> Result<SignedIn, SyncError> {
        let returned = timeout_at(self.deadline, self.returned())
            .await
            .map_err(|_| SyncError::Expired)?;
        // The browser is done.
        drop(self.listener);
        let code = match returned {
            SignInReturn {
                code: Some(code),
                error: None,
                ..
            } => code,
            SignInReturn {
                error: Some(error), ..
            } if error != ErrorCode::SignInFailed => return Err(refused(error)),
            _ => return Err(SyncError::Cancelled),
        };
        let complete = SignInComplete {
            code,
            verifier: self.verifier,
            device: self.device,
        };
        let request = self
            .http
            .request(Method::POST, "/sign-in/complete", Some(&complete));
        self.http.answer(request.timeout(TIMEOUT)).await
    }

    /// What the browser brings back. Any program on this machine can connect as
    /// well, so everything without the right `state` is ignored.
    async fn returned(&self) -> SignInReturn {
        let mut connections = FuturesUnordered::new();
        loop {
            tokio::select! {
                accepted = self.listener.accept(), if connections.len() < MAX_CONNECTIONS => {
                    match accepted {
                        Ok((stream, _)) => {
                            connections.push(timeout(REQUEST_TIMEOUT, self.answer(stream)));
                        }
                        // Such as too many open files, which lasts for a while.
                        Err(_) => sleep(Duration::from_millis(100)).await,
                    }
                }
                Some(returned) = connections.next() => {
                    if let Ok(Some(returned)) = returned {
                        return returned;
                    }
                }
            }
        }
    }

    async fn answer(&self, mut stream: TcpStream) -> Option<SignInReturn> {
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut limited = (&mut stream).take(MAX_REQUEST - request.len() as u64);
            if limited.read_buf(&mut request).await.ok()? == 0 {
                return None;
            }
        }
        let returned = self.parse(&request);
        let (status, text) = match &returned {
            // The Sync Server may still turn it down.
            Some(SignInReturn { code: Some(_), .. }) => (
                "200 OK",
                "You can close this window and go back to CryTerm.",
            ),
            Some(_) => (
                "200 OK",
                "Signing in did not work. You can close this window and go back to CryTerm.",
            ),
            None => ("404 Not Found", "There is nothing here."),
        };
        let page = format!(
            "<!DOCTYPE html><html lang=\"en\"><meta charset=\"utf-8\"><title>CryTerm</title>\
             <p>{text}</p></html>"
        );
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n\
             Content-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{page}",
            page.len()
        );
        // The sign-in goes on even if the browser is gone already.
        let _ = stream.write_all(response.as_bytes()).await;
        let _ = stream.shutdown().await;
        returned
    }

    /// Reads `GET /signed-in?…` with the right `state`.
    fn parse(&self, request: &[u8]) -> Option<SignInReturn> {
        let request = str::from_utf8(request).ok()?;
        let (target, _) = request.strip_prefix("GET ")?.split_once(" HTTP/1.")?;
        let url = Url::parse("http://127.0.0.1").ok()?.join(target).ok()?;
        if url.path() != "/signed-in" {
            return None;
        }
        let query: HashMap<_, _> = url.query_pairs().collect();
        let returned = serde_json::to_value(query).ok()?;
        serde_json::from_value(returned)
            .ok()
            .filter(|returned: &SignInReturn| returned.state == self.state)
    }
}

/// 256 random bits that need no escaping in a URL.
fn random_text() -> String {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).expect("the operating system has randomness");
    URL_SAFE_NO_PAD.encode(bytes)
}
