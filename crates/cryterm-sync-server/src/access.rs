//! Who sends a request, and whether the state of their device allows it. No
//! other place decides this.

use axum::{
    extract::{FromRequestParts, Path},
    http::{HeaderMap, header::AUTHORIZATION, request::Parts},
};
use cryterm_sync_protocol::{DeviceId, DeviceState, DeviceToken, ErrorCode};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, Postgres, Transaction};

use crate::{
    SyncServer,
    refusal::{Refusal, in_time},
};

/// A user in the database of this Sync Server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UserId(pub i64);

/// A device that signed in and was not approved yet.
#[derive(Clone, Copy, Debug)]
pub struct Waiting {
    pub user: UserId,
    pub device: DeviceId,
}

/// A device that may have the Vault.
#[derive(Clone, Copy, Debug)]
pub struct Approved {
    pub user: UserId,
    pub device: DeviceId,
}

/// A device that waits for its approval or has it.
#[derive(Clone, Copy, Debug)]
pub struct NotRemoved {
    pub user: UserId,
    pub device: DeviceId,
    pub state: DeviceState,
}

/// A device in any state, even a removed one.
#[derive(Clone, Copy, Debug)]
pub struct AnyDevice {
    pub user: UserId,
    pub device: DeviceId,
    pub state: DeviceState,
}

impl FromRequestParts<SyncServer> for Waiting {
    type Rejection = Refusal;

    async fn from_request_parts(parts: &mut Parts, server: &SyncServer) -> Result<Self, Refusal> {
        let allowed = |state| match state {
            DeviceState::Waiting => Ok(()),
            DeviceState::Approved => Err(ErrorCode::AlreadyApproved),
            DeviceState::Removed => Err(ErrorCode::Removed),
        };
        let AnyDevice { user, device, .. } = identify(&parts.headers, server, allowed).await?;
        Ok(Self { user, device })
    }
}

impl FromRequestParts<SyncServer> for Approved {
    type Rejection = Refusal;

    async fn from_request_parts(parts: &mut Parts, server: &SyncServer) -> Result<Self, Refusal> {
        let allowed = |state| match state {
            DeviceState::Approved => Ok(()),
            DeviceState::Waiting => Err(ErrorCode::NotApproved),
            DeviceState::Removed => Err(ErrorCode::Removed),
        };
        let AnyDevice { user, device, .. } = identify(&parts.headers, server, allowed).await?;
        Ok(Self { user, device })
    }
}

impl FromRequestParts<SyncServer> for NotRemoved {
    type Rejection = Refusal;

    async fn from_request_parts(parts: &mut Parts, server: &SyncServer) -> Result<Self, Refusal> {
        let allowed = |state| match state {
            DeviceState::Waiting | DeviceState::Approved => Ok(()),
            DeviceState::Removed => Err(ErrorCode::Removed),
        };
        let AnyDevice {
            user,
            device,
            state,
        } = identify(&parts.headers, server, allowed).await?;
        Ok(Self {
            user,
            device,
            state,
        })
    }
}

impl FromRequestParts<SyncServer> for AnyDevice {
    type Rejection = Refusal;

    async fn from_request_parts(parts: &mut Parts, server: &SyncServer) -> Result<Self, Refusal> {
        identify(&parts.headers, server, |_| Ok(())).await
    }
}

impl NotRemoved {
    /// Begins a change to the devices of the user or their Vault. Only one at a
    /// time goes on for each user, so nothing it reads changes until it is
    /// committed.
    pub async fn begin(
        self,
        server: &SyncServer,
    ) -> Result<(Transaction<'static, Postgres>, Self), Refusal> {
        let mut transaction = server.pool().begin().await?;
        // Leaves the rows alone that only refer to the user.
        let blocked =
            sqlx::query_scalar("SELECT blocked FROM users WHERE id = $1 FOR NO KEY UPDATE")
                .bind(self.user.0)
                .fetch_one(&mut *transaction)
                .await?;
        if blocked {
            return Err(Refusal(ErrorCode::SignedOut));
        }
        let device = self.check_again(&mut transaction).await?;
        Ok((transaction, device))
    }

    /// Looks up the state once more. It can have changed since the request
    /// began, and a device could take any time to send the rest of it.
    pub async fn check_again(self, database: &mut PgConnection) -> Result<Self, Refusal> {
        let state: Option<String> = sqlx::query_scalar("SELECT state FROM devices WHERE id = $1")
            .bind(self.device.0)
            .fetch_optional(database)
            .await?;
        match state.as_deref().map(device_state) {
            None => Err(Refusal(ErrorCode::UnknownDevice)),
            Some(DeviceState::Removed) => Err(Refusal(ErrorCode::Removed)),
            Some(state) => Ok(Self { state, ..self }),
        }
    }

    fn approved(self) -> Result<Approved, Refusal> {
        let Self {
            user,
            device,
            state,
        } = self;
        match state {
            DeviceState::Approved => Ok(Approved { user, device }),
            _ => Err(Refusal(ErrorCode::NotApproved)),
        }
    }
}

impl Approved {
    /// Like [`NotRemoved::begin`].
    pub async fn begin(
        self,
        server: &SyncServer,
    ) -> Result<Transaction<'static, Postgres>, Refusal> {
        let (transaction, device) = NotRemoved::from(self).begin(server).await?;
        device.approved()?;
        Ok(transaction)
    }

    /// Like [`NotRemoved::check_again`].
    pub async fn check_again(self, database: &mut PgConnection) -> Result<Self, Refusal> {
        let device = NotRemoved::from(self).check_again(database).await?;
        device.approved()
    }
}

impl From<Approved> for NotRemoved {
    fn from(Approved { user, device }: Approved) -> Self {
        Self {
            user,
            device,
            state: DeviceState::Approved,
        }
    }
}

/// The device that the path names, which can belong to anyone.
pub struct PathDevice(pub DeviceId);

impl<S: Send + Sync> FromRequestParts<S> for PathDevice {
    type Rejection = Refusal;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Refusal> {
        match Path::from_request_parts(parts, state).await {
            Ok(Path(device)) => Ok(Self(device)),
            Err(_) => Err(Refusal(ErrorCode::NotFound)),
        }
    }
}

/// Finds the device by its token and notes that it was seen, if its state is
/// allowed.
async fn identify(
    headers: &HeaderMap,
    server: &SyncServer,
    allowed: impl Fn(DeviceState) -> Result<(), ErrorCode>,
) -> Result<AnyDevice, Refusal> {
    let token = token(headers).ok_or(Refusal(ErrorCode::UnknownDevice))?;
    let token_hash = Sha256::digest(token.expose());

    let identified = async {
        let row: Option<(i64, [u8; 16], String, bool, bool)> = sqlx::query_as(
            "SELECT users.id, devices.id, state, blocked, last_seen < now() - interval '1 minute'
             FROM devices JOIN users ON users.id = user_id
             WHERE token_hash = $1",
        )
        .bind(token_hash.as_slice())
        .fetch_optional(server.pool())
        .await?;
        let Some((user, device, state, blocked, seen_long_ago)) = row else {
            return Err(Refusal(ErrorCode::UnknownDevice));
        };
        if blocked {
            return Err(Refusal(ErrorCode::SignedOut));
        }
        let state = device_state(&state);
        allowed(state).map_err(Refusal)?;

        if seen_long_ago {
            sqlx::query("UPDATE devices SET last_seen = now() WHERE id = $1")
                .bind(device)
                .execute(server.pool())
                .await?;
        }
        Ok(AnyDevice {
            user: UserId(user),
            device: DeviceId(device),
            state,
        })
    };
    in_time(identified).await
}

/// A device state as the table has it.
pub fn device_state(state: &str) -> DeviceState {
    match state {
        "waiting" => DeviceState::Waiting,
        "approved" => DeviceState::Approved,
        "removed" => DeviceState::Removed,
        other => unreachable!("the table allows no device state {other}"),
    }
}

fn token(headers: &HeaderMap) -> Option<DeviceToken> {
    let value = headers.get(AUTHORIZATION)?.to_str().ok()?;
    value.strip_prefix("Bearer ")?.parse().ok()
}
