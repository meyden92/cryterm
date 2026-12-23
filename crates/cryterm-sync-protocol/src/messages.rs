use std::{fmt, time::SystemTime};

use serde::{Deserialize, Serialize};

use crate::{
    DeviceId, DeviceToken, KeyGeneration, StateId, UnlockSecret, VaultId, encoding::base64,
};

/// The public X25519 key of a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicKey(#[serde(with = "base64")] pub [u8; 32]);

/// Encrypted data that the Sync Server passes on without understanding it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blob(
    #[serde(
        serialize_with = "base64::serialize",
        deserialize_with = "base64::deserialize_vec"
    )]
    pub Vec<u8>,
);

impl fmt::Debug for Blob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Blob({} bytes)", self.0.len())
    }
}

/// The answer to `GET /info`, which needs no matching protocol.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Info {
    /// Always [`SERVICE`](crate::SERVICE).
    pub service: String,
    pub protocol: u32,
    pub version: String,
}

/// Exchanges the one-time code that the browser brought back.
#[derive(Clone, Serialize, Deserialize)]
pub struct SignInComplete {
    pub code: String,
    pub verifier: String,
    pub device: SigningIn,
}

impl fmt::Debug for SignInComplete {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignInComplete")
            .field("code", &"<hidden>")
            .field("verifier", &"<hidden>")
            .field("device", &self.device)
            .finish()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SigningIn {
    New {
        id: DeviceId,
        public_key: PublicKey,
        unlock_secret: UnlockSecret,
    },
    Known {
        id: DeviceId,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignedIn {
    /// The new device now waits for its approval. This is the only time the
    /// token is given out.
    Waiting {
        token: DeviceToken,
        /// The Vault the user already has on the Sync Server.
        vault: Option<VaultId>,
    },
    /// The known device can open its Local Copy.
    Unlock { unlock_secret: UnlockSecret },
    /// The known device was removed.
    Removed,
}

/// The Vault key, encrypted for one device by another.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyWrap {
    pub sender: DeviceId,
    pub sealed: Blob,
}

/// Proves to a removed device that another device it knows has removed it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemovalNotice {
    pub sender: DeviceId,
    pub sealed: Blob,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewVault {
    pub vault_id: VaultId,
    pub generation: KeyGeneration,
    pub sealed: Blob,
    pub recovery_envelope: Blob,
    /// SHA-256 of the [`RecoveryProof`](crate::RecoveryProof).
    #[serde(with = "base64")]
    pub recovery_proof_hash: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredVault {
    pub state: StateId,
    pub vault_id: VaultId,
    pub generation: KeyGeneration,
    pub sealed: Blob,
    /// The Vault key for the device that asks.
    pub wrap: Option<KeyWrap>,
}

/// A new state of the Vault, accepted only if `expected` is still the latest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Push {
    pub expected: StateId,
    pub sealed: Blob,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pushed {
    pub state: StateId,
}

/// A new state of the Vault under a new key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyChange {
    pub expected: StateId,
    pub generation: KeyGeneration,
    pub sealed: Blob,
    pub wraps: Vec<(DeviceId, KeyWrap)>,
    pub recovery_envelope: Blob,
    /// SHA-256 of the new [`RecoveryProof`](crate::RecoveryProof).
    #[serde(with = "base64")]
    pub recovery_proof_hash: [u8; 32],
    pub removed: Vec<(DeviceId, RemovalNotice)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyChanged {
    pub state: StateId,
    /// Approved devices that got no key and now need a new approval.
    pub without_wrap: Vec<DeviceId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceState {
    /// Signed in, but not approved.
    Waiting,
    Approved,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub id: DeviceId,
    pub state: DeviceState,
    pub last_seen: SystemTime,
}

/// What a device learns about itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnDevice {
    pub state: DeviceState,
    pub notice: Option<RemovalNotice>,
}

/// One message of a Device Approval.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalMessage {
    pub sequence: u32,
    pub sender: DeviceId,
    pub body: Blob,
}

/// What `GET /events` reports. It only says that something is new, and the
/// device then fetches it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    Vault {
        state: StateId,
    },
    /// The Device Approval of this device began or has a new message.
    Approval {
        device: DeviceId,
    },
    Devices,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// The Sync Server cannot reach its database or is still preparing it.
    DatabaseUnavailable,
    /// App and Sync Server have different versions of the protocol.
    ProtocolMismatch,
    /// The request has no token, or one the Sync Server does not know.
    UnknownDevice,
    /// The Sign-in Service no longer lets the user in.
    SignedOut,
    /// Only for approved devices, and this one is waiting.
    NotApproved,
    /// Only for waiting devices, and this one is approved.
    AlreadyApproved,
    /// The device was removed.
    Removed,
}

/// The body of every answer that is an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: ErrorCode,
    /// The protocol of the Sync Server, only with
    /// [`ErrorCode::ProtocolMismatch`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<u32>,
}
