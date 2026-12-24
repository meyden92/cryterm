//! What the app and the Sync Server say to each other: the types of the HTTP
//! interface and its limits. Everything is JSON, with IDs in hex and other
//! binary data in Base64.

mod address;
mod encoding;
mod ids;
mod messages;
mod secrets;

use std::time::Duration;

pub use address::{AddressError, ServerAddress};
pub use encoding::DecodeError;
pub use ids::{ApprovalId, DeviceId, KeyGeneration, StateId, VaultId};
pub use messages::{
    ApprovalMessage, ApprovalMessages, Blob, DeviceInfo, DeviceState, ErrorBody, ErrorCode, Event,
    Info, KeyChange, KeyChanged, KeyWrap, NewVault, OwnDevice, PublicKey, Push, Pushed,
    RemovalNotice, SignInComplete, SignInReturn, SignInStart, SignedIn, SigningIn, StoredVault,
};
pub use secrets::{DeviceToken, RecoveryProof, UnlockSecret};

/// The version of this interface. App and Sync Server only talk to each other
/// if both have the same.
pub const PROTOCOL: u32 = 1;

/// The header in which every request of the app carries [`PROTOCOL`].
pub const PROTOCOL_HEADER: &str = "cryterm-protocol";

/// The service that [`Info`] names, so that the app can tell a Sync Server from
/// anything else that answers at an address.
pub const SERVICE: &str = "cryterm-sync-server";

/// The most bytes an encrypted Vault may have, before Base64 makes it longer.
pub const MAX_SEALED_VAULT: usize = 16 * 1024 * 1024;

/// The most bytes the body of a request without a Vault may have.
pub const MAX_BODY: usize = 64 * 1024;

/// The most bytes the body of a request with a Vault may have: the Vault in
/// Base64, and beside it as much as any other request.
pub const MAX_VAULT_BODY: usize = MAX_SEALED_VAULT.div_ceil(3) * 4 + MAX_BODY;

/// The most bytes [`SignInStart::state`] may have.
pub const MAX_STATE: usize = 256;

/// How often the Sync Server gives a sign of life on an open event connection.
pub const KEEP_ALIVE: Duration = Duration::from_secs(15);
