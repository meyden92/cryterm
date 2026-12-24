use cryterm_sync_protocol::{Blob, ErrorCode, OwnDevice, StoredVault};
use cryterm_vault::{JoinedKey, RecoveryCode};
use reqwest::Method;

use crate::{Connection, SyncError};

/// Gets the key of the Vault on the Sync Server with the Recovery Code, which stays
/// valid and never leaves this device. `WrongProof` if it is another one.
pub async fn recover(connection: &Connection, code: &RecoveryCode) -> Result<JoinedKey, SyncError> {
    let device: OwnDevice = connection.send(Method::GET, "/device", None::<&()>).await?;
    let vault = device.vault.ok_or(SyncError::Refused(ErrorCode::NoVault))?;
    let proof = code.proof(vault);
    let envelope: Blob = connection
        .send(Method::POST, "/recovery", Some(&proof))
        .await?;
    // Only for approved devices, and this one is that now.
    let stored: StoredVault = connection.send(Method::GET, "/vault", None::<&()>).await?;
    let key = code.open(&envelope, stored.vault_id, stored.generation);
    key.ok_or(SyncError::Refused(ErrorCode::WrongProof))
}

/// Deletes the Vault on the Sync Server, which takes the access from all devices.
/// `SignInTooOld` if this one has none and did not just sign in.
pub async fn start_over(connection: &Connection) -> Result<(), SyncError> {
    match connection.send(Method::DELETE, "/vault", None::<&()>).await {
        // The answer to an earlier try may have been lost.
        Err(SyncError::Refused(ErrorCode::NoVault)) => Ok(()),
        result => result,
    }
}
