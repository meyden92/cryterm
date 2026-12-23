//! Signing in: the browser goes to the Sign-in Service and back to the app,
//! which exchanges a one-time code.

use axum::{
    Json,
    extract::{Query, State, rejection::QueryRejection},
    http::{
        StatusCode,
        header::{CACHE_CONTROL, LOCATION, REFERRER_POLICY},
    },
    response::{Html, IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use cryterm_sync_protocol::{
    DeviceId, DeviceToken, ErrorCode, MAX_STATE, SignInComplete, SignInReturn, SignInStart,
    SignedIn, SigningIn, UnlockSecret, VaultId,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use url::Url;

use crate::{
    SyncServer,
    body::Body,
    random,
    refusal::{Refusal, in_time},
    sign_in_service::Attempt,
};

const MAX_SIGN_INS: i64 = 1000;
const MAX_WAITING_DEVICES: i64 = 20;

/// `GET /sign-in`
pub async fn begin(
    State(server): State<SyncServer>,
    start: Result<Query<SignInStart>, QueryRejection>,
) -> Response {
    match start {
        // Postgres takes no NUL.
        Ok(Query(start)) if start.state.len() <= MAX_STATE && !start.state.contains('\0') => {
            let port = start.port.get();
            match authorization_url(&server, &start).await {
                Ok(url) => redirect(&url),
                Err(Refusal(error)) => return_to_app(port, start.state, Err(error)),
            }
        }
        _ => page(StatusCode::BAD_REQUEST, "This link is not valid."),
    }
}

async fn authorization_url(server: &SyncServer, start: &SignInStart) -> Result<Url, Refusal> {
    if !server.is_ready() {
        return Err(Refusal(ErrorCode::DatabaseUnavailable));
    }
    let has_refresh_token = in_time(async {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (
                 SELECT FROM devices JOIN users ON users.id = user_id
                 WHERE devices.id = $1 AND refresh_token IS NOT NULL
             )",
        )
        .bind(start.device.map(|device| device.0))
        .fetch_one(server.pool())
        .await?)
    });
    let has_refresh_token: bool = has_refresh_token.await?;
    let offline_access = !has_refresh_token;

    let attempt = Attempt {
        state: random_text(),
        nonce: random_text(),
        pkce_verifier: random_text(),
    };
    let url = server
        .sign_in_service()
        .authorization_url(&attempt, offline_access)
        .await?;

    let inserted = in_time(async {
        Ok(sqlx::query(
            "INSERT INTO sign_ins
                 (id, port, app_state, challenge, device_id, nonce, pkce_verifier, offline_access)
             SELECT $1::bytea, $2::integer, $3::text, $4::bytea, $5::bytea, $6::text, $7::text,
                    $8::boolean
             WHERE (
                 SELECT count(*) FROM sign_ins WHERE started_at > now() - interval '10 minutes'
             ) < $9",
        )
        .bind(attempt.state.as_bytes())
        .bind(i32::from(start.port.get()))
        .bind(&start.state)
        .bind(start.challenge)
        .bind(start.device.map(|device| device.0))
        .bind(&attempt.nonce)
        .bind(&attempt.pkce_verifier)
        .bind(offline_access)
        .bind(MAX_SIGN_INS)
        .execute(server.pool())
        .await?)
    });
    if inserted.await?.rows_affected() == 0 {
        tracing::warn!("turned down a sign-in, because {MAX_SIGN_INS} others are open");
        return Err(Refusal(ErrorCode::TooManySignIns));
    }
    Ok(url)
}

/// The query with which the Sign-in Service sends the browser back.
#[derive(Deserialize)]
pub struct Callback {
    state: String,
    /// Missing if the sign-in failed.
    code: Option<String>,
    error: Option<String>,
}

/// A sign-in that has begun, from the table.
#[derive(sqlx::FromRow)]
struct Begun {
    port: i32,
    app_state: String,
    challenge: Vec<u8>,
    device_id: Option<[u8; 16]>,
    nonce: String,
    pkce_verifier: String,
    offline_access: bool,
    started_at: f64,
    now: f64,
}

/// `GET /sign-in/callback`
pub async fn callback(
    State(server): State<SyncServer>,
    callback: Result<Query<Callback>, QueryRejection>,
) -> Response {
    let Ok(Query(callback)) = callback else {
        return page(StatusCode::BAD_REQUEST, "This link is not valid.");
    };
    let begun = in_time(async {
        if !server.is_ready() {
            return Err(Refusal(ErrorCode::DatabaseUnavailable));
        }
        Ok(sqlx::query_as::<_, Begun>(
            // Taken out, so that a second callback cannot use the code of the
            // Sign-in Service once more: that may revoke the refresh token.
            "DELETE FROM sign_ins
             WHERE id = $1 AND user_id IS NULL
                 AND started_at > now() - interval '10 minutes'
             RETURNING port, app_state, challenge, device_id, nonce, pkce_verifier, offline_access,
                 extract(epoch FROM started_at)::float8 AS started_at,
                 extract(epoch FROM now())::float8 AS now",
        )
        .bind(callback.state.as_bytes())
        .fetch_optional(server.pool())
        .await?)
    });
    let begun = match begun.await {
        Ok(Some(begun)) => begun,
        Ok(None) => {
            return page(
                StatusCode::BAD_REQUEST,
                "This sign-in has expired. Start again in CryTerm.",
            );
        }
        Err(_) => {
            return page(
                StatusCode::SERVICE_UNAVAILABLE,
                "The sync server has a problem. Try again later.",
            );
        }
    };

    let result = finish(&server, &begun, callback).await;
    let port = u16::try_from(begun.port).expect("the table allows only ports");
    return_to_app(
        port,
        begun.app_state,
        result.map_err(|Refusal(error)| error),
    )
}

fn no_offline_access() -> Refusal {
    tracing::warn!(
        "a sign-in failed: the sign-in service gave out no refresh token. It has to allow the \
         scope offline_access for this client"
    );
    Refusal(ErrorCode::NoOfflineAccess)
}

/// Finds out who signed in and returns the one-time code for the app.
async fn finish(
    server: &SyncServer,
    begun: &Begun,
    Callback { state, code, error }: Callback,
) -> Result<String, Refusal> {
    let Some(code) = code else {
        // The error passed through the browser, so it is not logged.
        if begun.offline_access && error.as_deref() == Some("invalid_scope") {
            return Err(no_offline_access());
        }
        tracing::info!("a sign-in was turned down or cancelled at the sign-in service");
        return Err(Refusal(ErrorCode::SignInFailed));
    };
    let attempt = Attempt {
        state,
        nonce: begun.nonce.clone(),
        pkce_verifier: begun.pkce_verifier.clone(),
    };
    let (subject, refresh_token) = server
        .sign_in_service()
        .finish(&code, &attempt, begun.started_at, begun.now)
        .await?;
    if begun.offline_access && refresh_token.is_none() {
        return Err(no_offline_access());
    }

    let code_for_app = random_text();
    let recorded = in_time(async {
        let mut transaction = server.pool().begin().await?;
        // Only a refresh token ends a block, because without one nobody would
        // check the user again.
        let user: i64 = sqlx::query_scalar(
            "INSERT INTO users (issuer, subject, refresh_token) VALUES ($1, $2, $3)
             ON CONFLICT (issuer, subject) DO UPDATE SET
                 refresh_token = COALESCE(EXCLUDED.refresh_token, users.refresh_token),
                 blocked = users.blocked AND EXCLUDED.refresh_token IS NULL,
                 checked_at = now()
             RETURNING id",
        )
        .bind(&subject.issuer)
        .bind(&subject.subject)
        .bind(refresh_token)
        .fetch_one(&mut *transaction)
        .await?;
        sqlx::query(
            "INSERT INTO sign_ins
                 (id, port, app_state, challenge, device_id, nonce, pkce_verifier, offline_access,
                  user_id, code_hash, code_issued_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, now())",
        )
        .bind(attempt.state.as_bytes())
        .bind(begun.port)
        .bind(&begun.app_state)
        .bind(&begun.challenge)
        .bind(begun.device_id)
        .bind(&begun.nonce)
        .bind(&begun.pkce_verifier)
        .bind(begun.offline_access)
        .bind(user)
        .bind(Sha256::digest(&code_for_app).as_slice())
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(())
    });
    recorded.await?;
    Ok(code_for_app)
}

/// `POST /sign-in/complete`
pub async fn complete(
    State(server): State<SyncServer>,
    Body(request): Body<SignInComplete>,
) -> Result<Json<SignedIn>, Refusal> {
    let signed_in = in_time(async {
        // On its own, so that the code is used up whatever follows.
        let used: Option<(i64, Option<[u8; 16]>, bool)> = sqlx::query_as(
            "DELETE FROM sign_ins USING users
             WHERE code_hash = $1 AND challenge = $2 AND users.id = user_id
                 AND code_issued_at > now() - interval '60 seconds'
             RETURNING user_id, device_id, blocked",
        )
        .bind(Sha256::digest(&request.code).as_slice())
        .bind(Sha256::digest(&request.verifier).as_slice())
        .fetch_optional(server.pool())
        .await?;
        let Some((user, begun_for, blocked)) = used else {
            return Err(Refusal(ErrorCode::InvalidCode));
        };
        if blocked {
            return Err(Refusal(ErrorCode::SignedOut));
        }
        match request.device {
            // A sign-in that began for a known device can have come without a
            // refresh token, and then nobody would check the user.
            SigningIn::New {
                id,
                public_key,
                unlock_secret,
            } if begun_for.is_none() => {
                register(&server, user, id, public_key.0, &unlock_secret).await
            }
            SigningIn::Known { id } if begun_for == Some(id.0) => unlock(&server, user, id).await,
            _ => Err(Refusal(ErrorCode::InvalidRequest)),
        }
    });
    signed_in.await.map(Json)
}

async fn register(
    server: &SyncServer,
    user: i64,
    id: DeviceId,
    public_key: [u8; 32],
    unlock_secret: &UnlockSecret,
) -> Result<SignedIn, Refusal> {
    let mut transaction = server.pool().begin().await?;
    // One after the other for each user, so that the count stays right.
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(user)
        .execute(&mut *transaction)
        .await?;
    let waiting: i64 =
        sqlx::query_scalar("SELECT count(*) FROM devices WHERE user_id = $1 AND state = 'waiting'")
            .bind(user)
            .fetch_one(&mut *transaction)
            .await?;
    if waiting >= MAX_WAITING_DEVICES {
        return Err(Refusal(ErrorCode::TooManyDevices));
    }

    let token = DeviceToken::new(random());
    let inserted = sqlx::query(
        "INSERT INTO devices (id, user_id, public_key, token_hash, unlock_secret)
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT (id) DO NOTHING",
    )
    .bind(id.0)
    .bind(user)
    .bind(public_key)
    .bind(Sha256::digest(token.expose()).as_slice())
    .bind(unlock_secret.expose())
    .execute(&mut *transaction)
    .await?;
    if inserted.rows_affected() == 0 {
        return Err(Refusal(ErrorCode::DeviceExists));
    }
    let vault: Option<[u8; 16]> =
        sqlx::query_scalar("SELECT vault_id FROM vaults WHERE user_id = $1")
            .bind(user)
            .fetch_optional(&mut *transaction)
            .await?;
    transaction.commit().await?;
    Ok(SignedIn::Waiting {
        token,
        vault: vault.map(VaultId),
    })
}

/// Gives out the unlock secret of a known device, but never a token: whoever
/// controls the Sign-in Service could otherwise pose as an approved device.
async fn unlock(server: &SyncServer, user: i64, id: DeviceId) -> Result<SignedIn, Refusal> {
    let device: Option<(i64, Option<[u8; 32]>)> =
        sqlx::query_as("SELECT user_id, unlock_secret FROM devices WHERE id = $1")
            .bind(id.0)
            .fetch_optional(server.pool())
            .await?;
    let Some((owner, unlock_secret)) = device else {
        return Err(Refusal(ErrorCode::UnknownDevice));
    };
    if owner != user {
        return Err(Refusal(ErrorCode::WrongUser));
    }
    // Only a removed device has none.
    let Some(unlock_secret) = unlock_secret else {
        return Ok(SignedIn::Removed);
    };
    sqlx::query("UPDATE devices SET signed_in_at = now() WHERE id = $1")
        .bind(id.0)
        .execute(server.pool())
        .await?;
    Ok(SignedIn::Unlock {
        unlock_secret: UnlockSecret::new(unlock_secret),
    })
}

/// Sends the browser to the app, with a one-time code or an error.
fn return_to_app(port: u16, state: String, result: Result<String, ErrorCode>) -> Response {
    let query = match result {
        Ok(code) => SignInReturn {
            state,
            code: Some(code),
            error: None,
        },
        Err(error) => SignInReturn {
            state,
            code: None,
            error: Some(error),
        },
    };
    let mut url = Url::parse("http://127.0.0.1/signed-in").expect("a valid address");
    url.set_port(Some(port)).expect("the address takes a port");
    url.set_query(Some(&query.to_query()));
    redirect(&url)
}

fn redirect(url: &Url) -> Response {
    let headers = [
        (LOCATION, url.as_str()),
        (CACHE_CONTROL, "no-store"),
        (REFERRER_POLICY, "no-referrer"),
    ];
    (StatusCode::SEE_OTHER, headers).into_response()
}

/// For the browser, when the app cannot be told.
fn page(status: StatusCode, text: &str) -> Response {
    let html = format!(
        "<!DOCTYPE html><html lang=\"en\"><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width\"><title>CryTerm</title>\
         <p>{text}</p></html>"
    );
    (status, Html(html)).into_response()
}

/// 256 random bits that need no escaping in a URL.
fn random_text() -> String {
    URL_SAFE_NO_PAD.encode(random::<32>())
}
