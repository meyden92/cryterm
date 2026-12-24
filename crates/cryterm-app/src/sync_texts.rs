//! What the user reads about the sync.

use cryterm_sync::{Stopped, SyncError, SyncStatus, Unreachable};
use cryterm_sync_protocol::{AddressError, ErrorCode, SignedIn, UnlockSecret};

use crate::vault_state::explain;

pub(crate) fn why_no_address(error: AddressError) -> &'static str {
    match error {
        AddressError::Invalid => "This is not the address of a server.",
        AddressError::Unencrypted => {
            "CryTerm only connects over https://, unless the server is on this device."
        }
    }
}

/// Why signing in, or what a device can do right after it, has not worked.
pub(crate) fn why_not_signed_in(error: SyncError) -> &'static str {
    match error {
        SyncError::NoSyncServer => "There is no CryTerm sync server at this address.",
        SyncError::Unreachable(reason) => why_unreachable(reason),
        SyncError::UpdateApp => UPDATE_APP,
        SyncError::UpdateServer => UPDATE_SERVER,
        SyncError::Cancelled | SyncError::Refused(ErrorCode::SignInFailed) => {
            "Signing in was cancelled or has not worked. Try it again."
        }
        SyncError::Expired | SyncError::Refused(ErrorCode::InvalidCode) => {
            "Signing in took too long. Try it again."
        }
        SyncError::Refused(ErrorCode::SignInServiceUnavailable) => {
            "The sync server cannot reach its sign-in service, or is not set up correctly for it."
        }
        SyncError::Refused(ErrorCode::NoOfflineAccess) => {
            "The sign-in service does not let the sync server check your access later. It has to \
             allow “offline_access”."
        }
        SyncError::Refused(ErrorCode::WrongClock) => {
            "The clocks of the sync server and of its sign-in service differ too much."
        }
        SyncError::Refused(ErrorCode::TooManySignIns) => {
            "Too many people are signing in right now. Try it again in a few minutes."
        }
        SyncError::Refused(ErrorCode::TooManyDevices) => {
            "Too many of your devices are waiting for approval. Approve or remove one of them \
             first."
        }
        SyncError::Refused(ErrorCode::WrongUser) => {
            "You have signed in as somebody else. This vault belongs to another user."
        }
        SyncError::Refused(ErrorCode::UnknownDevice) => {
            "The sync server does not know this device any more."
        }
        SyncError::Refused(ErrorCode::WrongProof) => WRONG_RECOVERY_CODE,
        SyncError::Refused(ErrorCode::TooManyRecoveryAttempts) => {
            "A wrong recovery code was tried too often. Wait up to an hour, and try it again."
        }
        SyncError::Refused(_) => TURNED_DOWN,
    }
}

/// What opens the Vault after signing in with a known device, or why there is nothing.
pub(crate) fn unlock_secret(
    signed_in: Result<SignedIn, SyncError>,
) -> Result<UnlockSecret, &'static str> {
    match signed_in {
        Ok(SignedIn::Unlock { unlock_secret }) => Ok(unlock_secret),
        Ok(SignedIn::Removed) => {
            Err("This device was removed, so signing in does not open the vault here any more.")
        }
        // Only a new device gets this.
        Ok(SignedIn::Waiting { .. }) => Err(TURNED_DOWN),
        Err(error) => Err(why_not_signed_in(error)),
    }
}

fn why_unreachable(reason: Unreachable) -> &'static str {
    match reason {
        Unreachable::NoConnection => "There is no connection to the sync server.",
        Unreachable::TimedOut => "The sync server does not answer.",
        Unreachable::InvalidCertificate => "The certificate of the sync server is not valid.",
        Unreachable::NoRootCertificates => {
            "This device has no root certificates, so CryTerm cannot check the sync server."
        }
        Unreachable::ServerProblem => "The sync server has a problem at the moment.",
    }
}

pub(crate) const WRONG_RECOVERY_CODE: &str = "This is not the recovery code of this vault.";
pub(crate) const TURNED_DOWN: &str = "The sync server has turned this down. Try it again.";
const UPDATE_APP: &str = "The sync server is newer than this CryTerm. Update CryTerm.";
const UPDATE_SERVER: &str = "The sync server is older than this CryTerm. It needs an update.";

/// How the sync is going, and whether that is a problem.
pub(crate) fn describe(status: &SyncStatus) -> (String, bool) {
    match status {
        SyncStatus::Syncing => ("Syncing…".to_owned(), false),
        SyncStatus::UpToDate { .. } => ("Up to date".to_owned(), false),
        SyncStatus::Offline { reason, .. } => {
            let reason = why_unreachable(*reason);
            let text = format!("Offline. {reason} CryTerm keeps trying and saves here meanwhile.");
            (text, true)
        }
        SyncStatus::NotSaved(error) => (format!("Not synced. {}", explain(*error)), true),
    }
}

pub(crate) fn why_stopped(reason: Stopped) -> &'static str {
    match reason {
        Stopped::SignedOut => "The sync has stopped, because you are not signed in any more.",
        Stopped::NeedsApproval { is_other: false } => {
            "The sync has stopped, because this device has no access to the vault on the server \
             any more, such as after starting over on another device. What is here stays. \
             Another device of yours has to approve this one before both have the same."
        }
        Stopped::NeedsApproval { is_other: true } => {
            "There is another vault on the server than the one that this device was synced with, \
             such as after starting over on another device. What is here stays. If this device \
             joins, both vaults become one."
        }
        Stopped::UnknownDevice => {
            "The sync has stopped, because the sync server does not know this device any more. \
             Sign in again to go on. Nothing here gets lost."
        }
        Stopped::UpdateApp => UPDATE_APP,
        Stopped::UpdateServer => UPDATE_SERVER,
        Stopped::Removed { verified: true } => {
            "The sync has stopped, because another device of yours has removed this one. Turn off \
             the sync here to keep the vault, or delete it. Until then, only the recovery code \
             opens it."
        }
        Stopped::Removed { verified: false } => {
            "The sync has stopped. The server says that this device was removed, but no device of \
             yours has confirmed that. If you have removed it, delete the vault here."
        }
        Stopped::VaultDeleted => {
            "The sync has stopped, because there is no vault on the server any more. This one stays, \
             and it can take its place."
        }
        Stopped::TooLarge => "The sync has stopped, because the vault is too large for it.",
    }
}
