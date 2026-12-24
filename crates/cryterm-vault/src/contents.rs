use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::{
    crypto::SealedSecret, crypto::random, hex, hide_in_debug, secret::VaultKey, vault::VaultError,
};

macro_rules! ids {
    ($($(#[$doc:meta])* $name:ident),+ $(,)?) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(#[serde(with = "hex")] [u8; 16]);

        impl $name {
            pub fn random() -> Self {
                Self(*random())
            }
        }
    )+};
}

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
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Contents {
    pub hosts: Vec<Host>,
    pub identities: Vec<Identity>,
    pub keys: Vec<SshKey>,
    pub known_hosts: Vec<KnownHost>,
    pub settings: Settings,
}

impl Contents {
    pub(crate) fn empty() -> Self {
        Self {
            hosts: Vec::new(),
            identities: Vec::new(),
            keys: Vec::new(),
            known_hosts: Vec::new(),
            settings: Settings::new(),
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

    /// Everything that is sealed with the key of the Vault, the Trash included.
    pub(crate) fn sealed_secrets_mut(&mut self) -> impl Iterator<Item = &mut SealedSecret> {
        let passwords = logins_mut(&mut self.hosts, &mut self.identities)
            .filter_map(|login| login.password.as_mut());
        let private_keys = self.keys.iter_mut().map(|key| &mut key.private_key);
        passwords.chain(private_keys)
    }

    /// Seals everything with another key. `Damaged` if something was not sealed
    /// with the old one.
    pub(crate) fn reseal(&mut self, old: &VaultKey, new: &VaultKey) -> Result<(), VaultError> {
        for sealed in self.sealed_secrets_mut() {
            let secret = sealed.unseal(old).ok_or(VaultError::Damaged)?;
            *sealed = SealedSecret::seal(new, &secret);
        }
        Ok(())
    }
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
