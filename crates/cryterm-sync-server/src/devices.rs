//! Which devices a user has, and how one loses its access.

use std::time::{Duration, SystemTime};

use axum::{Json, extract::State, http::StatusCode};
use cryterm_sync_protocol::{
    Blob, DeviceId, DeviceInfo, ErrorCode, Event, OwnDevice, RemovalNotice, VaultId,
};
use sqlx::PgConnection;

use crate::{
    SyncServer,
    access::{AnyDevice, Approved, NotRemoved, PathDevice, UserId, device_state},
    body::Body,
    refusal::{Refusal, in_time},
};

/// Lets a device have the Vault. `false` if it was removed meanwhile.
pub async fn approve(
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

/// Takes the access from a device, or only replaces the notice if that has
/// happened before. `false` if the user has no such device for this Vault.
/// Disconnect it after the change is committed.
pub async fn remove(
    database: &mut PgConnection,
    user: UserId,
    vault: VaultId,
    device: DeviceId,
    notice: RemovalNotice,
) -> Result<bool, Refusal> {
    let removed = sqlx::query(
        "UPDATE devices SET state = 'removed', unlock_secret = NULL,
                            removal_sender = $1, removal_sealed = $2
         WHERE id = $3 AND user_id = $4 AND vault_id = $5",
    )
    .bind(notice.sender.0)
    .bind(notice.sealed.0)
    .bind(device.0)
    .bind(user.0)
    .bind(vault.0)
    .execute(&mut *database)
    .await?;
    if removed.rows_affected() == 0 {
        return Ok(false);
    }
    for statement in [
        "DELETE FROM key_wraps WHERE device_id = $1",
        "DELETE FROM approvals WHERE device_id = $1 OR approver = $1",
    ] {
        sqlx::query(statement)
            .bind(device.0)
            .execute(&mut *database)
            .await?;
    }
    Ok(true)
}

/// `GET /devices`
pub async fn list(
    State(server): State<SyncServer>,
    Approved { user, device }: Approved,
) -> Result<Json<Vec<DeviceInfo>>, Refusal> {
    let devices: Vec<([u8; 16], String, f64)> = in_time(async {
        Ok(sqlx::query_as(
            "SELECT id, state, extract(epoch FROM last_seen)::float8 FROM devices
             WHERE user_id = $1 AND vault_id = (SELECT vault_id FROM devices WHERE id = $2)
             ORDER BY id",
        )
        .bind(user.0)
        .bind(device.0)
        .fetch_all(server.pool())
        .await?)
    })
    .await?;
    let devices = devices
        .into_iter()
        .map(|(id, state, last_seen)| DeviceInfo {
            id: DeviceId(id),
            state: device_state(&state),
            last_seen: SystemTime::UNIX_EPOCH + Duration::from_secs_f64(last_seen),
        });
    Ok(Json(devices.collect()))
}

/// `DELETE /devices/{device}`
pub async fn remove_other(
    State(server): State<SyncServer>,
    Approved { user, device }: Approved,
    PathDevice(removed): PathDevice,
    Body(notice): Body<RemovalNotice>,
) -> Result<StatusCode, Refusal> {
    in_time(async {
        let mut transaction = server.pool().begin().await?;
        // Locked, because approving a device and changing the key begin with it
        // as well.
        // And the device itself can have been removed while its request arrived.
        let vault = sqlx::query_scalar(
            "SELECT vault_id FROM vaults WHERE user_id = $1
                 AND EXISTS (SELECT FROM devices WHERE id = $2 AND state = 'approved') FOR UPDATE",
        )
        .bind(user.0)
        .bind(device.0)
        .fetch_optional(&mut *transaction)
        .await?;
        let vault = VaultId(vault.ok_or(Refusal(ErrorCode::NotFound))?);
        if !remove(&mut transaction, user, vault, removed, notice).await? {
            return Err(Refusal(ErrorCode::NotFound));
        }
        transaction.commit().await?;
        Ok(())
    })
    .await?;
    let events = server.events();
    events.disconnect_device(removed);
    events.publish_to_others(user, device, Event::Devices);
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /device`
pub async fn own(
    State(server): State<SyncServer>,
    AnyDevice { device, state, .. }: AnyDevice,
) -> Result<Json<OwnDevice>, Refusal> {
    let notice: Option<([u8; 16], Vec<u8>)> = in_time(async {
        Ok(sqlx::query_as(
            "SELECT removal_sender, removal_sealed FROM devices
             WHERE id = $1 AND removal_sender IS NOT NULL",
        )
        .bind(device.0)
        .fetch_optional(server.pool())
        .await?)
    })
    .await?;
    let notice = notice.map(|(sender, sealed)| RemovalNotice {
        sender: DeviceId(sender),
        sealed: Blob(sealed),
    });
    Ok(Json(OwnDevice { state, notice }))
}

/// `DELETE /device`
pub async fn sign_off(
    State(server): State<SyncServer>,
    NotRemoved { user, device, .. }: NotRemoved,
) -> Result<StatusCode, Refusal> {
    let deleted = in_time(async {
        Ok(
            sqlx::query("DELETE FROM devices WHERE id = $1 AND state <> 'removed'")
                .bind(device.0)
                .execute(server.pool())
                .await?,
        )
    });
    if deleted.await?.rows_affected() == 0 {
        return Err(Refusal(ErrorCode::Removed));
    }
    let events = server.events();
    events.disconnect_device(device);
    events.publish_to_others(user, device, Event::Devices);
    Ok(StatusCode::NO_CONTENT)
}
