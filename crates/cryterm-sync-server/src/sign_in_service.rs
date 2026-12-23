//! The Sign-in Service, as a client of OpenID Connect.

use std::time::Duration;

use axum::http::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use cryterm_sync_protocol::{ErrorCode, ServerAddress};
use jsonwebtoken::{
    Algorithm, DecodingKey, Validation, decode, decode_header,
    errors::ErrorKind,
    jwk::{Jwk, JwkSet},
};
use serde::{Deserialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use tokio::{
    sync::{Mutex, OnceCell},
    time::timeout,
};
use url::{Url, form_urlencoded};

use crate::{Config, refusal::Refusal};

/// Short enough that a request that is under way can end before the Sync Server
/// is killed: a refresh token whose successor is lost shuts the user out.
const TIMEOUT: Duration = Duration::from_secs(4);

/// How far the clocks of the Sync Server and the Sign-in Service may differ.
const CLOCK_TOLERANCE: f64 = 60.0;

pub struct SignInService {
    issuer: ServerAddress,
    client_id: String,
    client_secret: String,
    redirect_uri: String,
    /// Loaded with the first sign-in, so that the Sync Server starts without
    /// the Sign-in Service.
    provider: OnceCell<Provider>,
    /// Held by the request that loads it.
    loading: Mutex<()>,
}

struct Provider {
    client: reqwest::Client,
    description: Description,
    keys: Mutex<JwkSet>,
}

/// From `/.well-known/openid-configuration`
#[derive(Deserialize)]
struct Description {
    issuer: String,
    authorization_endpoint: Url,
    token_endpoint: Url,
    jwks_uri: Url,
    #[serde(default)]
    token_endpoint_auth_methods_supported: Vec<String>,
}

/// What has to be the same when the browser returns.
pub struct Attempt {
    pub state: String,
    pub nonce: String,
    pub pkce_verifier: String,
}

/// Who signed in: `iss` and `sub`.
pub struct Subject {
    pub issuer: String,
    pub subject: String,
}

#[derive(Deserialize)]
struct Tokens {
    id_token: Option<String>,
    refresh_token: Option<String>,
}

pub enum Refreshed {
    /// Without a new token the old one stays valid.
    Token(Option<String>),
    /// The Sign-in Service no longer lets the user in.
    Refused,
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    sub: String,
    iat: f64,
    nonce: Option<String>,
    auth_time: Option<f64>,
    azp: Option<String>,
}

enum TokenError {
    InvalidGrant,
    Unavailable,
}

/// Logs why the Sign-in Service cannot be used.
fn unavailable(reason: impl std::fmt::Display) -> Refusal {
    tracing::warn!("the sign-in service cannot be used: {reason}");
    Refusal(ErrorCode::SignInServiceUnavailable)
}

fn failed(reason: &str) -> Refusal {
    tracing::warn!("a sign-in failed: {reason}");
    Refusal(ErrorCode::SignInFailed)
}

impl SignInService {
    pub fn new(config: &Config) -> Self {
        Self {
            issuer: config.oidc_issuer.clone(),
            client_id: config.oidc_client_id.clone(),
            client_secret: config.oidc_client_secret.clone(),
            redirect_uri: format!("{}/sign-in/callback", config.public_url),
            provider: OnceCell::new(),
            loading: Mutex::new(()),
        }
    }

    /// The address where the user signs in. `offline_access` asks for a refresh
    /// token, which can need the consent of the user.
    pub async fn authorization_url(
        &self,
        attempt: &Attempt,
        offline_access: bool,
    ) -> Result<Url, Refusal> {
        let (scope, prompt) = if offline_access {
            ("openid offline_access", "login consent")
        } else {
            ("openid", "login")
        };
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(&attempt.pkce_verifier));
        let mut url = self
            .provider()
            .await?
            .description
            .authorization_endpoint
            .clone();
        url.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &self.client_id)
            .append_pair("redirect_uri", &self.redirect_uri)
            .append_pair("scope", scope)
            .append_pair("state", &attempt.state)
            .append_pair("nonce", &attempt.nonce)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("prompt", prompt)
            .append_pair("max_age", "0");
        Ok(url)
    }

    /// Exchanges the code of a sign-in for who the user is and the refresh
    /// token, if there is one. Both times are in seconds since 1970, by the
    /// clock of the database.
    pub async fn finish(
        &self,
        code: &str,
        attempt: &Attempt,
        started_at: f64,
        now: f64,
    ) -> Result<(Subject, Option<String>), Refusal> {
        let tokens = self
            .request_tokens(&[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", &self.redirect_uri),
                ("code_verifier", &attempt.pkce_verifier),
            ])
            .await
            .map_err(|error| match error {
                TokenError::InvalidGrant => failed("the code was refused"),
                TokenError::Unavailable => Refusal(ErrorCode::SignInServiceUnavailable),
            })?;
        let id_token = tokens
            .id_token
            .ok_or_else(|| failed("there is no ID token"))?;
        let claims = self.verify(&id_token).await?;

        if (claims.iat - now).abs() > CLOCK_TOLERANCE {
            return Err(wrong_clock());
        }
        if claims.nonce.as_ref() != Some(&attempt.nonce) {
            return Err(failed("the ID token belongs to another sign-in"));
        }
        if claims.azp.is_some_and(|client| client != self.client_id) {
            return Err(failed("the ID token was issued for another client"));
        }
        // `prompt` and `max_age` pass through the browser, so only this proves
        // that the user has just signed in.
        match claims.auth_time {
            None => return Err(failed("the ID token has no auth_time")),
            Some(time) if time < started_at - CLOCK_TOLERANCE => {
                return Err(failed("the user has not signed in anew"));
            }
            Some(_) => {}
        }
        let subject = Subject {
            issuer: claims.iss,
            subject: claims.sub,
        };
        Ok((subject, tokens.refresh_token))
    }

    /// Asks whether the user may still sign in. An error says nothing about the
    /// user and is logged.
    pub async fn refresh(&self, refresh_token: &str) -> Result<Refreshed, Refusal> {
        let tokens = self
            .request_tokens(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", refresh_token),
            ])
            .await;
        match tokens {
            Ok(tokens) => Ok(Refreshed::Token(tokens.refresh_token)),
            Err(TokenError::InvalidGrant) => Ok(Refreshed::Refused),
            Err(TokenError::Unavailable) => Err(Refusal(ErrorCode::SignInServiceUnavailable)),
        }
    }

    async fn provider(&self) -> Result<&Provider, Refusal> {
        if let Some(provider) = self.provider.get() {
            return Ok(provider);
        }
        // Without a limit, the requests would wait for all that came before
        // them while the Sign-in Service hangs.
        let _turn = timeout(TIMEOUT, self.loading.lock())
            .await
            .map_err(|_| unavailable("it takes too long to answer"))?;
        self.provider
            .get_or_try_init(|| Provider::load(&self.issuer))
            .await
    }

    async fn request_tokens(&self, fields: &[(&str, &str)]) -> Result<Tokens, TokenError> {
        let provider = self.provider().await.map_err(|_| TokenError::Unavailable)?;
        let mut request = provider
            .client
            .post(provider.description.token_endpoint.clone());
        let methods = &provider.description.token_endpoint_auth_methods_supported;
        // What a client uses unless it is set up otherwise, so some services
        // take nothing else although they list more.
        let body = if methods.is_empty() || methods.iter().any(|m| m == "client_secret_basic") {
            request = request.header(AUTHORIZATION, self.basic_credentials());
            encode_form(fields.iter().copied())
        } else {
            let credentials = [
                ("client_id", self.client_id.as_str()),
                ("client_secret", &self.client_secret),
            ];
            encode_form(fields.iter().copied().chain(credentials))
        };

        let response = request
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(ACCEPT, "application/json")
            .body(body)
            .send()
            .await
            .map_err(|error| {
                unavailable(describe(error));
                TokenError::Unavailable
            })?;
        let status = response.status();
        if status.is_success() {
            return response.json().await.map_err(|error| {
                unavailable(describe(error));
                TokenError::Unavailable
            });
        }

        #[derive(Deserialize)]
        struct Failure {
            error: String,
        }
        match response.json::<Failure>().await {
            Ok(Failure { error }) if error == "invalid_grant" => Err(TokenError::InvalidGrant),
            Ok(Failure { error }) => {
                unavailable(format!("it answered with {status} and the error {error:?}"));
                Err(TokenError::Unavailable)
            }
            Err(_) => {
                unavailable(format!("it answered with {status}"));
                Err(TokenError::Unavailable)
            }
        }
    }

    fn basic_credentials(&self) -> String {
        let encode =
            |text: &str| -> String { form_urlencoded::byte_serialize(text.as_bytes()).collect() };
        let credentials = format!(
            "{}:{}",
            encode(&self.client_id),
            encode(&self.client_secret)
        );
        format!("Basic {}", STANDARD.encode(credentials))
    }

    /// Checks signature, `iss`, `aud` and `exp`.
    async fn verify(&self, id_token: &str) -> Result<Claims, Refusal> {
        let provider = self.provider().await?;
        let header = decode_header(id_token).map_err(|_| failed("the ID token is malformed"))?;
        if matches!(
            header.alg,
            Algorithm::HS256 | Algorithm::HS384 | Algorithm::HS512
        ) {
            return Err(failed("the ID token is not signed with a public key"));
        }
        let key = provider.key(header.kid.as_deref()).await?;
        let key = DecodingKey::from_jwk(&key)
            .map_err(|_| failed("the ID token is signed with an unsupported key"))?;

        let mut validation = Validation::new(header.alg);
        validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
        validation.set_issuer(&[&provider.description.issuer]);
        validation.set_audience(&[&self.client_id]);
        match decode::<Claims>(id_token, &key, &validation) {
            Ok(token) => Ok(token.claims),
            Err(error) => Err(match error.kind() {
                ErrorKind::ExpiredSignature => wrong_clock(),
                // Would quote the claim.
                ErrorKind::Json(_) => failed("a claim of the ID token is missing or malformed"),
                _ => failed(&format!("the ID token is invalid: {error}")),
            }),
        }
    }
}

impl Provider {
    async fn load(issuer: &ServerAddress) -> Result<Self, Refusal> {
        let client = reqwest::Client::builder()
            .timeout(TIMEOUT)
            // Would take the client secret to another address.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| unavailable(describe(error)))?;
        let address = format!("{issuer}/.well-known/openid-configuration");
        let description: Description = get(&client, &address).await?;
        // The address has no slash at the end, but the issuer can have one.
        if description.issuer.trim_end_matches('/') != issuer.as_str() {
            return Err(unavailable(
                "it names another issuer than CRYTERM_OIDC_ISSUER",
            ));
        }
        for endpoint in [
            &description.authorization_endpoint,
            &description.token_endpoint,
            &description.jwks_uri,
        ] {
            let mut address = endpoint.clone();
            address.set_query(None);
            if ServerAddress::parse(address.as_str()).is_err() {
                return Err(unavailable("one of its endpoints has no https://"));
            }
        }
        let keys = get(&client, description.jwks_uri.as_str()).await?;
        Ok(Self {
            client,
            description,
            keys: Mutex::new(keys),
        })
    }

    /// The key with this ID. An unknown or missing ID loads the keys once more,
    /// because the Sign-in Service changes them from time to time.
    async fn key(&self, id: Option<&str>) -> Result<Jwk, Refusal> {
        let find = |keys: &JwkSet| match (id, keys.keys.as_slice()) {
            (Some(id), _) => keys.find(id).cloned(),
            // Only then the ID may be missing.
            (None, [only]) => Some(only.clone()),
            (None, _) => None,
        };
        let mut keys = self.keys.lock().await;
        if id.is_some()
            && let Some(key) = find(&keys)
        {
            return Ok(key);
        }
        *keys = get(&self.client, self.description.jwks_uri.as_str()).await?;
        find(&keys).ok_or_else(|| failed("the ID token is signed with an unknown key"))
    }
}

async fn get<T: DeserializeOwned>(client: &reqwest::Client, address: &str) -> Result<T, Refusal> {
    let answer = async {
        let response = client.get(address).send().await?.error_for_status()?;
        response.json().await
    };
    answer.await.map_err(|error| unavailable(describe(error)))
}

fn encode_form<'a>(fields: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields)
        .finish()
}

/// The error with its causes, which tell a refused connection from an invalid
/// certificate.
fn describe(error: reqwest::Error) -> String {
    let error = error.without_url();
    let mut text = error.to_string();
    let mut source = std::error::Error::source(&error);
    while let Some(cause) = source {
        text = format!("{text}: {cause}");
        source = cause.source();
    }
    text
}

fn wrong_clock() -> Refusal {
    tracing::warn!(
        "a sign-in failed: the clocks of this machine, of Postgres and of the sign-in service \
         differ by more than a minute"
    );
    Refusal(ErrorCode::WrongClock)
}
