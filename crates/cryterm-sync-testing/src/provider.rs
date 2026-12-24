use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    extract::{Query, RawQuery, State},
    http::{HeaderMap, StatusCode, header::AUTHORIZATION},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode, jwk::Jwk};
use ring::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{net::TcpListener, task::JoinHandle, time::sleep};
use url::{Url, form_urlencoded};

use crate::{CLIENT_ID, CLIENT_SECRET, Relay, random};

/// A Sign-in Service that asks for no password. It speaks as much OpenID
/// Connect as the Sync Server needs, and is strict about that.
pub struct TestProvider {
    address: SocketAddr,
    service: Arc<Service>,
    task: JoinHandle<()>,
    task_address: SocketAddr,
    /// In front of the task, unless the provider is unreachable.
    relay: Option<Relay>,
}

/// What a provider can do wrong when somebody signs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Misbehavior {
    /// Lets the user in with a sign-in from an hour ago.
    OldSignIn,
    NoAuthTime,
    /// Signs with another key than the one it publishes.
    WrongSignature,
    /// Signs with the client secret, which is no proof of who signed.
    SymmetricSignature,
    WrongNonce,
    WrongIssuer,
    WrongAudience,
    WrongAuthorizedParty,
    /// Its clock is 10 minutes ahead.
    ClockAhead,
    /// Its clock is 10 minutes behind.
    ClockBehind,
    /// Its clock is so far behind that its tokens have expired.
    Expired,
    NoRefreshToken,
    /// Turns the scope `offline_access` down.
    NoOfflineScope,
    /// Does not say which key it signed with, which is allowed with only one.
    NoKeyId,
    /// Takes 3 s to describe itself, and 3 s more for its keys.
    Slow,
}

struct Service {
    url: String,
    state: Mutex<ProviderState>,
}

struct ProviderState {
    /// Who signs in next. `None` lets the browser choose.
    subject: Option<String>,
    blocked: HashSet<String>,
    misbehavior: Option<Misbehavior>,
    only_post_credentials: bool,
    key: Key,
    codes: HashMap<String, Grant>,
    refresh_tokens: HashMap<String, String>,
}

struct Key {
    id: String,
    key: EncodingKey,
}

struct Grant {
    subject: String,
    redirect_uri: String,
    nonce: String,
    challenge: String,
    offline_access: bool,
}

impl TestProvider {
    pub async fn start() -> Self {
        Self::start_at("127.0.0.1:0".parse().unwrap()).await
    }

    pub async fn start_at(address: SocketAddr) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let task_address = listener.local_addr().unwrap();
        let relay = Relay::start(address, task_address).await;
        let address = relay.address;
        let service = Arc::new(Service {
            url: format!("http://{address}"),
            state: Mutex::new(ProviderState {
                subject: None,
                blocked: HashSet::new(),
                misbehavior: None,
                only_post_credentials: false,
                key: Key::generate(),
                codes: HashMap::new(),
                refresh_tokens: HashMap::new(),
            }),
        });
        let router = Router::new()
            .route("/.well-known/openid-configuration", get(description))
            .route("/keys", get(keys))
            .route("/authorize", get(authorize))
            .route("/token", post(token))
            .with_state(service.clone());
        let task = tokio::spawn(async move {
            axum::serve(listener, router)
                .await
                .expect("the provider runs");
        });
        Self {
            address,
            service,
            task,
            task_address,
            relay: Some(relay),
        }
    }

    pub fn url(&self) -> String {
        self.service.url.clone()
    }

    /// Everyone who signs in from now on is this user. Before the first call
    /// the browser shows a page to choose.
    pub fn sign_in_as(&self, subject: &str) {
        self.service.state().subject = Some(subject.to_owned());
    }

    /// No longer lets the user in.
    pub fn block(&self, subject: &str) {
        self.service.state().blocked.insert(subject.to_owned());
    }

    pub fn unblock(&self, subject: &str) {
        self.service.state().blocked.remove(subject);
    }

    /// From now on, or with `None` no longer.
    pub fn misbehave(&self, misbehavior: impl Into<Option<Misbehavior>>) {
        self.service.state().misbehavior = misbehavior.into();
    }

    /// Takes the client secret only in the body.
    pub fn take_only_post_credentials(&self) {
        self.service.state().only_post_credentials = true;
    }

    /// Signs with a new key from now on, and publishes only that.
    pub fn change_key(&self) {
        self.service.state().key = Key::generate();
    }

    /// Whether anything answers. Otherwise open connections are closed and new
    /// ones refused.
    pub async fn set_reachable(&mut self, reachable: bool) {
        match self.relay.take() {
            None if reachable => {
                self.relay = Some(Relay::start(self.address, self.task_address).await);
            }
            Some(relay) if !reachable => relay.stop().await,
            unchanged => self.relay = unchanged,
        }
    }
}

impl Drop for TestProvider {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Key {
    fn generate() -> Self {
        let key =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
                .expect("a key");
        Self {
            id: random_text(),
            key: EncodingKey::from_ec_der(key.as_ref()),
        }
    }
}

impl Service {
    fn state(&self) -> MutexGuard<'_, ProviderState> {
        self.state.lock().unwrap()
    }

    async fn wait_if_slow(&self) {
        let is_slow = self.state().misbehavior == Some(Misbehavior::Slow);
        if is_slow {
            sleep(Duration::from_secs(3)).await;
        }
    }

    /// Unlike the address in the configuration it has a slash at the end, as
    /// with some real providers.
    fn issuer(&self) -> String {
        format!("{}/", self.url)
    }
}

async fn description(State(service): State<Arc<Service>>) -> Json<Value> {
    service.wait_if_slow().await;
    let mut methods = vec!["client_secret_post"];
    if !service.state().only_post_credentials {
        methods.push("client_secret_basic");
    }
    let url = &service.url;
    Json(json!({
        "issuer": service.issuer(),
        "authorization_endpoint": format!("{url}/authorize"),
        "token_endpoint": format!("{url}/token"),
        "jwks_uri": format!("{url}/keys"),
        "token_endpoint_auth_methods_supported": methods,
    }))
}

async fn keys(State(service): State<Arc<Service>>) -> Json<Value> {
    service.wait_if_slow().await;
    let state = service.state();
    let mut jwk = Jwk::from_encoding_key(&state.key.key, Algorithm::ES256).expect("a public key");
    if state.misbehavior == Some(Misbehavior::NoKeyId) {
        return Json(json!({ "keys": [jwk] }));
    }
    jwk.common.key_id = Some(state.key.id.clone());
    // A key of an unknown type must not get in the way.
    Json(json!({ "keys": [{ "kty": "future", "kid": "other" }, jwk] }))
}

async fn authorize(
    State(service): State<Arc<Service>>,
    RawQuery(raw_query): RawQuery,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let field = |name: &str| query.get(name).cloned().unwrap_or_default();
    let has = |name: &str, word: &str| field(name).split(' ').any(|part| part == word);
    let offline_access = has("scope", "offline_access");
    let is_complete = field("response_type") == "code"
        && field("client_id") == CLIENT_ID
        && field("code_challenge_method") == "S256"
        && has("scope", "openid")
        && has("prompt", "login")
        // OpenID Connect asks for the consent of the user.
        && has("prompt", "consent") == offline_access
        && field("max_age") == "0"
        && !field("state").is_empty()
        && !field("nonce").is_empty();
    let Ok(mut return_to) = Url::parse(&field("redirect_uri")) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if !is_complete {
        return StatusCode::BAD_REQUEST.into_response();
    }

    let mut state = service.state();
    let Some(subject) = state.subject.clone().or(query.get("subject").cloned()) else {
        return choose(&raw_query.unwrap_or_default()).into_response();
    };
    let error = if state.blocked.contains(&subject) {
        Some("access_denied")
    } else if offline_access && state.misbehavior == Some(Misbehavior::NoOfflineScope) {
        Some("invalid_scope")
    } else {
        None
    };
    if let Some(error) = error {
        return_to
            .query_pairs_mut()
            .append_pair("state", &field("state"))
            .append_pair("error", error);
        return Redirect::to(return_to.as_str()).into_response();
    }
    let code = random_text();
    return_to
        .query_pairs_mut()
        .append_pair("state", &field("state"))
        .append_pair("code", &code);
    let grant = Grant {
        subject,
        redirect_uri: field("redirect_uri"),
        nonce: field("nonce"),
        challenge: field("code_challenge"),
        offline_access,
    };
    state.codes.insert(code, grant);
    Redirect::to(return_to.as_str()).into_response()
}

/// The page on which the browser chooses who signs in.
fn choose(query: &str) -> Html<String> {
    let query = query.replace('&', "&amp;").replace('"', "&quot;");
    Html(format!(
        "<!DOCTYPE html><html lang=\"en\"><meta charset=\"utf-8\"><title>Test sign-in</title>\
         <h1>Test sign-in</h1>\
         <p><a href=\"/authorize?{query}&amp;subject=alice\">Sign in as Alice</a></p>\
         <p><a href=\"/authorize?{query}&amp;subject=bob\">Sign in as Bob</a></p></html>"
    ))
}

async fn token(State(service): State<Arc<Service>>, headers: HeaderMap, body: String) -> Response {
    let fields: HashMap<String, String> = form_urlencoded::parse(body.as_bytes())
        .into_owned()
        .collect();
    let field = |name: &str| fields.get(name).map(String::as_str).unwrap_or_default();
    let refuse =
        |status: StatusCode, error: &str| (status, Json(json!({ "error": error }))).into_response();

    let mut state = service.state();
    let basic = STANDARD.encode(format!("{CLIENT_ID}:{CLIENT_SECRET}"));
    let has_basic = headers
        .get(AUTHORIZATION)
        .is_some_and(|value| value.as_bytes() == format!("Basic {basic}").as_bytes());
    let has_post = field("client_id") == CLIENT_ID && field("client_secret") == CLIENT_SECRET;
    // Like services that take only what the client is set up for.
    let has_credentials = if state.only_post_credentials {
        has_post
    } else {
        has_basic
    };
    if !has_credentials {
        return refuse(StatusCode::UNAUTHORIZED, "invalid_client");
    }

    let (subject, id_token, offline_access) = match field("grant_type") {
        "authorization_code" => {
            let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(field("code_verifier")));
            let Some(grant) = state.codes.remove(field("code")).filter(|grant| {
                grant.challenge == challenge && grant.redirect_uri == field("redirect_uri")
            }) else {
                return refuse(StatusCode::BAD_REQUEST, "invalid_grant");
            };
            let id_token = id_token(&service.issuer(), &state, &grant);
            (grant.subject, Some(id_token), grant.offline_access)
        }
        // Each refresh token works once.
        "refresh_token" => match state.refresh_tokens.remove(field("refresh_token")) {
            Some(subject) => (subject, None, true),
            None => return refuse(StatusCode::BAD_REQUEST, "invalid_grant"),
        },
        _ => return refuse(StatusCode::BAD_REQUEST, "unsupported_grant_type"),
    };
    if state.blocked.contains(&subject) {
        return refuse(StatusCode::BAD_REQUEST, "invalid_grant");
    }

    let mut answer = json!({ "access_token": random_text(), "token_type": "Bearer" });
    if let Some(id_token) = id_token {
        answer["id_token"] = id_token.into();
    }
    if offline_access && state.misbehavior != Some(Misbehavior::NoRefreshToken) {
        let refresh_token = random_text();
        answer["refresh_token"] = refresh_token.clone().into();
        state.refresh_tokens.insert(refresh_token, subject);
    }
    Json(answer).into_response()
}

fn id_token(issuer: &str, state: &ProviderState, grant: &Grant) -> String {
    let misbehavior = state.misbehavior;
    let is = |other| misbehavior == Some(other);
    let real_time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("a time after 1970")
        .as_secs();
    let now = match misbehavior {
        Some(Misbehavior::ClockAhead) => real_time + 600,
        Some(Misbehavior::ClockBehind) => real_time - 600,
        Some(Misbehavior::Expired) => real_time - 7200,
        _ => real_time,
    };
    let mut claims = json!({
        "iss": issuer,
        "sub": grant.subject,
        "aud": CLIENT_ID,
        "iat": now,
        "exp": now + 3600,
        "auth_time": now,
        "nonce": grant.nonce,
    });
    match misbehavior {
        Some(Misbehavior::OldSignIn) => claims["auth_time"] = (now - 3600).into(),
        Some(Misbehavior::NoAuthTime) => {
            claims.as_object_mut().unwrap().remove("auth_time");
        }
        Some(Misbehavior::WrongNonce) => claims["nonce"] = "other".into(),
        Some(Misbehavior::WrongIssuer) => claims["iss"] = "https://other.example.org".into(),
        Some(Misbehavior::WrongAudience) => claims["aud"] = "other".into(),
        Some(Misbehavior::WrongAuthorizedParty) => {
            claims["aud"] = json!([CLIENT_ID, "other"]);
            claims["azp"] = "other".into();
        }
        _ => {}
    }

    let algorithm = if is(Misbehavior::SymmetricSignature) {
        Algorithm::HS256
    } else {
        Algorithm::ES256
    };
    let mut header = Header::new(algorithm);
    header.kid = (!is(Misbehavior::NoKeyId)).then(|| state.key.id.clone());
    let token = if is(Misbehavior::SymmetricSignature) {
        let secret = EncodingKey::from_secret(CLIENT_SECRET.as_bytes()).expect("a key");
        encode(&header, &claims, &secret)
    } else if is(Misbehavior::WrongSignature) {
        encode(&header, &claims, &Key::generate().key)
    } else {
        encode(&header, &claims, &state.key.key)
    };
    token.expect("a signed token")
}

fn random_text() -> String {
    URL_SAFE_NO_PAD.encode(random::<32>())
}
