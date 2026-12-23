//! The Vault of each user. It is encrypted, so the Sync Server only makes sure
//! that nobody overwrites a state they have not seen.

use axum::{
    Json,
    extract::{Query, State, rejection::QueryRejection},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use cryterm_sync_protocol::{
    Blob, DeviceId, DeviceState, ErrorCode, Event, KeyChange, KeyChanged, KeyGeneration, KeyWrap,
    MAX_SEALED_VAULT, NewVault, Push, Pushed, RecoveryProof, StateId, StoredVault, VaultId,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sqlx::PgConnection;

use crate::{
    SyncServer,
    access::{Approved, NotRemoved, UserId},
    body::Body,
    random,
    refusal::{Refusal, in_time, in_time_for_a_vault},
};

const MAX_RECOVERY_ATTEMPTS: i32 = 10;

fn check_size(sealed: &Blob) -> Result<(), Refusal> {
    if sealed.0.len() > MAX_SEALED_VAULT {
        return Err(Refusal(ErrorCode::TooLarge));
    }
    Ok(())
}

/// Why a change did not find the state it is based on.
async fn stale_or_missing(database: &mut PgConnection, user: UserId) -> Refusal {
    let exists = sqlx::query_scalar("SELECT EXISTS (SELECT FROM vaults WHERE user_id = $1)")
        .bind(user.0)
        .fetch_one(database)
        .await;
    match exists {
        Ok(true) => Refusal(ErrorCode::Stale),
        Ok(false) => Refusal(ErrorCode::NoVault),
        Err(error) => error.into(),
    }
}

/// Lets a device have the Vault. `false` if it was removed meanwhile.
async fn approve(
    database: &mut PgConnection,
    device: DeviceId,
    vault: VaultId,
) -> Result<bool, Refusal> {
    let approved = sqlx::query(
        "UPDATE devices SET state = 'approved', vault_id = $1 WHERE id = $2 AND state <> 'removed'",
    )
    .bind(vault.0)
    .bind(device.0)
    .execute(database)
    .await?;
    Ok(approved.rows_affected() > 0)
}

/// `POST /vault`
pub async fn create(
    State(server): State<SyncServer>,
    NotRemoved { user, device, .. }: NotRemoved,
    Body(vault): Body<NewVault>,
) -> Result<Json<Pushed>, Refusal> {
    check_size(&vault.sealed)?;
    let state = StateId(random());
    let created = in_time_for_a_vault(async {
        let mut transaction = server.pool().begin().await?;
        let inserted = sqlx::query(
            "INSERT INTO vaults
                 (user_id, vault_id, created_by, created_state, state_id, key_number, key_id,
                  sealed, recovery_envelope, recovery_proof_hash)
             VALUES ($1, $2, $3, $4, $4, $5, $6, $7, $8, $9)
             ON CONFLICT (user_id) DO NOTHING",
        )
        .bind(user.0)
        .bind(vault.vault_id.0)
        .bind(device.0)
        .bind(state.0)
        .bind(i64::from(vault.generation.number))
        .bind(vault.generation.id)
        .bind(vault.sealed.0)
        .bind(vault.recovery_envelope.0)
        .bind(vault.recovery_proof_hash)
        .execute(&mut *transaction)
        .await?;
        if inserted.rows_affected() == 0 {
            // The answer to the first request can have been lost.
            let own: Option<[u8; 16]> = sqlx::query_scalar(
                "SELECT created_state FROM vaults JOIN devices ON devices.id = created_by
                 WHERE vaults.user_id = $1 AND vaults.vault_id = $2 AND created_by = $3
                     AND state = 'approved'",
            )
            .bind(user.0)
            .bind(vault.vault_id.0)
            .bind(device.0)
            .fetch_optional(&mut *transaction)
            .await?;
            return own.map(StateId).ok_or(Refusal(ErrorCode::VaultExists));
        }
        if !approve(&mut transaction, device, vault.vault_id).await? {
            return Err(Refusal(ErrorCode::Removed));
        }
        transaction.commit().await?;
        Ok(state)
    });
    let state = created.await?;
    Ok(Json(Pushed { state }))
}

#[derive(Deserialize)]
pub struct Known {
    /// The state the device already has.
    known: Option<StateId>,
}

#[derive(sqlx::FromRow)]
struct Row {
    state_id: [u8; 16],
    vault_id: [u8; 16],
    key_number: i64,
    key_id: [u8; 16],
    sealed: Vec<u8>,
    wrap_sender: Option<[u8; 16]>,
    wrap_sealed: Option<Vec<u8>>,
}

/// `GET /vault`
pub async fn fetch(
    State(server): State<SyncServer>,
    Approved { user, device }: Approved,
    known: Result<Query<Known>, QueryRejection>,
) -> Result<Response, Refusal> {
    let Query(Known { known }) = known.map_err(|_| Refusal(ErrorCode::InvalidRequest))?;
    in_time_for_a_vault(async {
        // On its own, so that Postgres need not read the whole Vault.
        let latest: Option<[u8; 16]> =
            sqlx::query_scalar("SELECT state_id FROM vaults WHERE user_id = $1")
                .bind(user.0)
                .fetch_optional(server.pool())
                .await?;
        let latest = latest.ok_or(Refusal(ErrorCode::NoVault))?;
        if known == Some(StateId(latest)) {
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
        let row: Option<Row> = sqlx::query_as(
            "SELECT state_id, vault_id, key_number, key_id, vaults.sealed,
                    sender AS wrap_sender, key_wraps.sealed AS wrap_sealed
             FROM vaults
                 LEFT JOIN key_wraps ON key_wraps.user_id = vaults.user_id AND device_id = $2
             WHERE vaults.user_id = $1",
        )
        .bind(user.0)
        .bind(device.0)
        .fetch_optional(server.pool())
        .await?;
        let row = row.ok_or(Refusal(ErrorCode::NoVault))?;
        let vault = StoredVault {
            state: StateId(row.state_id),
            vault_id: VaultId(row.vault_id),
            generation: KeyGeneration {
                number: u32::try_from(row.key_number).expect("only such numbers are stored"),
                id: row.key_id,
            },
            sealed: Blob(row.sealed),
            wrap: row
                .wrap_sender
                .zip(row.wrap_sealed)
                .map(|(sender, sealed)| KeyWrap {
                    sender: DeviceId(sender),
                    sealed: Blob(sealed),
                }),
        };
        Ok(Json(vault).into_response())
    })
    .await
}

/// `PUT /vault`
pub async fn push(
    State(server): State<SyncServer>,
    Approved { user, device }: Approved,
    Body(push): Body<Push>,
) -> Result<Json<Pushed>, Refusal> {
    check_size(&push.sealed)?;
    let state = StateId(random());
    in_time_for_a_vault(async {
        let mut database = server.pool().acquire().await?;
        // Of two at once, the second waits here and then finds another state.
        let updated = sqlx::query(
            "UPDATE vaults SET state_id = $1, sealed = $2 WHERE user_id = $3 AND state_id = $4",
        )
        .bind(state.0)
        .bind(push.sealed.0)
        .bind(user.0)
        .bind(push.expected.0)
        .execute(&mut *database)
        .await?;
        if updated.rows_affected() == 0 {
            return Err(stale_or_missing(&mut database, user).await);
        }
        Ok(())
    })
    .await?;
    let event = Event::Vault { state };
    server.events().publish_to_others(user, device, event);
    Ok(Json(Pushed { state }))
}

/// `POST /vault/key`
pub async fn change_key(
    State(server): State<SyncServer>,
    Approved { user, device }: Approved,
    Body(change): Body<KeyChange>,
) -> Result<Json<KeyChanged>, Refusal> {
    check_size(&change.sealed)?;
    let state = StateId(random());
    let (removed, without_wrap) = in_time_for_a_vault(async {
        let mut transaction = server.pool().begin().await?;
        // The lock on this row lets only one change at a time go on.
        let vault: Option<[u8; 16]> = sqlx::query_scalar(
            "UPDATE vaults SET state_id = $1, key_number = $2, key_id = $3, sealed = $4,
                               recovery_envelope = $5, recovery_proof_hash = $6
             WHERE user_id = $7 AND state_id = $8
             RETURNING vault_id",
        )
        .bind(state.0)
        .bind(i64::from(change.generation.number))
        .bind(change.generation.id)
        .bind(change.sealed.0)
        .bind(change.recovery_envelope.0)
        .bind(change.recovery_proof_hash)
        .bind(user.0)
        .bind(change.expected.0)
        .fetch_optional(&mut *transaction)
        .await?;
        let Some(vault) = vault else {
            return Err(stale_or_missing(&mut transaction, user).await);
        };

        let mut removed = Vec::new();
        for (device, notice) in change.removed {
            // Finds none if the device has signed itself off.
            let updated = sqlx::query(
                "UPDATE devices SET state = 'removed', unlock_secret = NULL,
                                    removal_sender = $1, removal_sealed = $2
                 WHERE id = $3 AND user_id = $4 AND vault_id = $5",
            )
            .bind(notice.sender.0)
            .bind(notice.sealed.0)
            .bind(device.0)
            .bind(user.0)
            .bind(vault)
            .execute(&mut *transaction)
            .await?;
            if updated.rows_affected() > 0 {
                removed.push(device);
            }
        }

        sqlx::query("DELETE FROM key_wraps WHERE user_id = $1")
            .bind(user.0)
            .execute(&mut *transaction)
            .await?;
        for (device, wrap) in change.wraps {
            // A device can have been removed since the list was made.
            sqlx::query(
                "INSERT INTO key_wraps (device_id, user_id, sender, sealed)
                 SELECT id, user_id, $1, $2 FROM devices
                 WHERE id = $3 AND user_id = $4 AND state = 'approved'
                 ON CONFLICT (device_id) DO NOTHING",
            )
            .bind(wrap.sender.0)
            .bind(wrap.sealed.0)
            .bind(device.0)
            .bind(user.0)
            .execute(&mut *transaction)
            .await?;
        }
        let without_wrap: Vec<[u8; 16]> = sqlx::query_scalar(
            "UPDATE devices SET state = 'waiting'
             WHERE user_id = $1 AND state = 'approved'
                 AND NOT EXISTS (SELECT FROM key_wraps WHERE device_id = id)
             RETURNING id",
        )
        .bind(user.0)
        .fetch_all(&mut *transaction)
        .await?;
        transaction.commit().await?;
        let without_wrap: Vec<_> = without_wrap.into_iter().map(DeviceId).collect();
        Ok((removed, without_wrap))
    })
    .await?;

    let events = server.events();
    events.publish_to_others(user, device, Event::Vault { state });
    events.publish_to_others(user, device, Event::Devices);
    for &device in removed.iter().chain(&without_wrap) {
        events.disconnect_device(device);
    }
    Ok(Json(KeyChanged {
        state,
        without_wrap,
    }))
}

/// `POST /recovery`: approves the device of a user who knows the Recovery Code,
/// and answers with the Recovery Envelope.
pub async fn recover(
    State(server): State<SyncServer>,
    NotRemoved {
        user,
        device,
        state,
    }: NotRemoved,
    Body(proof): Body<RecoveryProof>,
) -> Result<Json<Blob>, Refusal> {
    let envelope = in_time(async {
        // On its own, so that an attempt counts whatever follows.
        let counted = sqlx::query(
            "UPDATE users SET
                 recovery_attempts = CASE WHEN recovery_attempts_since > now() - interval '1 hour'
                     THEN recovery_attempts + 1 ELSE 1 END,
                 recovery_attempts_since = CASE WHEN recovery_attempts_since > now() - interval '1 hour'
                     THEN recovery_attempts_since ELSE now() END
             WHERE id = $1 AND (recovery_attempts < $2
                 OR recovery_attempts_since <= now() - interval '1 hour')",
        )
        .bind(user.0)
        .bind(MAX_RECOVERY_ATTEMPTS)
        .execute(server.pool())
        .await?;
        if counted.rows_affected() == 0 {
            return Err(Refusal(ErrorCode::TooManyRecoveryAttempts));
        }

        let mut transaction = server.pool().begin().await?;
        // Locked, so that a change of the key either comes first or sees that
        // this device has no wrap.
        let vault: Option<([u8; 16], Vec<u8>, bool)> = sqlx::query_as(
            "SELECT vault_id, recovery_envelope, recovery_proof_hash = $1 FROM vaults
             WHERE user_id = $2 FOR SHARE",
        )
        .bind(Sha256::digest(proof.expose()).as_slice())
        .bind(user.0)
        .fetch_optional(&mut *transaction)
        .await?;
        let (vault, envelope, matches) = vault.ok_or(Refusal(ErrorCode::NoVault))?;
        if !matches {
            return Err(Refusal(ErrorCode::WrongProof));
        }
        if !approve(&mut transaction, device, VaultId(vault)).await? {
            return Err(Refusal(ErrorCode::Removed));
        }
        transaction.commit().await?;
        Ok(Blob(envelope))
    });
    let envelope = envelope.await?;
    if state == DeviceState::Waiting {
        let events = server.events();
        events.publish_to_others(user, device, Event::Devices);
    }
    Ok(Json(envelope))
}

/// `DELETE /vault`
pub async fn delete(
    State(server): State<SyncServer>,
    NotRemoved { user, device, .. }: NotRemoved,
) -> Result<StatusCode, Refusal> {
    in_time(async {
        let mut transaction = server.pool().begin().await?;
        let deleted = sqlx::query("DELETE FROM vaults WHERE user_id = $1")
            .bind(user.0)
            .execute(&mut *transaction)
            .await?;
        if deleted.rows_affected() == 0 {
            return Err(Refusal(ErrorCode::NoVault));
        }
        // Without an approval, only a new sign-in proves that it is the user.
        let may_delete = sqlx::query(
            "SELECT FROM devices WHERE id = $1 AND (
                 state = 'approved'
                 OR state = 'waiting' AND signed_in_at > now() - interval '10 minutes'
             )",
        )
        .bind(device.0)
        .fetch_optional(&mut *transaction)
        .await?;
        if may_delete.is_none() {
            return Err(Refusal(ErrorCode::SignInTooOld));
        }
        for statement in [
            "DELETE FROM key_wraps WHERE user_id = $1",
            "DELETE FROM approvals WHERE user_id = $1",
            // They keep the token and the unlock secret, with which they still
            // open their Local Copy.
            "UPDATE devices SET state = 'waiting' WHERE user_id = $1 AND state = 'approved'",
        ] {
            sqlx::query(statement)
                .bind(user.0)
                .execute(&mut *transaction)
                .await?;
        }
        transaction.commit().await?;
        Ok(())
    })
    .await?;
    server.events().disconnect_user(user);
    Ok(StatusCode::NO_CONTENT)
}
