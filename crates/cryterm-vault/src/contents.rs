use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::{
    crypto::SealedSecret,
    hide_in_debug,
    history::{Change, Conflict},
    secret::{RecoveryCode, VaultKey},
    sync::{Device, RecoveryRecord, Shared, SyncRecord},
    vault::VaultError,
};

macro_rules! ids {
    ($($(#[$doc:meta])* $name:ident),+ $(,)?) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
        #[serde(transparent)]
        pub struct $name(#[serde(with = "crate::hex")] [u8; 16]);

        impl $name {
            pub fn random() -> Self {
                Self(*crate::crypto::random())
            }
        }
    )+};
}
pub(crate) use ids;

ids!(
    /// Stays the same for as long as the Host exists.
    HostId,
    /// Stays the same for as long as the Identity exists.
    IdentityId,
    /// Stays the same for as long as the SSH key exists.
    KeyId,
);

/// What the Vault keeps, the Trash included.
///
/// The names of the types' fields and variants are part of the file format. Any
/// new one needs a new format version: an older app that dropped a field it does
/// not know would delete it at its next save, so unknown fields are an error.
/// The fields with a default came with version 2.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Contents {
    pub hosts: Vec<Host>,
    pub identities: Vec<Identity>,
    pub keys: Vec<SshKey>,
    pub known_hosts: Vec<KnownHost>,
    pub settings: Settings,
    /// Every device the Vault has been on since it is synced.
    #[serde(default)]
    pub devices: Vec<Device>,
    #[serde(default)]
    pub conflicts: Vec<Conflict>,
    /// The oldest change comes first. [`Vault::change`](crate::Vault::change)
    /// writes it.
    #[serde(default)]
    pub history: Vec<Change>,
    /// `None` until the Vault is synced.
    #[serde(default)]
    pub recovery: Option<RecoveryRecord>,
    /// Only for this device: it is neither sent nor in a Backup.
    #[serde(default)]
    pub sync: Option<SyncRecord>,
    /// A Recovery Code the user has not confirmed yet. Only for this device.
    #[serde(default)]
    pub unconfirmed_recovery_code: Option<RecoveryCode>,
    /// The number of the last key from before the sync was turned off, or 0. Only for this
    /// device. The next key has to be a later one, because others may still have that.
    #[serde(default)]
    pub last_key_number: u32,
}

impl Contents {
    pub(crate) fn empty() -> Self {
        Self {
            hosts: Vec::new(),
            identities: Vec::new(),
            keys: Vec::new(),
            known_hosts: Vec::new(),
            settings: Settings::new(),
            devices: Vec::new(),
            conflicts: Vec::new(),
            history: Vec::new(),
            recovery: None,
            sync: None,
            unconfirmed_recovery_code: None,
            last_key_number: 0,
        }
    }

    /// How to log in to the Host. `None` if its Identity is in the Trash or
    /// gone.
    pub fn login<'a>(&'a self, host: &'a Host) -> Option<&'a Login> {
        match &host.login {
            HostLogin::Own(login) => Some(login),
            HostLogin::Identity(id) => self
                .identities
                .iter()
                .find(|identity| identity.id == *id && identity.deleted_at.is_none())
                .map(|identity| &identity.login),
        }
    }

    /// Everything that is sealed with the key of the Vault, the Trash, the past
    /// and what was synced included.
    pub(crate) fn sealed_secrets_mut(&mut self) -> impl Iterator<Item = &mut SealedSecret> {
        let synced = self.sync.iter_mut().flat_map(SyncRecord::shared_mut);
        sealed_secrets_mut(
            &mut self.hosts,
            &mut self.identities,
            &mut self.keys,
            &mut self.conflicts,
            &mut self.history,
        )
        .chain(synced.flat_map(Shared::sealed_secrets_mut))
    }

    /// Seals everything with another key. `Damaged` if something was not sealed
    /// with the old one.
    pub(crate) fn reseal(&mut self, old: &VaultKey, new: &VaultKey) -> Result<(), VaultError> {
        reseal(self.sealed_secrets_mut(), old, new)
    }
}

pub(crate) fn reseal<'a>(
    sealed: impl Iterator<Item = &'a mut SealedSecret>,
    old: &VaultKey,
    new: &VaultKey,
) -> Result<(), VaultError> {
    for sealed in sealed {
        let secret = sealed.unseal(old).ok_or(VaultError::Damaged)?;
        *sealed = SealedSecret::seal(new, &secret);
    }
    Ok(())
}

pub(crate) fn sealed_secrets_mut<'a>(
    hosts: &'a mut [Host],
    identities: &'a mut [Identity],
    keys: &'a mut [SshKey],
    conflicts: &'a mut [Conflict],
    history: &'a mut [Change],
) -> impl Iterator<Item = &'a mut SealedSecret> {
    let conflicts = conflicts.iter_mut().map(|conflict| &mut conflict.other);
    let history = history.iter_mut().map(|change| &mut change.before);
    let past_logins = conflicts
        .chain(history)
        .filter_map(|value| value.login_mut());
    let passwords = logins_mut(hosts, identities)
        .chain(past_logins)
        .filter_map(|login| login.password.as_mut());
    let private_keys = keys.iter_mut().map(|key| &mut key.private_key);
    passwords.chain(private_keys)
}

/// The logins of all Hosts that have their own, and of all Identities.
pub(crate) fn logins_mut<'a>(
    hosts: &'a mut [Host],
    identities: &'a mut [Identity],
) -> impl Iterator<Item = &'a mut Login> {
    let hosts = hosts.iter_mut().filter_map(|host| match &mut host.login {
        HostLogin::Own(login) => Some(login),
        HostLogin::Identity(_) => None,
    });
    let identities = identities.iter_mut().map(|identity| &mut identity.login);
    hosts.chain(identities)
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Host {
    pub id: HostId,
    pub name: String,
    pub address: String,
    pub port: u16,
    pub login: HostLogin,
    /// The keys offered through Agent Forwarding. None means it is off.
    pub forwarded_keys: Vec<KeyId>,
    pub group: Option<String>,
    pub tags: Vec<String>,
    pub notes: String,
    pub jump_host: Option<HostId>,
    pub last_used: Option<SystemTime>,
    /// Since when the Host is in the Trash.
    pub deleted_at: Option<SystemTime>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HostLogin {
    Own(Login),
    Identity(IdentityId),
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Login {
    pub user: String,
    pub key: Option<KeyId>,
    pub password: Option<SealedSecret>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub id: IdentityId,
    pub name: String,
    pub login: Login,
    /// Since when the Identity is in the Trash.
    pub deleted_at: Option<SystemTime>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SshKey {
    pub id: KeyId,
    pub name: String,
    pub algorithm: String,
    pub fingerprint: String,
    pub public_key: String,
    pub private_key: SealedSecret,
    pub created_at: SystemTime,
    pub last_used: Option<SystemTime>,
    /// Since when the key is in the Trash.
    pub deleted_at: Option<SystemTime>,
}

/// The confirmed host keys of one address, port and way there. There is one
/// entry for each, whatever the case of the address.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KnownHost {
    pub address: String,
    pub port: u16,
    /// The Jump Host the address is reached through, or a direct connection.
    pub jump_host: Option<HostId>,
    pub keys: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub auto_lock: AutoLock,
    /// When the user last typed the Master Password.
    pub password_entered_at: SystemTime,
}

impl Settings {
    /// What a Vault starts with whose Master Password was just typed.
    pub(crate) fn new() -> Self {
        Self {
            auto_lock: AutoLock::AfterMinutes(AutoLock::DEFAULT_MINUTES),
            password_entered_at: SystemTime::now(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AutoLock {
    /// After this time without input.
    AfterMinutes(u8),
    WhenQuitting,
    Never,
}

impl AutoLock {
    /// What a new Vault starts with.
    pub const DEFAULT_MINUTES: u8 = 10;
}

hide_in_debug!(Host, Login, Identity, SshKey, KnownHost);
