//! What a synced Vault keeps beside its entries, and the part of it that goes to
//! the Sync Server.

use std::{collections::HashMap, time::SystemTime};

use cryterm_sync_protocol::{
    Blob, DeviceId, DeviceToken, KeyGeneration, PublicKey, RecoveryProof, ServerAddress, StateId,
    UnlockSecret, VaultId,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    contents::{
        Contents, Host, Identity, KnownHost, PortForward, Snippet, SshKey, Workspace, reseal,
        sealed_secrets_mut,
    },
    crypto::SealedSecret,
    crypto::{random, recovery_proof},
    device_key::DevicePrivateKey,
    hex, hide_in_debug,
    history::{Change, Conflict},
    secret::{RecoveryCode, VaultKey},
    terminal::{Shortcuts, TerminalSettings},
    vault::VaultError,
};

const DEVICE_ID: &[u8] = b"cryterm device id";

/// A device that has the Vault, or had it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub id: DeviceId,
    pub name: String,
    pub public_key: PublicKey,
    pub added_at: SystemTime,
    /// How often this device has sent the Vault. Only the device itself counts
    /// on.
    pub pushes: u64,
    pub removed: Option<Removal>,
}

impl Device {
    /// `None` if it is not the one that this device has chosen its ID with. Another device
    /// may have put its own there, to get what is meant for this one, or to pass itself off
    /// as this one.
    pub(crate) fn genuine_key(&self) -> Option<&PublicKey> {
        Some(&self.public_key).filter(|key| id_of(key) == self.id)
    }
}

fn id_of(key: &PublicKey) -> DeviceId {
    let hash: [u8; 32] = Sha256::digest([DEVICE_ID, &key.0].concat()).into();
    let (id, _) = hash.split_first_chunk().expect("it is longer");
    DeviceId(*id)
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Removal {
    pub at: SystemTime,
    pub kind: RemovalKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RemovalKind {
    Removed,
    /// Somebody else may have it, so the Vault got a new key.
    Lost,
}

/// How a device that has nothing else gets at the key of the Vault with the
/// Recovery Code.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryRecord {
    /// The key, encrypted with the code.
    pub envelope: Blob,
    /// SHA-256 of the [`RecoveryProof`](cryterm_sync_protocol::RecoveryProof).
    #[serde(with = "hex")]
    pub proof_hash: [u8; 32],
}

/// What only this device knows about its sync.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SyncRecord {
    pub token: DeviceToken,
    pub private_key: DevicePrivateKey,
    pub unlock_secret: UnlockSecret,
    /// The last state that this device and the Sync Server had in common.
    pub base: Option<Base>,
    /// Sent, but not answered yet.
    pub sent: Option<Shared>,
    /// A new key that the Sync Server may not have accepted yet.
    pub pending_key: Option<PendingKey>,
    /// Another device has removed this one, so only the Recovery Code opens the Vault here.
    #[serde(default)]
    pub is_locked_out: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Base {
    pub state: StateId,
    pub shared: Shared,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingKey {
    pub key: VaultKey,
    pub generation: KeyGeneration,
    pub recovery_code: RecoveryCode,
}

/// What a device chooses for itself before it signs in for the first time.
#[derive(Clone)]
pub struct DeviceKeys {
    pub id: DeviceId,
    pub private_key: DevicePrivateKey,
    pub unlock_secret: UnlockSecret,
}

impl DeviceKeys {
    pub fn random() -> Self {
        let private_key = DevicePrivateKey::random();
        Self {
            id: id_of(&private_key.public_key()),
            private_key,
            unlock_secret: UnlockSecret::new(*random()),
        }
    }
}

/// What this device needs for its sync once it has signed in.
#[derive(Clone)]
pub struct JoinSync {
    pub server: ServerAddress,
    pub device_name: String,
    pub keys: DeviceKeys,
    pub token: DeviceToken,
}

/// The key of a Vault as a device gets it that joins its sync.
pub struct JoinedKey {
    pub vault_id: VaultId,
    pub generation: KeyGeneration,
    pub key: VaultKey,
}

/// The part of [`Contents`] that all devices share. It says nothing about when
/// an entry was last used. The fields with a default came with version 3.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shared {
    pub hosts: Vec<Host>,
    pub identities: Vec<Identity>,
    pub keys: Vec<SshKey>,
    #[serde(default)]
    pub workspaces: Vec<Workspace>,
    #[serde(default)]
    pub port_forwards: Vec<PortForward>,
    #[serde(default)]
    pub snippets: Vec<Snippet>,
    pub known_hosts: Vec<KnownHost>,
    #[serde(default)]
    pub risky_patterns: Vec<String>,
    #[serde(default)]
    pub terminal: TerminalSettings,
    #[serde(default)]
    pub shortcuts: Shortcuts,
    pub devices: Vec<Device>,
    pub conflicts: Vec<Conflict>,
    pub history: Vec<Change>,
    pub recovery: Option<RecoveryRecord>,
}

impl RecoveryCode {
    /// Shows the Sync Server that the user knows the code.
    pub fn proof(&self, vault_id: VaultId) -> RecoveryProof {
        recovery_proof(self, vault_id)
    }

    pub(crate) fn proof_hash(&self, vault_id: VaultId) -> [u8; 32] {
        Sha256::digest(self.proof(vault_id).expose()).into()
    }

    pub(crate) fn record(&self, joined: &JoinedKey) -> RecoveryRecord {
        RecoveryRecord {
            envelope: self.seal(joined),
            proof_hash: self.proof_hash(joined.vault_id),
        }
    }
}

impl SyncRecord {
    /// The last state that this device had in common with the Sync Server.
    pub(crate) fn last_common(&self, device: DeviceId, server: &Shared) -> Option<&Shared> {
        // What this device has sent last is that, once it is in what comes back.
        // Otherwise the user would disagree with themselves.
        let sent = self.sent.as_ref();
        let arrived = sent.filter(|sent| server.pushes_of(device) >= sent.pushes_of(device));
        arrived.or(self.base.as_ref().map(|base| &base.shared))
    }

    pub(crate) fn shared_mut(&mut self) -> impl Iterator<Item = &mut Shared> {
        let base = self.base.as_mut().map(|base| &mut base.shared);
        base.into_iter().chain(&mut self.sent)
    }
}

impl Shared {
    /// How often this device had sent the Vault by then.
    pub(crate) fn pushes_of(&self, device: DeviceId) -> u64 {
        let mut devices = self.devices.iter();
        let device = devices.find(|known| known.id == device);
        device.map_or(0, |device| device.pushes)
    }

    /// Seals everything with another key. `Damaged` if something was not sealed
    /// with the old one.
    pub(crate) fn reseal(&mut self, old: &VaultKey, new: &VaultKey) -> Result<(), VaultError> {
        reseal(self.sealed_secrets_mut(), old, new)
    }

    pub(crate) fn sealed_secrets_mut(&mut self) -> impl Iterator<Item = &mut SealedSecret> {
        sealed_secrets_mut(
            &mut self.hosts,
            &mut self.identities,
            &mut self.keys,
            &mut self.conflicts,
            &mut self.history,
        )
    }
}

impl Contents {
    /// Nothing if there is no such device.
    pub fn rename_device(&mut self, id: DeviceId, name: String) {
        if let Some(device) = self.devices.iter_mut().find(|device| device.id == id) {
            device.name = name;
        }
    }

    /// The device keeps its place, so that the History still names it. Its access ends
    /// only on the Sync Server.
    pub fn mark_removed(&mut self, id: DeviceId, kind: RemovalKind) {
        let at = SystemTime::now();
        for device in self.devices.iter_mut().filter(|device| device.id == id) {
            // A removed one can turn out to be lost, but it stays lost.
            let is_news =
                |known: Removal| (known.kind, kind) == (RemovalKind::Removed, RemovalKind::Lost);
            if device.removed.is_none_or(is_news) {
                device.removed = Some(Removal { at, kind });
            }
        }
    }

    pub fn shared(&self) -> Shared {
        // Without `..`, so that no new field is forgotten here.
        let Self {
            hosts,
            identities,
            keys,
            workspaces,
            port_forwards,
            snippets,
            known_hosts,
            risky_patterns,
            terminal,
            shortcuts,
            settings: _,
            devices,
            conflicts,
            history,
            recovery,
            sync: _,
            unconfirmed_recovery_code: _,
            last_key_number: _,
        } = self;
        let mut shared = Shared {
            hosts: hosts.clone(),
            identities: identities.clone(),
            keys: keys.clone(),
            workspaces: workspaces.clone(),
            port_forwards: port_forwards.clone(),
            snippets: snippets.clone(),
            known_hosts: known_hosts.clone(),
            risky_patterns: risky_patterns.clone(),
            terminal: terminal.clone(),
            shortcuts: shortcuts.clone(),
            devices: devices.clone(),
            conflicts: conflicts.clone(),
            history: history.clone(),
            recovery: recovery.clone(),
        };
        for host in &mut shared.hosts {
            host.last_used = None;
        }
        for key in &mut shared.keys {
            key.last_used = None;
        }
        shared
    }

    /// Replaces what is shared. When an entry was last used on this device stays.
    pub fn set_shared(&mut self, shared: Shared) {
        let Shared {
            hosts,
            identities,
            keys,
            workspaces,
            port_forwards,
            snippets,
            known_hosts,
            risky_patterns,
            terminal,
            shortcuts,
            devices,
            conflicts,
            history,
            recovery,
        } = shared;
        let old_hosts = std::mem::replace(&mut self.hosts, hosts);
        let old_keys = std::mem::replace(&mut self.keys, keys);
        self.identities = identities;
        self.workspaces = workspaces;
        self.port_forwards = port_forwards;
        self.snippets = snippets;
        self.known_hosts = known_hosts;
        self.risky_patterns = risky_patterns;
        self.terminal = terminal;
        self.shortcuts = shortcuts;
        self.devices = devices;
        self.conflicts = conflicts;
        self.history = history;
        self.recovery = recovery;

        let last_used: HashMap<_, _> = old_hosts.iter().map(|h| (h.id, h.last_used)).collect();
        for host in &mut self.hosts {
            host.last_used = last_used.get(&host.id).copied().flatten();
        }
        let last_used: HashMap<_, _> = old_keys.iter().map(|k| (k.id, k.last_used)).collect();
        for key in &mut self.keys {
            key.last_used = last_used.get(&key.id).copied().flatten();
        }
    }
}

hide_in_debug!(
    Device,
    Removal,
    RecoveryRecord,
    SyncRecord,
    Base,
    PendingKey,
    DeviceKeys,
    JoinSync,
    JoinedKey,
    Shared
);
