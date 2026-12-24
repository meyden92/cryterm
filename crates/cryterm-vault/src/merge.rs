//! Bringing two states of a Vault together, and the values on which they
//! disagree.
//!
//! What applies never depends on a clock: of two different new values, it is the
//! one of the Sync Server.
//!
//! What means the same on both sides keeps the bytes and the order of the Sync
//! Server. Otherwise two devices would send each other the same Vault forever.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    time::SystemTime,
};

use cryterm_sync_protocol::DeviceId;

use crate::{
    contents::{
        Contents, Host, HostId, HostLogin, Identity, IdentityId, KeyId, KnownHost, Login,
        PortForward, PortForwardId, SavedTerminal, SnippetId, Workspace, WorkspaceId, logins_mut,
    },
    hide_in_debug,
    history::{
        Change, Conflict, ConflictId, Entry, EntryId, EntryValue, HostValue, MissingReference,
        PortForwardValue, Values, WorkspaceValue, drop_oldest,
    },
    layout::Layout,
    secret::VaultKey,
    sync::{Device, RemovalKind, Shared},
    terminal::{Shortcuts, TerminalSettings},
    vault::VaultError,
};

pub struct Merged {
    pub shared: Shared,
    /// Whether the Sync Server lacks something.
    pub differs_from_server: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    KeepCurrent,
    UseOther,
}

impl Shared {
    /// Brings together what this device and the Sync Server have. `base` is the
    /// last state they had in common. Without one, entries that look the same
    /// become one.
    ///
    /// All three have to be sealed with `key`. `Damaged` if something is not.
    pub fn merge(
        base: Option<&Self>,
        own: &Self,
        server: &Self,
        key: &VaultKey,
        device: DeviceId,
    ) -> Result<Merged, VaultError> {
        let mut shared = match base {
            Some(base) if own == base => server.clone(),
            Some(base) => Self::merge_changes(base, own, server, key, device),
            None => {
                let nothing = Contents::empty().shared();
                Self::merge_changes(&nothing, &own.with_ids_of(server), server, key, device)
            }
        };
        // No device changes its key, unless somebody has changed its app.
        for device in &mut shared.devices {
            let known = own.devices.iter().find(|known| known.id == device.id);
            if let Some(&key) = known.and_then(Device::genuine_key) {
                device.public_key = key;
            }
        }
        // What does not open could never be sealed with another key again.
        if shared
            .sealed_secrets_mut()
            .any(|sealed| sealed.unseal(key).is_none())
        {
            return Err(VaultError::Damaged);
        }
        Ok(Merged {
            differs_from_server: shared != *server,
            shared,
        })
    }

    fn merge_changes(
        base: &Self,
        own: &Self,
        server: &Self,
        key: &VaultKey,
        device: DeviceId,
    ) -> Self {
        let mut merge = Merge {
            key: Some(key),
            device: Some(device),
            used_here: newly_used(base, own),
            used_there: newly_used(base, server),
            newly_disputed: own
                .conflicts
                .iter()
                .chain(&server.conflicts)
                .filter(|conflict| base.conflicts.iter().all(|known| known.id != conflict.id))
                .map(Past::entry)
                .collect(),
            history: &server.history,
            kept: HashSet::new(),
            purged: Vec::new(),
            conflicts: Vec::new(),
        };
        let mut contents = Contents {
            hosts: merge.entries(&base.hosts, &own.hosts, &server.hosts),
            identities: merge.entries(&base.identities, &own.identities, &server.identities),
            keys: merge.entries(&base.keys, &own.keys, &server.keys),
            workspaces: {
                let own = merge.workspaces_of(own, base);
                let server = merge.workspaces_of(server, base);
                merge.entries(&base.workspaces, &own, &server)
            },
            port_forwards: merge.entries(
                &base.port_forwards,
                &own.port_forwards,
                &server.port_forwards,
            ),
            snippets: merge.entries(&base.snippets, &own.snippets, &server.snippets),
            known_hosts: known_hosts(
                &base.known_hosts,
                &merge.known_hosts_of(own, base),
                &merge.known_hosts_of(server, base),
            ),
            risky_patterns: merge_set(
                &base.risky_patterns,
                &own.risky_patterns,
                &server.risky_patterns,
            ),
            terminal: terminal_settings(&base.terminal, &own.terminal, &server.terminal),
            shortcuts: Shortcuts {
                mac: shortcuts(
                    &base.shortcuts.mac,
                    &own.shortcuts.mac,
                    &server.shortcuts.mac,
                ),
                other: shortcuts(
                    &base.shortcuts.other,
                    &own.shortcuts.other,
                    &server.shortcuts.other,
                ),
            },
            devices: devices(&base.devices, &own.devices, &server.devices),
            recovery: newer(&base.recovery, &own.recovery, &server.recovery),
            conflicts: Vec::new(),
            history: Vec::new(),
            // These are not shared.
            settings: Contents::empty().settings,
            sync: None,
            unconfirmed_recovery_code: None,
            last_key_number: 0,
        };
        for entry in std::mem::take(&mut merge.purged) {
            match entry {
                EntryId::Host(id) => contents.purge_host(id),
                EntryId::Identity(id) => contents.purge_identity(id),
                EntryId::Key(id) => contents.purge_key(id),
                EntryId::Workspace(id) => contents.purge_workspace(id),
                EntryId::PortForward(id) => contents.purge_port_forward(id),
                EntryId::Snippet(id) => contents.purge_snippet(id),
            }
        }
        // Those that both have deleted for good can be back in a Workspace.
        contents.drop_missing_hosts();

        let existing: HashSet<EntryId> = ids(&contents.hosts)
            .chain(ids(&contents.identities))
            .chain(ids(&contents.keys))
            .chain(ids(&contents.workspaces))
            .chain(ids(&contents.port_forwards))
            .chain(ids(&contents.snippets))
            .collect();
        contents.history = merge.past(&base.history, &own.history, &server.history);
        contents
            .history
            .retain(|change| existing.contains(&change.before.entry()));
        drop_oldest(&mut contents.history);
        let conflicts = merge.past(&base.conflicts, &own.conflicts, &server.conflicts);
        for conflict in conflicts.into_iter().chain(merge.conflicts) {
            let is_on_server = server.conflicts.iter().any(|known| known.id == conflict.id);
            if existing.contains(&conflict.other.entry())
                && (is_on_server || !is_known(&contents.conflicts, &conflict, Some(key)))
            {
                contents.conflicts.push(conflict);
            }
        }
        contents.end_settled_conflicts(key);
        contents.shared()
    }

    /// The same with the IDs of `server` for everything that is there as well.
    fn with_ids_of(&self, server: &Self) -> Self {
        let mut own = self.clone();
        let keys = pairs(&own.keys, &server.keys, |key| Some(key.fingerprint.clone()));
        own.replace_ids(&keys);
        let identities = pairs(&own.identities, &server.identities, |identity| {
            Some((identity.name.clone(), identity.login.user.clone()))
        });
        own.replace_ids(&identities);
        // Behind a Jump Host that was paired, there may be more.
        loop {
            let hosts = pairs(&own.hosts, &server.hosts, |host| {
                let user = match &host.login {
                    HostLogin::Own(login) => &login.user,
                    HostLogin::Identity(id) => {
                        let mut identities = own.identities.iter().chain(&server.identities);
                        &identities.find(|identity| identity.id == *id)?.login.user
                    }
                };
                let address = host.address.to_lowercase();
                Some((address, host.port, user.clone(), host.jump_host))
            });
            if hosts.is_empty() {
                break;
            }
            own.replace_ids(&hosts);
        }
        // These are only the same if their Hosts are.
        let workspaces = pairs(&own.workspaces, &server.workspaces, |workspace| {
            Some((workspace.name.clone(), workspace.layout.clone()))
        });
        own.replace_ids(&workspaces);
        let port_forwards = pairs(&own.port_forwards, &server.port_forwards, |port_forward| {
            let PortForward {
                name, host, rule, ..
            } = port_forward;
            Some((name.clone(), *host, rule.clone()))
        });
        own.replace_ids(&port_forwards);
        let snippets = pairs(&own.snippets, &server.snippets, |snippet| {
            Some((snippet.name.clone(), snippet.command.clone()))
        });
        own.replace_ids(&snippets);
        own
    }

    fn replace_ids(&mut self, new: &HashMap<EntryId, EntryId>) {
        let host = |id: &mut HostId| {
            if let Some(EntryId::Host(new)) = new.get(&EntryId::Host(*id)) {
                *id = *new;
            }
        };
        let identity = |id: &mut IdentityId| {
            if let Some(EntryId::Identity(new)) = new.get(&EntryId::Identity(*id)) {
                *id = *new;
            }
        };
        let key = |id: &mut KeyId| {
            if let Some(EntryId::Key(new)) = new.get(&EntryId::Key(*id)) {
                *id = *new;
            }
        };
        let workspace = |id: &mut WorkspaceId| {
            if let Some(EntryId::Workspace(new)) = new.get(&EntryId::Workspace(*id)) {
                *id = *new;
            }
        };
        let port_forward = |id: &mut PortForwardId| {
            if let Some(EntryId::PortForward(new)) = new.get(&EntryId::PortForward(*id)) {
                *id = *new;
            }
        };
        let snippet = |id: &mut SnippetId| {
            if let Some(EntryId::Snippet(new)) = new.get(&EntryId::Snippet(*id)) {
                *id = *new;
            }
        };
        let in_layout = |layout: &mut Layout<SavedTerminal>| {
            layout.for_each_mut(&mut |terminal| {
                if let SavedTerminal::Host(id) = terminal {
                    host(id);
                }
            });
        };
        let in_host_login = |login: &mut HostLogin| {
            if let HostLogin::Identity(id) = login {
                identity(id);
            }
        };

        for own in &mut self.hosts {
            host(&mut own.id);
            in_host_login(&mut own.login);
            own.forwarded_keys.iter_mut().for_each(key);
            own.jump_host.iter_mut().for_each(host);
        }
        self.identities
            .iter_mut()
            .for_each(|own| identity(&mut own.id));
        self.keys.iter_mut().for_each(|own| key(&mut own.id));
        for login in logins_mut(&mut self.hosts, &mut self.identities) {
            login.key.iter_mut().for_each(key);
        }
        for own in &mut self.workspaces {
            workspace(&mut own.id);
            in_layout(&mut own.layout);
        }
        for own in &mut self.port_forwards {
            port_forward(&mut own.id);
            host(&mut own.host);
        }
        self.snippets
            .iter_mut()
            .for_each(|own| snippet(&mut own.id));
        for known in &mut self.known_hosts {
            known.jump_host.iter_mut().for_each(host);
        }
        let past = self.history.iter_mut().map(|change| &mut change.before);
        let conflicts = self
            .conflicts
            .iter_mut()
            .map(|conflict| &mut conflict.other);
        for value in past.chain(conflicts) {
            match value {
                EntryValue::Host(id, value) => {
                    host(id);
                    match value {
                        HostValue::Login(login) => in_host_login(login),
                        HostValue::ForwardedKeys(keys) => keys.iter_mut().for_each(key),
                        HostValue::JumpHost(jump_host) => jump_host.iter_mut().for_each(host),
                        HostValue::Name(_)
                        | HostValue::Address(_)
                        | HostValue::Port(_)
                        | HostValue::Group(_)
                        | HostValue::Tags(_)
                        | HostValue::Notes(_)
                        | HostValue::IsProduction(_)
                        | HostValue::Theme(_)
                        | HostValue::Font(_)
                        | HostValue::FontSize(_)
                        | HostValue::Cursor(_)
                        | HostValue::Backspace(_)
                        | HostValue::DeletedAt(_) => {}
                    }
                }
                EntryValue::Identity(id, _) => identity(id),
                EntryValue::Key(id, _) => key(id),
                EntryValue::Workspace(id, value) => {
                    workspace(id);
                    if let WorkspaceValue::Layout(layout) = value {
                        in_layout(layout);
                    }
                }
                EntryValue::PortForward(id, value) => {
                    port_forward(id);
                    if let PortForwardValue::Host(id) = value {
                        host(id);
                    }
                }
                EntryValue::Snippet(id, _) => snippet(id),
            }
            if let Some(login) = value.login_mut() {
                login.key.iter_mut().for_each(key);
            }
        }
    }
}

/// Which entries of this device are the same as one on the Sync Server under
/// another ID. Those that are in use come before those in the Trash.
fn pairs<T: Values, L: Eq + std::hash::Hash>(
    own: &[T],
    server: &[T],
    look: impl Fn(&T) -> Option<L>,
) -> HashMap<EntryId, EntryId> {
    let on_both: HashSet<EntryId> = {
        let own: HashSet<EntryId> = ids(own).collect();
        ids(server).filter(|id| own.contains(id)).collect()
    };
    let mut free: HashMap<L, Vec<EntryId>> = HashMap::new();
    for entry in in_use_first(server).filter(|entry| !on_both.contains(&entry.id())) {
        if let Some(look) = look(entry) {
            free.entry(look).or_default().push(entry.id());
        }
    }
    in_use_first(own)
        .filter(|entry| !on_both.contains(&entry.id()))
        .filter_map(|entry| {
            let same = free.get_mut(&look(entry)?)?;
            (!same.is_empty()).then(|| (entry.id(), same.remove(0)))
        })
        .collect()
}

fn in_use_first<T: Values>(entries: &[T]) -> impl Iterator<Item = &T> {
    let in_use = entries.iter().filter(|entry| entry.deleted_at().is_none());
    in_use.chain(entries.iter().filter(|entry| entry.deleted_at().is_some()))
}

fn ids<T: Values>(entries: &[T]) -> impl Iterator<Item = EntryId> {
    entries.iter().map(Values::id)
}

/// What the entries refer to and did not before.
fn newly_used(base: &Shared, now: &Shared) -> HashSet<EntryId> {
    let before = references(base);
    let now = references(now).into_iter();
    now.filter(|reference| !before.contains(reference))
        .map(|reference| reference.to)
        .collect()
}

/// Where this detail was last changed.
fn device_that_changed(history: &[Change], detail: &EntryValue) -> Option<DeviceId> {
    let mut newest_first = history.iter().rev();
    newest_first
        .find(|change| change.before.is_same_detail(detail))?
        .device
}

/// One entry that uses another.
#[derive(PartialEq, Eq, Hash)]
struct Reference {
    from: EntryId,
    to: EntryId,
    /// A Host can use a key both to log in and to forward it.
    is_forwarded: bool,
}

fn references(shared: &Shared) -> HashSet<Reference> {
    let mut references = HashSet::new();
    let mut add = |from, to, is_forwarded| {
        references.insert(Reference {
            from,
            to,
            is_forwarded,
        });
    };
    // Without `..`, so that no new field is forgotten here.
    for Host {
        id,
        name: _,
        address: _,
        port: _,
        login,
        forwarded_keys,
        group: _,
        tags: _,
        notes: _,
        jump_host,
        is_production: _,
        terminal: _,
        last_used: _,
        deleted_at: _,
    } in &shared.hosts
    {
        let from = EntryId::Host(*id);
        match login {
            HostLogin::Own(Login { key: Some(key), .. }) => add(from, EntryId::Key(*key), false),
            HostLogin::Own(_) => {}
            HostLogin::Identity(identity) => add(from, EntryId::Identity(*identity), false),
        }
        for key in forwarded_keys {
            add(from, EntryId::Key(*key), true);
        }
        if let Some(jump_host) = jump_host {
            add(from, EntryId::Host(*jump_host), false);
        }
    }
    for Identity {
        id,
        name: _,
        login,
        deleted_at: _,
    } in &shared.identities
    {
        if let Some(key) = login.key {
            add(EntryId::Identity(*id), EntryId::Key(key), false);
        }
    }
    for Workspace {
        id,
        name: _,
        layout,
        view: _,
        deleted_at: _,
    } in &shared.workspaces
    {
        for terminal in layout.terminals() {
            if let SavedTerminal::Host(host) = terminal {
                add(EntryId::Workspace(*id), EntryId::Host(*host), false);
            }
        }
    }
    for PortForward {
        id,
        name: _,
        host,
        rule: _,
        reconnects: _,
        deleted_at: _,
    } in &shared.port_forwards
    {
        add(EntryId::PortForward(*id), EntryId::Host(*host), false);
    }
    references
}

struct Merge<'a> {
    /// Without it, two secrets count as different if they were sealed one by
    /// one.
    key: Option<&'a VaultKey>,
    /// This device.
    device: Option<DeviceId>,
    /// What only came into use on this device, and on the Sync Server.
    used_here: HashSet<EntryId>,
    used_there: HashSet<EntryId>,
    /// Entries with a Conflict that is not in the common state. It can hold what a
    /// third device has entered.
    newly_disputed: HashSet<EntryId>,
    /// The changes that the Sync Server has.
    history: &'a [Change],
    /// Entries that one side has deleted for good, but not the other.
    kept: HashSet<EntryId>,
    /// Entries that are deleted for good. They are still in the result, with
    /// everything that refers to them.
    purged: Vec<EntryId>,
    conflicts: Vec<Conflict>,
}

impl Merge<'_> {
    fn entries<T: Values>(&mut self, base: &[T], own: &[T], server: &[T]) -> Vec<T> {
        let by_id =
            |entries: &'_ [T]| -> HashMap<EntryId, usize> { ids(entries).zip(0..).collect() };
        let (in_base, in_own, in_server) = (by_id(base), by_id(own), by_id(server));
        let mut merged = Vec::with_capacity(server.len());
        for entry in server {
            let id = entry.id();
            let base = in_base.get(&id).map(|index| &base[*index]);
            match (base, in_own.get(&id)) {
                (base, Some(index)) => merged.push(self.entry(base, &own[*index], entry)),
                (None, None) => merged.push(entry.clone()),
                (Some(base), None) => {
                    let is_used = self.used_there.contains(&id);
                    if !self.keeps(base, entry, is_used, self.device) {
                        self.purged.push(id);
                    }
                    merged.push(entry.clone());
                }
            }
        }
        for entry in own.iter().filter(|own| !in_server.contains_key(&own.id())) {
            let id = entry.id();
            if let Some(index) = in_base.get(&id) {
                let is_used = self.used_here.contains(&id);
                if !self.keeps(&base[*index], entry, is_used, None) {
                    self.purged.push(id);
                }
            }
            merged.push(entry.clone());
        }
        merged
    }

    /// Whether an entry stays that only one side has deleted for good. If the
    /// other one has it in the Trash, they agree.
    fn keeps<T: Values>(
        &mut self,
        base: &T,
        other: &T,
        is_newly_used: bool,
        deleted_by: Option<DeviceId>,
    ) -> bool {
        let is_in_use = other.deleted_at().is_none();
        let is_disputed = self.newly_disputed.contains(&other.id());
        if !(is_newly_used || is_in_use && (is_disputed || self.is_changed(base, other))) {
            return false;
        }
        self.kept.insert(other.id());
        if is_in_use {
            let deleted_at = base.deleted_at().unwrap_or_else(SystemTime::now);
            self.add_deletion(other, deleted_at, deleted_by);
        }
        true
    }

    /// The host keys of one side. Those behind a Jump Host that it has deleted for
    /// good come back if the Jump Host stays. Otherwise the app would ask about the
    /// next host key there, also if it is another one.
    fn known_hosts_of(&self, side: &Shared, base: &Shared) -> Vec<KnownHost> {
        let comes_back = |known: &&KnownHost| {
            known.jump_host.is_some_and(|id| {
                self.kept.contains(&EntryId::Host(id)) && side.hosts.iter().all(|it| it.id != id)
            })
        };
        let back = base.known_hosts.iter().filter(comes_back);
        side.known_hosts.iter().chain(back).cloned().collect()
    }

    /// The Workspaces of one side. Whatever they have only lost with a Host that it has
    /// deleted for good comes back if the Host stays. They come back with all their
    /// Hosts, because the merge takes out those that do not stay.
    fn workspaces_of(&mut self, side: &Shared, base: &Shared) -> Vec<Workspace> {
        let is_gone = |terminal: &SavedTerminal| match terminal {
            SavedTerminal::Host(id) => side.hosts.iter().all(|host| host.id != *id),
            SavedTerminal::LocalShell => false,
        };
        let mut workspaces = side.workspaces.clone();
        for before in &base.workspaces {
            let stays = |terminal: &SavedTerminal| match terminal {
                SavedTerminal::Host(id) => self.kept.contains(&EntryId::Host(*id)),
                SavedTerminal::LocalShell => false,
            };
            let mut terminals = before.layout.terminals();
            if !terminals.any(|terminal| is_gone(terminal) && stays(terminal)) {
                continue;
            }
            let left = before.layout.clone().without(is_gone);
            let after = workspaces.iter_mut().find(|it| it.id == before.id);
            match (after, left) {
                // Taken out one by one, the Hosts may have left other shares.
                (Some(after), Some(left)) if after.layout.is_split_like(&left) => {
                    after.layout = before.layout.clone();
                }
                (None, None) => {
                    self.kept.insert(EntryId::Workspace(before.id));
                    workspaces.push(before.clone());
                }
                _ => {}
            }
        }
        workspaces
    }

    fn is_changed<T: Values>(&self, before: &T, after: &T) -> bool {
        before != after
            && before
                .values()
                .iter()
                .zip(&after.values())
                .any(|(before, after)| !before.means_same(after, self.key))
    }

    /// One entry that both sides have.
    fn entry<T: Values>(&mut self, base: Option<&T>, own: &T, server: &T) -> T {
        if own == server || Some(own) == base {
            // The deletion is the only detail that depends on others.
            let is_newly_used = self.used_here.contains(&own.id());
            if !(is_newly_used && server.deleted_at().is_some()) {
                return server.clone();
            }
        }
        let mut merged = server.clone();
        let before = base.map(Values::values);
        let values = own.values().into_iter().zip(server.values());
        for (index, (own, server)) in values.enumerate() {
            if own.is_deletion() {
                continue;
            }
            let base = before.as_ref().map(|values| &values[index]);
            match self.value(base, own, server) {
                Chosen::Server => {}
                Chosen::Other(value) => merged.set(value),
                Chosen::ServerDespite(own) => self.add_conflict(own, self.device),
            }
        }
        merged.set_deleted_at(self.deletion(base, own, server));
        merged
    }

    fn value(&self, base: Option<&EntryValue>, own: EntryValue, server: EntryValue) -> Chosen {
        if own.means_same(&server, self.key) {
            return Chosen::Server;
        }
        match (base, own, server) {
            (
                base,
                EntryValue::Host(id, HostValue::Tags(own)),
                EntryValue::Host(_, HostValue::Tags(server)),
            ) => {
                let base = match base {
                    Some(EntryValue::Host(_, HostValue::Tags(base))) => base.as_slice(),
                    _ => &[],
                };
                let tags = merge_set(base, &own, &server);
                Chosen::Other(EntryValue::Host(id, HostValue::Tags(tags)))
            }
            (
                base,
                EntryValue::Host(id, HostValue::ForwardedKeys(own)),
                EntryValue::Host(_, HostValue::ForwardedKeys(server)),
            ) => {
                let base = match base {
                    Some(EntryValue::Host(_, HostValue::ForwardedKeys(base))) => base.as_slice(),
                    _ => &[],
                };
                let keys = merge_set(base, &own, &server);
                Chosen::Other(EntryValue::Host(id, HostValue::ForwardedKeys(keys)))
            }
            (Some(base), own, _) if own.means_same(base, self.key) => Chosen::Server,
            (Some(base), own, server) if server.means_same(base, self.key) => Chosen::Other(own),
            (_, own, _) => Chosen::ServerDespite(own),
        }
    }

    fn deletion<T: Values>(&mut self, base: Option<&T>, own: &T, server: &T) -> Option<SystemTime> {
        let id = server.id();
        let (deleted_at, used, is_newly_used, deleted_by) =
            match (own.deleted_at(), server.deleted_at()) {
                (None, None) => return None,
                (Some(_), Some(at)) => return Some(at),
                (Some(at), None) => (at, server, self.used_there.contains(&id), self.device),
                (None, Some(at)) => {
                    let mut values = server.values();
                    let value = values.pop().expect("the deletion comes last");
                    let device = device_that_changed(self.history, &value);
                    (at, own, self.used_here.contains(&id), device)
                }
            };
        // Without a common state, what is in use wins.
        let base = base?;
        // The other side has restored it, and this one has not touched it.
        if base.deleted_at() == Some(deleted_at) {
            return None;
        }
        if is_newly_used || self.is_changed(base, used) {
            self.add_deletion(used, deleted_at, deleted_by);
            return None;
        }
        Some(deleted_at)
    }

    /// A Conflict about an entry that stays, although it was deleted.
    fn add_deletion<T: Values>(
        &mut self,
        entry: &T,
        deleted_at: SystemTime,
        device: Option<DeviceId>,
    ) {
        let mut deleted = entry.clone();
        deleted.set_deleted_at(Some(deleted_at));
        let value = deleted.values().pop().expect("the deletion comes last");
        self.add_conflict(value, device);
    }

    fn add_conflict(&mut self, other: EntryValue, device: Option<DeviceId>) {
        self.conflicts.push(Conflict {
            id: ConflictId::random(),
            at: SystemTime::now(),
            device,
            other,
        });
    }

    /// The changes or the Conflicts of both sides. What is in the common state,
    /// but not on one side, was dropped there, unless its entry was.
    fn past<T: Past>(&self, base: &[T], own: &[T], server: &[T]) -> Vec<T> {
        let ids = |past: &[T]| past.iter().map(Past::id).collect::<HashSet<_>>();
        let (in_base, in_own, in_server) = (ids(base), ids(own), ids(server));
        let stays = |past: &&T, on_other_side: &HashSet<T::Id>| {
            on_other_side.contains(&past.id())
                || !in_base.contains(&past.id())
                || self.kept.contains(&past.entry())
        };
        let from_server = server.iter().filter(|past| stays(past, &in_own));
        let only_own = own.iter().filter(|past| !in_server.contains(&past.id()));
        let from_own = only_own.filter(|past| stays(past, &in_server));
        from_server.chain(from_own).cloned().collect()
    }
}

enum Chosen {
    Server,
    Other(EntryValue),
    /// The value of the Sync Server, although this device has set another.
    ServerDespite(EntryValue),
}

/// Something that is kept about an entry.
trait Past: Clone {
    type Id: Copy + Eq + std::hash::Hash;

    fn id(&self) -> Self::Id;

    fn entry(&self) -> EntryId;
}

impl Past for Change {
    type Id = crate::history::ChangeId;

    fn id(&self) -> Self::Id {
        self.id
    }

    fn entry(&self) -> EntryId {
        self.before.entry()
    }
}

impl Past for Conflict {
    type Id = ConflictId;

    fn id(&self) -> Self::Id {
        self.id
    }

    fn entry(&self) -> EntryId {
        self.other.entry()
    }
}

/// Whether there is a Conflict about the same detail with the same value. The
/// time of a deletion does not matter.
fn is_known(conflicts: &[Conflict], new: &Conflict, key: Option<&VaultKey>) -> bool {
    conflicts.iter().any(|known| {
        known.other.is_same_detail(&new.other)
            && (new.other.is_deletion() || known.other.means_same(&new.other, key))
    })
}

/// What applies of something that has neither a History nor Conflicts.
fn newer<T: Clone + PartialEq>(base: &T, own: &T, server: &T) -> T {
    match own != base && server == base {
        true => own.clone(),
        false => server.clone(),
    }
}

fn terminal_settings(
    base: &TerminalSettings,
    own: &TerminalSettings,
    server: &TerminalSettings,
) -> TerminalSettings {
    TerminalSettings {
        theme: newer(&base.theme, &own.theme, &server.theme),
        font: newer(&base.font, &own.font, &server.font),
        font_size: newer(&base.font_size, &own.font_size, &server.font_size),
        cursor: newer(&base.cursor, &own.cursor, &server.cursor),
        backspace: newer(&base.backspace, &own.backspace, &server.backspace),
    }
}

/// Command by command. One that is missing has its default, which is a value as well.
fn shortcuts(
    base: &BTreeMap<String, Option<String>>,
    own: &BTreeMap<String, Option<String>>,
    server: &BTreeMap<String, Option<String>>,
) -> BTreeMap<String, Option<String>> {
    let commands = own.keys().chain(server.keys());
    commands
        .filter_map(|id| {
            let shortcut = newer(&base.get(id), &own.get(id), &server.get(id))?;
            Some((id.clone(), shortcut.clone()))
        })
        .collect()
}

/// What the Sync Server has without what this device removed, then what this
/// device added.
fn merge_set<T: Clone + PartialEq>(base: &[T], own: &[T], server: &[T]) -> Vec<T> {
    let mut merged = server.to_vec();
    merged.retain(|item| own.contains(item) || !base.contains(item));
    for item in own {
        if !base.contains(item) && !merged.contains(item) {
            merged.push(item.clone());
        }
    }
    merged
}

fn known_hosts(base: &[KnownHost], own: &[KnownHost], server: &[KnownHost]) -> Vec<KnownHost> {
    let way = |known: &KnownHost| (known.address.to_lowercase(), known.port, known.jump_host);
    let by_way = |known: &[KnownHost]| -> HashMap<_, Vec<String>> {
        let keys = known.iter().map(|known| (way(known), known.keys.clone()));
        keys.collect()
    };
    let (in_base, in_own, in_server) = (by_way(base), by_way(own), by_way(server));
    let new = own
        .iter()
        .filter(|known| !in_server.contains_key(&way(known)));
    let all = server.iter().chain(new);
    all.filter_map(|known| {
        let of = |side: &HashMap<_, Vec<String>>| side.get(&way(known)).cloned();
        let [base, own, server] = [&in_base, &in_own, &in_server].map(of);
        let [base, own, server] = [base, own, server].map(Option::unwrap_or_default);
        let keys = merge_set(&base, &own, &server);
        (!keys.is_empty()).then(|| KnownHost {
            keys,
            ..known.clone()
        })
    })
    .collect()
}

fn devices(base: &[Device], own: &[Device], server: &[Device]) -> Vec<Device> {
    let find = |devices: &'_ [Device], id| devices.iter().find(|device| device.id == id).cloned();
    let both = server.iter().map(|server| {
        let Some(own) = find(own, server.id) else {
            return server.clone();
        };
        let is_renamed_here = find(base, server.id)
            .is_some_and(|base| base.name == server.name && base.name != own.name);
        let is_lost_here = own
            .removed
            .is_some_and(|removal| removal.kind == RemovalKind::Lost);
        let is_lost = server
            .removed
            .is_some_and(|removal| removal.kind == RemovalKind::Lost);
        Device {
            name: match is_renamed_here {
                true => own.name,
                false => server.name.clone(),
            },
            pushes: own.pushes.max(server.pushes),
            removed: match is_lost_here && !is_lost {
                true => own.removed,
                false => server.removed.or(own.removed),
            },
            ..server.clone()
        }
    });
    let new = own.iter().filter(|own| find(server, own.id).is_none());
    both.chain(new.cloned()).collect()
}

/// Sets all details of an entry. What is none of them, such as its last use, stays
/// as it is.
fn set_all<T: Values>(entry: &mut T, from: &T, existing_keys: &HashSet<KeyId>) {
    for mut value in from.values() {
        if let Some(login) = value.login_mut() {
            login.key = login.key.filter(|key| existing_keys.contains(key));
        }
        if let EntryValue::Host(_, HostValue::ForwardedKeys(keys)) = &mut value {
            keys.retain(|key| existing_keys.contains(key));
        }
        entry.set(value);
    }
}

impl Contents {
    pub fn conflicts_of(&self, entry: EntryId) -> impl Iterator<Item = &Conflict> {
        let conflicts = self.conflicts.iter();
        conflicts.filter(move |conflict| conflict.other.entry() == entry)
    }

    /// Ends a Conflict. If the other value cannot be used, nothing changes. An ID
    /// that does not exist changes nothing.
    pub fn resolve(
        &mut self,
        conflict: ConflictId,
        resolution: Resolution,
    ) -> Result<(), MissingReference> {
        let found = self.conflicts.iter().find(|known| known.id == conflict);
        if let (Some(found), Resolution::UseOther) = (found, resolution) {
            self.set(found.other.clone())?;
        }
        self.conflicts.retain(|known| known.id != conflict);
        Ok(())
    }

    /// Saves what the user has made of the entry they were `shown`. Something
    /// else may have arrived from another device since. If it is about the same
    /// detail, the input applies, and the value that arrived becomes a Conflict.
    /// Keys and Hosts that were deleted for good since are left out.
    pub fn apply_edit<E: Entry>(&mut self, shown: &E, edited: E) {
        let id = shown.id();
        let history = std::mem::take(&mut self.history);
        let mut merge = Merge {
            key: None,
            device: None,
            used_here: HashSet::new(),
            used_there: HashSet::new(),
            newly_disputed: HashSet::new(),
            history: &[],
            kept: HashSet::new(),
            purged: Vec::new(),
            conflicts: Vec::new(),
        };
        let keys: HashSet<KeyId> = self.keys.iter().map(|key| key.id).collect();
        let entries = E::list(self);
        match entries.iter_mut().find(|entry| entry.id() == id) {
            Some(current) => {
                let merged = merge.entry(Some(shown), current, &edited);
                set_all(current, &merged, &keys);
            }
            // It was deleted for good.
            None if merge.is_changed(shown, &edited) => {
                merge.add_deletion(&edited, SystemTime::now(), None);
                let mut entry = edited.clone();
                set_all(&mut entry, &edited, &keys);
                entries.push(entry);
            }
            None => {}
        }
        for mut conflict in merge.conflicts {
            conflict.device = device_that_changed(&history, &conflict.other);
            if !is_known(&self.conflicts, &conflict, None) {
                self.conflicts.push(conflict);
            }
        }
        self.history = history;
        self.drop_missing_hosts();
    }
}

hide_in_debug!(Merged);
