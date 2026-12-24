//! What the entries of a Vault were before, and the values that two devices
//! disagree on.

use std::{
    collections::{BTreeMap, HashMap},
    mem::{self, discriminant},
    time::SystemTime,
};

use cryterm_sync_protocol::DeviceId;
use serde::{Deserialize, Serialize};

use crate::{
    contents::{
        Contents, ForwardRule, Host, HostId, HostLogin, Identity, IdentityId, KeyId, Login,
        PortForward, PortForwardId, SavedTerminal, Snippet, SnippetId, SshKey, Workspace,
        WorkspaceId, WorkspaceView, ids,
    },
    hide_in_debug,
    layout::Layout,
    secret::VaultKey,
    terminal::{Backspace, CursorStyle, FontSize, OwnTerminalSettings, TerminalFont, Theme},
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
    Workspace(WorkspaceId),
    PortForward(PortForwardId),
    Snippet(SnippetId),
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
    Workspace(WorkspaceId, WorkspaceValue),
    PortForward(PortForwardId, PortForwardValue),
    Snippet(SnippetId, SnippetValue),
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
    IsProduction(bool),
    Theme(Option<Theme>),
    Font(Option<TerminalFont>),
    FontSize(Option<FontSize>),
    Cursor(Option<CursorStyle>),
    Backspace(Option<Backspace>),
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

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkspaceValue {
    Name(String),
    Layout(Layout<SavedTerminal>),
    View(WorkspaceView),
    DeletedAt(Option<SystemTime>),
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PortForwardValue {
    Name(String),
    Host(HostId),
    Rule(ForwardRule),
    Reconnects(bool),
    DeletedAt(Option<SystemTime>),
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SnippetValue {
    Name(String),
    Command(String),
    Group(Option<String>),
    Defaults(BTreeMap<String, String>),
    DeletedAt(Option<SystemTime>),
}

/// Why a value cannot be brought back: what it refers to was deleted for good.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MissingReference {
    #[error("the value refers to a key that no longer exists")]
    Key,
    #[error("the value refers to an identity that no longer exists")]
    Identity,
    #[error("the value refers to a host that no longer exists")]
    Host,
}

impl EntryValue {
    pub fn entry(&self) -> EntryId {
        match self {
            Self::Host(id, _) => EntryId::Host(*id),
            Self::Identity(id, _) => EntryId::Identity(*id),
            Self::Key(id, _) => EntryId::Key(*id),
            Self::Workspace(id, _) => EntryId::Workspace(*id),
            Self::PortForward(id, _) => EntryId::PortForward(*id),
            Self::Snippet(id, _) => EntryId::Snippet(*id),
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

    /// Since when the entry is in the Trash. `None` if this is another detail.
    pub fn deleted_at(&self) -> Option<Option<SystemTime>> {
        match self {
            Self::Host(_, HostValue::DeletedAt(at))
            | Self::Identity(_, IdentityValue::DeletedAt(at))
            | Self::Key(_, KeyValue::DeletedAt(at))
            | Self::Workspace(_, WorkspaceValue::DeletedAt(at))
            | Self::PortForward(_, PortForwardValue::DeletedAt(at))
            | Self::Snippet(_, SnippetValue::DeletedAt(at)) => Some(*at),
            _ => None,
        }
    }

    pub(crate) fn is_deletion(&self) -> bool {
        self.deleted_at().is_some()
    }

    /// Whether both are the same detail of the same entry.
    pub fn is_same_detail(&self, other: &Self) -> bool {
        self.entry() == other.entry()
            && match (self, other) {
                (Self::Host(_, own), Self::Host(_, other)) => {
                    discriminant(own) == discriminant(other)
                }
                (Self::Identity(_, own), Self::Identity(_, other)) => {
                    discriminant(own) == discriminant(other)
                }
                (Self::Key(_, own), Self::Key(_, other)) => {
                    discriminant(own) == discriminant(other)
                }
                (Self::Workspace(_, own), Self::Workspace(_, other)) => {
                    discriminant(own) == discriminant(other)
                }
                (Self::PortForward(_, own), Self::PortForward(_, other)) => {
                    discriminant(own) == discriminant(other)
                }
                (Self::Snippet(_, own), Self::Snippet(_, other)) => {
                    discriminant(own) == discriminant(other)
                }
                _ => false,
            }
    }

    /// Whether both mean the same to the user. A password can be sealed
    /// differently in each, which only the key can tell.
    pub(crate) fn means_same(&self, other: &Self, key: Option<&VaultKey>) -> bool {
        match (self.login(), other.login()) {
            (Some(own), Some(other)) => {
                own.user == other.user
                    && own.key == other.key
                    && match (&own.password, &other.password) {
                        (Some(own), Some(other)) => match key {
                            Some(key) => own.holds_same(other, key),
                            None => own == other,
                        },
                        (own, other) => own == other,
                    }
            }
            _ => self == other,
        }
    }
}

mod sealed {
    use super::{Contents, EntryId, EntryValue, SystemTime};

    /// An entry as the values that the History keeps of it.
    pub trait Values: Clone + PartialEq {
        fn id(&self) -> EntryId;

        /// Always in the same order, the deletion last.
        fn values(&self) -> Vec<EntryValue>;

        /// A value of another kind of entry changes nothing.
        fn set(&mut self, value: EntryValue);

        fn deleted_at(&self) -> Option<SystemTime>;

        fn set_deleted_at(&mut self, deleted_at: Option<SystemTime>);

        /// The list of its kind.
        fn list(contents: &mut Contents) -> &mut Vec<Self>;
    }
}
pub(crate) use sealed::Values;

/// A [`Host`], an [`Identity`], an [`SshKey`], a [`Workspace`], a [`PortForward`] or a
/// [`Snippet`].
pub trait Entry: Values {}

impl Entry for Host {}
impl Entry for Identity {}
impl Entry for SshKey {}
impl Entry for Workspace {}
impl Entry for PortForward {}
impl Entry for Snippet {}

impl Values for Host {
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
            is_production,
            terminal:
                OwnTerminalSettings {
                    theme,
                    font,
                    font_size,
                    cursor,
                    backspace,
                },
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
            HostValue::IsProduction(*is_production),
            HostValue::Theme(*theme),
            HostValue::Font(font.clone()),
            HostValue::FontSize(*font_size),
            HostValue::Cursor(*cursor),
            HostValue::Backspace(*backspace),
            HostValue::DeletedAt(*deleted_at),
        ]
        .map(|value| EntryValue::Host(*id, value))
        .to_vec()
    }

    fn set(&mut self, value: EntryValue) {
        let EntryValue::Host(_, value) = value else {
            return;
        };
        match value {
            HostValue::Name(name) => self.name = name,
            HostValue::Address(address) => self.address = address,
            HostValue::Port(port) => self.port = port,
            HostValue::Login(login) => self.login = login,
            HostValue::ForwardedKeys(keys) => self.forwarded_keys = keys,
            HostValue::Group(group) => self.group = group,
            HostValue::Tags(tags) => self.tags = tags,
            HostValue::Notes(notes) => self.notes = notes,
            HostValue::JumpHost(jump_host) => self.jump_host = jump_host,
            HostValue::IsProduction(is_production) => self.is_production = is_production,
            HostValue::Theme(theme) => self.terminal.theme = theme,
            HostValue::Font(font) => self.terminal.font = font,
            HostValue::FontSize(font_size) => self.terminal.font_size = font_size,
            HostValue::Cursor(cursor) => self.terminal.cursor = cursor,
            HostValue::Backspace(backspace) => self.terminal.backspace = backspace,
            HostValue::DeletedAt(at) => self.deleted_at = at,
        }
    }

    fn deleted_at(&self) -> Option<SystemTime> {
        self.deleted_at
    }

    fn set_deleted_at(&mut self, deleted_at: Option<SystemTime>) {
        self.deleted_at = deleted_at;
    }

    fn list(contents: &mut Contents) -> &mut Vec<Self> {
        &mut contents.hosts
    }
}

impl Values for Identity {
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

    fn set(&mut self, value: EntryValue) {
        let EntryValue::Identity(_, value) = value else {
            return;
        };
        match value {
            IdentityValue::Name(name) => self.name = name,
            IdentityValue::Login(login) => self.login = login,
            IdentityValue::DeletedAt(at) => self.deleted_at = at,
        }
    }

    fn deleted_at(&self) -> Option<SystemTime> {
        self.deleted_at
    }

    fn set_deleted_at(&mut self, deleted_at: Option<SystemTime>) {
        self.deleted_at = deleted_at;
    }

    fn list(contents: &mut Contents) -> &mut Vec<Self> {
        &mut contents.identities
    }
}

impl Values for SshKey {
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

    fn set(&mut self, value: EntryValue) {
        let EntryValue::Key(_, value) = value else {
            return;
        };
        match value {
            KeyValue::Name(name) => self.name = name,
            KeyValue::DeletedAt(at) => self.deleted_at = at,
        }
    }

    fn deleted_at(&self) -> Option<SystemTime> {
        self.deleted_at
    }

    fn set_deleted_at(&mut self, deleted_at: Option<SystemTime>) {
        self.deleted_at = deleted_at;
    }

    fn list(contents: &mut Contents) -> &mut Vec<Self> {
        &mut contents.keys
    }
}

impl Values for Workspace {
    fn id(&self) -> EntryId {
        EntryId::Workspace(self.id)
    }

    fn values(&self) -> Vec<EntryValue> {
        let Self {
            id,
            name,
            layout,
            view,
            deleted_at,
        } = self;
        [
            WorkspaceValue::Name(name.clone()),
            WorkspaceValue::Layout(layout.clone()),
            WorkspaceValue::View(*view),
            WorkspaceValue::DeletedAt(*deleted_at),
        ]
        .map(|value| EntryValue::Workspace(*id, value))
        .to_vec()
    }

    fn set(&mut self, value: EntryValue) {
        let EntryValue::Workspace(_, value) = value else {
            return;
        };
        match value {
            WorkspaceValue::Name(name) => self.name = name,
            WorkspaceValue::Layout(layout) => self.layout = layout,
            WorkspaceValue::View(view) => self.view = view,
            WorkspaceValue::DeletedAt(at) => self.deleted_at = at,
        }
    }

    fn deleted_at(&self) -> Option<SystemTime> {
        self.deleted_at
    }

    fn set_deleted_at(&mut self, deleted_at: Option<SystemTime>) {
        self.deleted_at = deleted_at;
    }

    fn list(contents: &mut Contents) -> &mut Vec<Self> {
        &mut contents.workspaces
    }
}

impl Values for PortForward {
    fn id(&self) -> EntryId {
        EntryId::PortForward(self.id)
    }

    fn values(&self) -> Vec<EntryValue> {
        let Self {
            id,
            name,
            host,
            rule,
            reconnects,
            deleted_at,
        } = self;
        [
            PortForwardValue::Name(name.clone()),
            PortForwardValue::Host(*host),
            PortForwardValue::Rule(rule.clone()),
            PortForwardValue::Reconnects(*reconnects),
            PortForwardValue::DeletedAt(*deleted_at),
        ]
        .map(|value| EntryValue::PortForward(*id, value))
        .to_vec()
    }

    fn set(&mut self, value: EntryValue) {
        let EntryValue::PortForward(_, value) = value else {
            return;
        };
        match value {
            PortForwardValue::Name(name) => self.name = name,
            PortForwardValue::Host(host) => self.host = host,
            PortForwardValue::Rule(rule) => self.rule = rule,
            PortForwardValue::Reconnects(reconnects) => self.reconnects = reconnects,
            PortForwardValue::DeletedAt(at) => self.deleted_at = at,
        }
    }

    fn deleted_at(&self) -> Option<SystemTime> {
        self.deleted_at
    }

    fn set_deleted_at(&mut self, deleted_at: Option<SystemTime>) {
        self.deleted_at = deleted_at;
    }

    fn list(contents: &mut Contents) -> &mut Vec<Self> {
        &mut contents.port_forwards
    }
}

impl Values for Snippet {
    fn id(&self) -> EntryId {
        EntryId::Snippet(self.id)
    }

    fn values(&self) -> Vec<EntryValue> {
        let Self {
            id,
            name,
            command,
            group,
            defaults,
            deleted_at,
        } = self;
        [
            SnippetValue::Name(name.clone()),
            SnippetValue::Command(command.clone()),
            SnippetValue::Group(group.clone()),
            SnippetValue::Defaults(defaults.clone()),
            SnippetValue::DeletedAt(*deleted_at),
        ]
        .map(|value| EntryValue::Snippet(*id, value))
        .to_vec()
    }

    fn set(&mut self, value: EntryValue) {
        let EntryValue::Snippet(_, value) = value else {
            return;
        };
        match value {
            SnippetValue::Name(name) => self.name = name,
            SnippetValue::Command(command) => self.command = command,
            SnippetValue::Group(group) => self.group = group,
            SnippetValue::Defaults(defaults) => self.defaults = defaults,
            SnippetValue::DeletedAt(at) => self.deleted_at = at,
        }
    }

    fn deleted_at(&self) -> Option<SystemTime> {
        self.deleted_at
    }

    fn set_deleted_at(&mut self, deleted_at: Option<SystemTime>) {
        self.deleted_at = deleted_at;
    }

    fn list(contents: &mut Contents) -> &mut Vec<Self> {
        &mut contents.snippets
    }
}

/// The values before of everything that is different after.
fn changed<T: Values>(before: &[T], after: &[T], key: &VaultKey) -> Vec<EntryValue> {
    let before: HashMap<EntryId, &T> = before.iter().map(|entry| (entry.id(), entry)).collect();
    after
        .iter()
        .filter_map(|after| Some((*before.get(&after.id())?, after)))
        .filter(|(before, after)| before != after)
        .flat_map(|(before, after)| before.values().into_iter().zip(after.values()))
        .filter(|(before, after)| !before.means_same(after, Some(key)))
        .map(|(before, _)| before)
        .collect()
}

fn values_of<T: Values>(entries: &[T], entry: EntryId) -> Option<Vec<EntryValue>> {
    let entry = entries.iter().find(|known| known.id() == entry)?;
    Some(entry.values())
}

fn set_in<T: Values>(entries: &mut [T], value: EntryValue) {
    let Some(entry) = entries.iter_mut().find(|e| e.id() == value.entry()) else {
        return;
    };
    let is_deletion = value.is_deletion();
    entry.set(value);
    // With its old time, the Trash could purge it at once.
    if is_deletion && entry.deleted_at().is_some() {
        entry.set_deleted_at(Some(SystemTime::now()));
    }
}

/// Drops the oldest changes that go beyond [`CHANGES_PER_ENTRY`].
pub(crate) fn drop_oldest(history: &mut Vec<Change>) {
    let mut left: HashMap<EntryId, usize> = HashMap::new();
    for change in &*history {
        *left.entry(change.before.entry()).or_default() += 1;
    }
    // The oldest come first.
    history.retain(|change| {
        let left = left.entry(change.before.entry()).or_default();
        let is_kept = *left <= CHANGES_PER_ENTRY;
        *left -= 1;
        is_kept
    });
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

    pub(crate) fn set(&mut self, value: EntryValue) -> Result<(), MissingReference> {
        self.check_references(&value)?;
        match value.entry() {
            EntryId::Host(_) => set_in(&mut self.hosts, value),
            EntryId::Identity(_) => set_in(&mut self.identities, value),
            EntryId::Key(_) => set_in(&mut self.keys, value),
            EntryId::Workspace(_) => set_in(&mut self.workspaces, value),
            EntryId::PortForward(_) => set_in(&mut self.port_forwards, value),
            EntryId::Snippet(_) => set_in(&mut self.snippets, value),
        }
        Ok(())
    }

    /// What a detail was changed to: the value before its next change, or else the
    /// one that applies now. `None` if the change or its entry does not exist.
    pub fn value_after(&self, change: &Change) -> Option<EntryValue> {
        let is_same_detail = |value: &EntryValue| value.is_same_detail(&change.before);
        let since = self
            .history
            .iter()
            .skip_while(|known| known.id != change.id);
        since.clone().next()?;
        let mut later = since.skip(1).map(|change| &change.before);
        if let Some(next) = later.find(|value| is_same_detail(value)) {
            return Some(next.clone());
        }
        self.current_value(&change.before)
    }

    /// What applies now for the detail that `value` is about. `None` if its entry
    /// does not exist.
    pub fn current_value(&self, value: &EntryValue) -> Option<EntryValue> {
        let entry = value.entry();
        let now = values_of(&self.hosts, entry)
            .or_else(|| values_of(&self.identities, entry))
            .or_else(|| values_of(&self.keys, entry))
            .or_else(|| values_of(&self.workspaces, entry))
            .or_else(|| values_of(&self.port_forwards, entry))
            .or_else(|| values_of(&self.snippets, entry))?;
        now.into_iter().find(|now| now.is_same_detail(value))
    }

    /// Whether everything that the value refers to still exists, as
    /// [`Self::bring_back`] needs it.
    ///
    /// What is in the Trash still exists. So does a Jump Host that does not: a
    /// Host behind it keeps naming it, or it would be connected to directly. The
    /// Host of a Port Forward is no different.
    pub fn check_references(&self, value: &EntryValue) -> Result<(), MissingReference> {
        let keys: &[KeyId] = match value {
            EntryValue::Host(_, HostValue::Login(HostLogin::Identity(id))) => {
                return match self.identities.iter().any(|identity| identity.id == *id) {
                    true => Ok(()),
                    false => Err(MissingReference::Identity),
                };
            }
            EntryValue::Host(_, HostValue::ForwardedKeys(keys)) => keys,
            EntryValue::Workspace(_, WorkspaceValue::Layout(layout)) => {
                return match layout.terminals().all(|terminal| self.has_host(terminal)) {
                    true => Ok(()),
                    false => Err(MissingReference::Host),
                };
            }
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

    /// Whether the Host of the terminal exists, if it is for one.
    fn has_host(&self, terminal: &SavedTerminal) -> bool {
        match terminal {
            SavedTerminal::Host(id) => self.hosts.iter().any(|host| host.id == *id),
            SavedTerminal::LocalShell => true,
        }
    }

    /// Takes the Hosts that no longer exist out of all layouts. A Workspace of which
    /// nothing is left is deleted for good.
    pub(crate) fn drop_missing_hosts(&mut self) {
        for mut workspace in mem::take(&mut self.workspaces) {
            match workspace
                .layout
                .without(|terminal| !self.has_host(terminal))
            {
                Some(layout) => {
                    workspace.layout = layout;
                    self.workspaces.push(workspace);
                }
                None => self.forget(EntryId::Workspace(workspace.id)),
            }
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
        let workspaces = changed(&before.workspaces, &self.workspaces, key);
        let changed = hosts
            .into_iter()
            .chain(identities)
            .chain(keys)
            .chain(workspaces)
            .chain(changed(&before.port_forwards, &self.port_forwards, key))
            .chain(changed(&before.snippets, &self.snippets, key));
        self.history.extend(changed.map(|before| Change {
            id: ChangeId::random(),
            at,
            device,
            before,
        }));
        drop_oldest(&mut self.history);
    }

    /// Ends the Conflicts whose other value applies by now, such as after the user has
    /// typed it.
    pub(crate) fn end_settled_conflicts(&mut self, key: &VaultKey) {
        let is_settled = |conflict: &Conflict| {
            let now = self.current_value(&conflict.other);
            now.is_some_and(
                |now| match (now.deleted_at(), conflict.other.deleted_at()) {
                    // The time does not matter.
                    (Some(now), Some(other)) => now.is_some() == other.is_some(),
                    _ => now.means_same(&conflict.other, Some(key)),
                },
            )
        };
        let mut conflicts = self.conflicts.clone();
        conflicts.retain(|conflict| !is_settled(conflict));
        self.conflicts = conflicts;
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
    KeyValue,
    WorkspaceValue,
    PortForwardValue,
    SnippetValue
);
