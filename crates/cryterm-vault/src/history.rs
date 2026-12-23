//! What the entries of a Vault were before, and the values that two devices
//! disagree on.

use std::{collections::HashMap, time::SystemTime};

use cryterm_sync_protocol::DeviceId;
use serde::{Deserialize, Serialize};

use crate::{
    contents::{
        Contents, Host, HostId, HostLogin, Identity, IdentityId, KeyId, Login, SshKey, ids,
    },
    hide_in_debug,
    secret::VaultKey,
};

/// How many changes the History keeps of each entry.
pub const CHANGES_PER_ENTRY: usize = 20;

ids!(
    /// One change in the History.
    ChangeId,
    /// One Conflict, the same on all devices.
    ConflictId,
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EntryId {
    Host(HostId),
    Identity(IdentityId),
    Key(KeyId),
}

/// A past change of one detail of an entry.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub id: ChangeId,
    pub at: SystemTime,
    /// Where it was made. `None` if the Vault was not synced then.
    pub device: Option<DeviceId>,
    /// The value that applied until then.
    pub before: EntryValue,
}

/// Two devices have set the same detail of an entry to different values.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Conflict {
    pub id: ConflictId,
    pub at: SystemTime,
    /// Where the other value comes from.
    pub device: Option<DeviceId>,
    /// The value that does not apply.
    pub other: EntryValue,
}

/// The value of one detail of an entry.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EntryValue {
    Host(HostId, HostValue),
    Identity(IdentityId, IdentityValue),
    Key(KeyId, KeyValue),
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HostValue {
    Name(String),
    Address(String),
    Port(u16),
    Login(HostLogin),
    ForwardedKeys(Vec<KeyId>),
    Group(Option<String>),
    Tags(Vec<String>),
    Notes(String),
    JumpHost(Option<HostId>),
    DeletedAt(Option<SystemTime>),
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum IdentityValue {
    Name(String),
    Login(Login),
    DeletedAt(Option<SystemTime>),
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeyValue {
    Name(String),
    DeletedAt(Option<SystemTime>),
}

/// Why a value cannot be brought back: what it refers to was deleted for good.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MissingReference {
    #[error("the value refers to a key that no longer exists")]
    Key,
    #[error("the value refers to an identity that no longer exists")]
    Identity,
}

impl EntryValue {
    pub fn entry(&self) -> EntryId {
        match self {
            Self::Host(id, _) => EntryId::Host(*id),
            Self::Identity(id, _) => EntryId::Identity(*id),
            Self::Key(id, _) => EntryId::Key(*id),
        }
    }

    fn login(&self) -> Option<&Login> {
        match self {
            Self::Host(_, HostValue::Login(HostLogin::Own(login)))
            | Self::Identity(_, IdentityValue::Login(login)) => Some(login),
            _ => None,
        }
    }

    pub(crate) fn login_mut(&mut self) -> Option<&mut Login> {
        match self {
            Self::Host(_, HostValue::Login(HostLogin::Own(login)))
            | Self::Identity(_, IdentityValue::Login(login)) => Some(login),
            _ => None,
        }
    }

    /// Whether both mean the same to the user. A password can be sealed
    /// differently in each.
    fn means_same(&self, other: &Self, key: &VaultKey) -> bool {
        match (self.login(), other.login()) {
            (Some(own), Some(other)) => {
                own.user == other.user
                    && own.key == other.key
                    && match (&own.password, &other.password) {
                        (Some(own), Some(other)) => own.holds_same(other, key),
                        (own, other) => own == other,
                    }
            }
            _ => self == other,
        }
    }
}

/// An entry of the Vault as the values that the History keeps of it.
trait Entry: PartialEq {
    fn id(&self) -> EntryId;

    /// Always in the same order.
    fn values(&self) -> Vec<EntryValue>;
}

impl Entry for Host {
    fn id(&self) -> EntryId {
        EntryId::Host(self.id)
    }

    fn values(&self) -> Vec<EntryValue> {
        // Without `..`, so that no new field is forgotten here.
        let Self {
            id,
            name,
            address,
            port,
            login,
            forwarded_keys,
            group,
            tags,
            notes,
            jump_host,
            last_used: _,
            deleted_at,
        } = self;
        [
            HostValue::Name(name.clone()),
            HostValue::Address(address.clone()),
            HostValue::Port(*port),
            HostValue::Login(login.clone()),
            HostValue::ForwardedKeys(forwarded_keys.clone()),
            HostValue::Group(group.clone()),
            HostValue::Tags(tags.clone()),
            HostValue::Notes(notes.clone()),
            HostValue::JumpHost(*jump_host),
            HostValue::DeletedAt(*deleted_at),
        ]
        .map(|value| EntryValue::Host(*id, value))
        .to_vec()
    }
}

impl Entry for Identity {
    fn id(&self) -> EntryId {
        EntryId::Identity(self.id)
    }

    fn values(&self) -> Vec<EntryValue> {
        let Self {
            id,
            name,
            login,
            deleted_at,
        } = self;
        [
            IdentityValue::Name(name.clone()),
            IdentityValue::Login(login.clone()),
            IdentityValue::DeletedAt(*deleted_at),
        ]
        .map(|value| EntryValue::Identity(*id, value))
        .to_vec()
    }
}

impl Entry for SshKey {
    fn id(&self) -> EntryId {
        EntryId::Key(self.id)
    }

    fn values(&self) -> Vec<EntryValue> {
        let Self {
            id,
            name,
            // They make up the key, which never changes.
            algorithm: _,
            fingerprint: _,
            public_key: _,
            private_key: _,
            created_at: _,
            last_used: _,
            deleted_at,
        } = self;
        [
            KeyValue::Name(name.clone()),
            KeyValue::DeletedAt(*deleted_at),
        ]
        .map(|value| EntryValue::Key(*id, value))
        .to_vec()
    }
}

/// The values before of everything that is different after.
fn changed<T: Entry>(before: &[T], after: &[T], key: &VaultKey) -> Vec<EntryValue> {
    let before: HashMap<EntryId, &T> = before.iter().map(|entry| (entry.id(), entry)).collect();
    after
        .iter()
        .filter_map(|after| Some((*before.get(&after.id())?, after)))
        .filter(|(before, after)| before != after)
        .flat_map(|(before, after)| before.values().into_iter().zip(after.values()))
        .filter(|(before, after)| !before.means_same(after, key))
        .map(|(before, _)| before)
        .collect()
}

impl Contents {
    /// The changes of one entry, the newest first.
    pub fn history_of(&self, entry: EntryId) -> impl Iterator<Item = &Change> {
        let newest_first = self.history.iter().rev();
        newest_first.filter(move |change| change.before.entry() == entry)
    }

    /// Sets one detail of an entry back to the value before a change. Within
    /// [`Vault::change`](crate::Vault::change), that is a change as well. An ID
    /// that does not exist changes nothing.
    pub fn bring_back(&mut self, change: ChangeId) -> Result<(), MissingReference> {
        let change = self.history.iter().find(|known| known.id == change);
        match change.map(|change| change.before.clone()) {
            Some(value) => self.set(value),
            None => Ok(()),
        }
    }

    fn set(&mut self, value: EntryValue) -> Result<(), MissingReference> {
        self.check_references(&value)?;
        // With its old time, the Trash could purge it at once.
        let deleted_now = |deleted_at: Option<_>| deleted_at.map(|_| SystemTime::now());
        match value {
            EntryValue::Host(id, value) => {
                let Some(host) = self.hosts.iter_mut().find(|host| host.id == id) else {
                    return Ok(());
                };
                match value {
                    HostValue::Name(name) => host.name = name,
                    HostValue::Address(address) => host.address = address,
                    HostValue::Port(port) => host.port = port,
                    HostValue::Login(login) => host.login = login,
                    HostValue::ForwardedKeys(keys) => host.forwarded_keys = keys,
                    HostValue::Group(group) => host.group = group,
                    HostValue::Tags(tags) => host.tags = tags,
                    HostValue::Notes(notes) => host.notes = notes,
                    HostValue::JumpHost(jump_host) => host.jump_host = jump_host,
                    HostValue::DeletedAt(at) => host.deleted_at = deleted_now(at),
                }
            }
            EntryValue::Identity(id, value) => {
                let Some(identity) = self.identities.iter_mut().find(|i| i.id == id) else {
                    return Ok(());
                };
                match value {
                    IdentityValue::Name(name) => identity.name = name,
                    IdentityValue::Login(login) => identity.login = login,
                    IdentityValue::DeletedAt(at) => identity.deleted_at = deleted_now(at),
                }
            }
            EntryValue::Key(id, value) => {
                let Some(key) = self.keys.iter_mut().find(|key| key.id == id) else {
                    return Ok(());
                };
                match value {
                    KeyValue::Name(name) => key.name = name,
                    KeyValue::DeletedAt(at) => key.deleted_at = deleted_now(at),
                }
            }
        }
        Ok(())
    }

    /// What is in the Trash still exists. So does a Jump Host that does not: a
    /// Host behind it keeps naming it, or it would be connected to directly.
    fn check_references(&self, value: &EntryValue) -> Result<(), MissingReference> {
        let keys: &[KeyId] = match value {
            EntryValue::Host(_, HostValue::Login(HostLogin::Identity(id))) => {
                return match self.identities.iter().any(|identity| identity.id == *id) {
                    true => Ok(()),
                    false => Err(MissingReference::Identity),
                };
            }
            EntryValue::Host(_, HostValue::ForwardedKeys(keys)) => keys,
            value => value.login().map_or(&[], |login| login.key.as_slice()),
        };
        match keys
            .iter()
            .all(|id| self.keys.iter().any(|key| key.id == *id))
        {
            true => Ok(()),
            false => Err(MissingReference::Key),
        }
    }

    /// Adds to the History what is different from `before`, all with the same
    /// time, and drops what goes beyond [`CHANGES_PER_ENTRY`].
    pub(crate) fn record_changes(
        &mut self,
        before: &Self,
        key: &VaultKey,
        device: Option<DeviceId>,
    ) {
        let at = SystemTime::now();
        let hosts = changed(&before.hosts, &self.hosts, key);
        let identities = changed(&before.identities, &self.identities, key);
        let keys = changed(&before.keys, &self.keys, key);
        let changed = hosts.into_iter().chain(identities).chain(keys);
        self.history.extend(changed.map(|before| Change {
            id: ChangeId::random(),
            at,
            device,
            before,
        }));

        let mut too_many: HashMap<EntryId, usize> = HashMap::new();
        for change in &self.history {
            *too_many.entry(change.before.entry()).or_default() += 1;
        }
        // The oldest come first.
        self.history.retain(|change| {
            let left = too_many.entry(change.before.entry()).or_default();
            let is_kept = *left <= CHANGES_PER_ENTRY;
            *left -= 1;
            is_kept
        });
    }

    /// Drops the History and the Conflicts of an entry that no longer exists.
    pub(crate) fn forget(&mut self, entry: EntryId) {
        self.history.retain(|change| change.before.entry() != entry);
        self.conflicts
            .retain(|conflict| conflict.other.entry() != entry);
    }
}

hide_in_debug!(
    Change,
    Conflict,
    EntryValue,
    HostValue,
    IdentityValue,
    KeyValue
);
