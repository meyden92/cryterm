//! The Vault: one encrypted file with the Hosts, Identities and SSH keys of
//! the user, and what is needed to open, change and back it up.
//!
//! The crate knows neither a user interface nor SSH. Keys and host keys are
//! text to it. Every call that touches the file or a password blocks, some for
//! about a second.

mod backup;
mod contents;
mod crypto;
mod file;
mod folder;
mod hex;
mod secret;
mod trash;
mod vault;

pub use backup::{Backup, PreparedBackup};
pub use contents::{
    AutoLock, Contents, Host, HostId, HostLogin, Identity, IdentityId, KeyId, KnownHost, Login,
    Settings, SshKey,
};
pub use crypto::{KdfCost, SealedSecret};
pub use file::VaultId;
pub use secret::{Password, PasswordError, RecoveryCode, SecretText, VaultKey};
pub use trash::{DAYS_IN_TRASH, days_left_in_trash};
pub use vault::{Vault, VaultError, VaultStatus, delete, status};

/// Lets `Debug` show the name of a type and nothing of what is in it, because
/// secrets and addresses must not reach a log or a crash report.
macro_rules! hide_in_debug {
    ($($name:ident),+) => {$(
        impl std::fmt::Debug for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(stringify!($name))
            }
        }
    )+};
}
use hide_in_debug;
