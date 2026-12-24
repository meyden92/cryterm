//! Which devices have the Vault, and taking it from one of them.

use cryterm_sync_protocol::{Blob, DeviceId, DeviceInfo, ErrorCode, RemovalNotice};
use cryterm_vault::{Protection, Vault, VaultError};
use reqwest::Method;

use crate::{Connection, SyncError, SyncedVault, synchronize::connect};

/// The devices of the Vault that the Sync Server knows. `None` if the Vault is locked.
pub async fn list_devices(vault: impl SyncedVault) -> Option<Result<Vec<DeviceInfo>, SyncError>> {
    let connection = vault.run(connect).await.ok()?;
    Some(match connection {
        Ok(connection) => fetch_devices(&connection).await,
        Err(error) => Err(error),
    })
}

pub(crate) async fn fetch_devices(connection: &Connection) -> Result<Vec<DeviceInfo>, SyncError> {
    let nothing = None::<&()>;
    connection.send(Method::GET, "/devices", nothing).await
}

/// Takes the access from a device that is not in the Vault. One that is there has to be
/// marked as removed in it instead, and [`synchronize`](crate::synchronize) does the rest.
/// `None` if the Vault is locked.
pub async fn remove_unknown_device(
    vault: impl SyncedVault,
    device: DeviceId,
) -> Option<Result<(), SyncError>> {
    let prepare = move |vault: &mut Vault| Ok((connect(vault)?, removal_notice(vault, device)?));
    let (connection, notice) = vault.run(prepare).await.ok()?;
    Some(match connection {
        Ok(connection) => remove_device(&connection, device, &notice).await,
        Err(error) => Err(error),
    })
}

pub(crate) async fn remove_device(
    connection: &Connection,
    device: DeviceId,
    notice: &RemovalNotice,
) -> Result<(), SyncError> {
    let path = format!("/devices/{device}");
    match connection.send(Method::DELETE, &path, Some(notice)).await {
        // It is gone altogether.
        Err(SyncError::Refused(ErrorCode::NotFound)) => Ok(()),
        result => result,
    }
}

/// Takes this device from the Sync Server, which then does not know it any more. Nobody
/// proves a removal here, because the device keeps its Vault.
pub async fn sign_off(connection: &Connection) -> Result<(), SyncError> {
    match connection
        .send(Method::DELETE, "/device", None::<&()>)
        .await
    {
        // It is gone already.
        Err(SyncError::Refused(ErrorCode::UnknownDevice | ErrorCode::Removed)) => Ok(()),
        result => result,
    }
}

pub(crate) fn own_id(vault: &Vault) -> Result<DeviceId, VaultError> {
    match vault.protection() {
        Protection::SignIn { device, .. } => Ok(device),
        Protection::Password => Err(VaultError::WrongKind),
    }
}

/// Without a usable key of the device, nothing can prove the removal to it. It then keeps
/// its Vault, but has no access all the same.
pub(crate) fn removal_notice(vault: &Vault, device: DeviceId) -> Result<RemovalNotice, VaultError> {
    match vault.removal_notice(device) {
        Err(VaultError::Missing | VaultError::Damaged) => Ok(RemovalNotice {
            sender: own_id(vault)?,
            sealed: Blob(Vec::new()),
        }),
        notice => notice,
    }
}
