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

/// Lets a device that was not removed have the Vault.
pub async fn approve(
    database: &mut PgConnection,
    device: DeviceId,
    vault: VaultId,
) -> Result<(), Refusal> {
    sqlx::query("UPDATE devices SET state = 'approved', vault_id = $1 WHERE id = $2")
        .bind(vault.0)
        .bind(device.0)
        .execute(database)
        .await?;
    Ok(())
}

/// Takes the access from a device, or only replaces the notice if that has
/// happened before. Returns the Device Approvals that end with it, or `None` if
/// the user has no such device for this Vault. After the change is committed,
/// disconnect the device and report the approvals.
pub async fn remove(
    database: &mut PgConnection,
    user: UserId,
    vault: VaultId,
    device: DeviceId,
    notice: RemovalNotice,
) -> Result<Option<Vec<DeviceId>>, Refusal> {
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
        return Ok(None);
    }
    sqlx::query("DELETE FROM key_wraps WHERE device_id = $1")
        .bind(device.0)
        .execute(&mut *database)
        .await?;
    end_approvals(database, device).await.map(Some)
}

/// Ends the Device Approvals that a device takes part in, and returns the new
/// devices they are for.
pub async fn end_approvals(
    database: &mut PgConnection,
    device: DeviceId,
) -> Result<Vec<DeviceId>, Refusal> {
    let ended: Vec<[u8; 16]> = sqlx::query_scalar(
        "DELETE FROM approvals WHERE device_id = $1 OR approver = $1 RETURNING device_id",
    )
    .bind(device.0)
    .fetch_all(database)
    .await?;
    Ok(ended.into_iter().map(DeviceId).collect())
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
    sender: Approved,
    PathDevice(removed): PathDevice,
    Body(notice): Body<RemovalNotice>,
) -> Result<StatusCode, Refusal> {
    let Approved { user, device } = sender;
    let ended = in_time(async {
        let mut transaction = sender.begin(&server).await?;
        let vault = sqlx::query_scalar("SELECT vault_id FROM vaults WHERE user_id = $1")
            .bind(user.0)
            .fetch_optional(&mut *transaction)
            .await?;
        let vault = VaultId(vault.ok_or(Refusal(ErrorCode::NotFound))?);
        let ended = remove(&mut transaction, user, vault, removed, notice).await?;
        let ended = ended.ok_or(Refusal(ErrorCode::NotFound))?;
        transaction.commit().await?;
        Ok(ended)
    });
    let ended = ended.await?;
    let events = server.events();
    events.disconnect_device(removed);
    events.publish_to_others(user, device, Event::Devices);
    for ended in ended {
        events.publish_to_others(user, device, Event::Approval { device: ended });
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /device`
pub async fn own(
    State(server): State<SyncServer>,
    AnyDevice {
        user,
        device,
        state,
        ..
    }: AnyDevice,
) -> Result<Json<OwnDevice>, Refusal> {
    let (notice, vault) = in_time(async {
        let notice: Option<([u8; 16], Vec<u8>)> = sqlx::query_as(
            "SELECT removal_sender, removal_sealed FROM devices
             WHERE id = $1 AND removal_sender IS NOT NULL",
        )
        .bind(device.0)
        .fetch_optional(server.pool())
        .await?;
        let vault: Option<[u8; 16]> =
            sqlx::query_scalar("SELECT vault_id FROM vaults WHERE user_id = $1")
                .bind(user.0)
                .fetch_optional(server.pool())
                .await?;
        Ok((notice, vault))
    })
    .await?;
    let notice = notice.map(|(sender, sealed)| RemovalNotice {
        sender: DeviceId(sender),
        sealed: Blob(sealed),
    });
    Ok(Json(OwnDevice {
        state,
        vault: vault.map(VaultId),
        notice,
    }))
}

/// `DELETE /device`
pub async fn sign_off(
    State(server): State<SyncServer>,
    sender: NotRemoved,
) -> Result<StatusCode, Refusal> {
    let NotRemoved { user, device, .. } = sender;
    let ended = in_time(async {
        let (mut transaction, _) = sender.begin(&server).await?;
        let ended = end_approvals(&mut transaction, device).await?;
        sqlx::query("DELETE FROM devices WHERE id = $1")
            .bind(device.0)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(ended)
    });
    let ended = ended.await?;
    let events = server.events();
    events.disconnect_device(device);
    events.publish_to_others(user, device, Event::Devices);
    for ended in ended {
        events.publish_to_others(user, device, Event::Approval { device: ended });
    }
    Ok(StatusCode::NO_CONTENT)
}
