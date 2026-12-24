use std::{collections::BTreeSet, time::SystemTime};

use cryterm_vault::{Contents, Host, HostId, HostLogin, KeyId, Login, SecretText, VaultError};
use gpui_kit::{App, Context, ElementId, Entity, SharedString, Subscription, Task, WeakEntity};

use crate::{KnownHosts, VaultState, hosts_area::HostsArea};

pub(crate) const DEFAULT_PORT: u16 = 22;

/// All Hosts in the open Vault that the user can choose from, which leaves out
/// those in the Trash. The window tells if a change cannot be written.
pub struct Hosts {
    vault: Entity<VaultState>,
    area: Option<WeakEntity<HostsArea>>,
    _vault_changes: Subscription,
}

/// What a Session needs from the Vault to log in to a Host.
pub(crate) struct Access {
    pub user: String,
    pub key: KeyId,
}

/// Why nobody can log in to a Host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum NoAccess {
    #[error("This host has no key to log in with.")]
    NoKey,
    #[error("The key of this host is in the trash.")]
    KeyInTrash,
    #[error("The identity of this host is in the trash.")]
    IdentityInTrash,
}

impl Hosts {
    pub fn new(vault: Entity<VaultState>, cx: &mut Context<Self>) -> Self {
        Self {
            _vault_changes: cx.observe(&vault, |_, _, cx| cx.notify()),
            vault,
            area: None,
        }
    }

    pub(crate) fn set_area(&mut self, area: WeakEntity<HostsArea>) {
        self.area = Some(area);
    }

    /// For whoever does not know the Area.
    pub(crate) fn area(&self) -> Option<Entity<HostsArea>> {
        self.area.as_ref()?.upgrade()
    }

    pub fn list<'a>(&self, cx: &'a App) -> impl Iterator<Item = &'a Host> + use<'a> {
        let contents = self.contents(cx);
        let hosts = contents.into_iter().flat_map(|contents| &contents.hosts);
        hosts.filter(|host| host.deleted_at.is_none())
    }

    pub fn get<'a>(&self, id: HostId, cx: &'a App) -> Option<&'a Host> {
        self.list(cx).find(|host| host.id == id)
    }

    /// The Host as it is in the Vault now, for whoever has kept it for a while. One
    /// that is in the Trash or gone stays as it was.
    pub(crate) fn current<'a>(&self, host: &'a Host, cx: &'a App) -> &'a Host {
        self.get(host.id, cx).unwrap_or(host)
    }

    /// The Hosts that contain every word of the text, each in any of their details,
    /// and that have all of these Tags. The case of letters makes no difference.
    pub fn matching<'a>(
        &self,
        text: &str,
        tags: &[SharedString],
        cx: &'a App,
    ) -> impl Iterator<Item = &'a Host> + use<'a> {
        let text = text.to_lowercase();
        let words: Vec<_> = text.split_whitespace().map(str::to_owned).collect();
        let tags: Vec<_> = tags.iter().map(|tag| tag.to_lowercase()).collect();
        let contents = self.contents(cx);
        self.list(cx).filter(move |host| {
            let has_tag = |tag: &String| host.tags.iter().any(|other| other.to_lowercase() == *tag);
            if !tags.iter().all(has_tag) {
                return false;
            }
            if words.is_empty() {
                return true;
            }
            let login = contents.and_then(|contents| contents.login(host));
            let details = [&host.name, &host.address, &host.notes].into_iter();
            let details = details.chain(login.map(|login| &login.user));
            let details = details.chain(&host.group).chain(&host.tags);
            let details: Vec<_> = details.map(|detail| detail.to_lowercase()).collect();
            let is_there = |word: &String| details.iter().any(|detail| detail.contains(word));
            words.iter().all(is_there)
        })
    }

    /// The confirmed host keys, which belong to addresses instead of Hosts.
    pub fn known_hosts(&self) -> KnownHosts {
        KnownHosts::new(self.vault.clone())
    }

    /// The names of all Groups, sorted.
    pub fn groups(&self, cx: &App) -> BTreeSet<String> {
        self.list(cx)
            .filter_map(|host| host.group.clone())
            .collect()
    }

    /// The user that logs in to the Host. Empty if its Identity is in the Trash.
    pub(crate) fn user(&self, host: &Host, cx: &App) -> String {
        let login = self.login(host, cx);
        login.map(|login| login.user.clone()).unwrap_or_default()
    }

    /// The usual way to write who logs in where, such as "root@192.0.2.1".
    pub(crate) fn user_at_host(&self, host: &Host, cx: &App) -> String {
        format!("{}@{}", self.user(host, cx), host.address)
    }

    /// Names the key of the Host for the user.
    pub(crate) fn key_name(&self, host: &Host, cx: &App) -> String {
        let key = self.login(host, cx).and_then(|login| login.key);
        self.contents(cx)
            .map(|contents| key_name(contents, key))
            .unwrap_or_default()
    }

    /// How to log in to the Host the next time, also if it is in the Trash itself.
    pub(crate) fn access(&self, host: &Host, cx: &App) -> Result<Access, NoAccess> {
        let login = self
            .login(self.current(host, cx), cx)
            .ok_or(NoAccess::IdentityInTrash)?;
        let key = login.key.ok_or(NoAccess::NoKey)?;
        let mut keys = self.contents(cx).into_iter().flat_map(|c| &c.keys);
        match keys.find(|other| other.id == key) {
            None => Err(NoAccess::NoKey),
            Some(key) if key.deleted_at.is_some() => Err(NoAccess::KeyInTrash),
            Some(_) => Ok(Access {
                user: login.user.clone(),
                key,
            }),
        }
    }

    /// See [`VaultState::private_key`].
    pub(crate) fn private_key(
        &self,
        id: KeyId,
        cx: &mut Context<Self>,
    ) -> Task<Result<SecretText, VaultError>> {
        self.vault.update(cx, |vault, cx| vault.private_key(id, cx))
    }

    pub fn add(&self, host: Host, cx: &mut Context<Self>) -> Task<Result<(), VaultError>> {
        let add = |contents: &mut Contents| {
            let mut host = host;
            leave_out_missing_key(&mut host, contents);
            contents.hosts.push(host);
        };
        self.change(add, cx)
    }

    pub fn update(
        &self,
        id: HostId,
        update: impl FnOnce(&mut Host) + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.change(update_host(id, update), cx)
    }

    /// Moves the Host to the Trash. Its Sessions go on.
    pub fn delete(&self, id: HostId, cx: &mut Context<Self>) -> Task<Result<(), VaultError>> {
        self.update(id, |host| host.deleted_at = Some(SystemTime::now()), cx)
    }

    /// Joins the Group with the one that has the new name already, if there is
    /// one.
    pub fn rename_group(
        &self,
        from: String,
        to: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.change_group(from, Some(to), cx)
    }

    /// Leaves the Hosts of the Group without one.
    pub fn dissolve_group(
        &self,
        name: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.change_group(name, None, cx)
    }

    /// Notes that the user connects to the Host now. Nobody is told if it cannot be
    /// saved.
    pub fn mark_used(&self, id: HostId, cx: &mut Context<Self>) -> Task<Result<(), VaultError>> {
        let change = update_host(id, |host| host.last_used = Some(SystemTime::now()));
        self.vault
            .update(cx, |vault, cx| vault.change_silently(change, cx))
    }

    /// Those in the Trash change as well, or else the old Group would come back
    /// with them.
    fn change_group(
        &self,
        from: String,
        to: Option<String>,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let change = move |contents: &mut Contents| {
            let hosts = contents.hosts.iter_mut();
            for host in hosts.filter(|host| host.group.as_ref() == Some(&from)) {
                host.group.clone_from(&to);
            }
        };
        self.change(change, cx)
    }

    fn change(
        &self,
        change: impl FnOnce(&mut Contents) + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.vault.update(cx, |vault, cx| vault.change(change, cx))
    }

    fn login<'a>(&self, host: &'a Host, cx: &'a App) -> Option<&'a Login> {
        self.contents(cx)?.login(host)
    }

    fn contents<'a>(&self, cx: &'a App) -> Option<&'a Contents> {
        self.vault.read(cx).contents()
    }
}

fn update_host(id: HostId, update: impl FnOnce(&mut Host)) -> impl FnOnce(&mut Contents) {
    move |contents| {
        if let Some(position) = contents.hosts.iter().position(|host| host.id == id) {
            let mut host = contents.hosts[position].clone();
            update(&mut host);
            leave_out_missing_key(&mut host, contents);
            contents.hosts[position] = host;
        }
    }
}

/// The user may have deleted the key for good after choosing it for the Host.
fn leave_out_missing_key(host: &mut Host, contents: &Contents) {
    if let HostLogin::Own(login) = &mut host.login {
        let is_there = |id: &KeyId| contents.keys.iter().any(|key| key.id == *id);
        login.key = login.key.filter(is_there);
    }
}

/// A new Host about which nothing is known.
pub(crate) fn blank_host() -> Host {
    Host {
        id: HostId::random(),
        name: String::new(),
        address: String::new(),
        port: DEFAULT_PORT,
        login: HostLogin::Own(Login {
            user: String::new(),
            key: None,
            password: None,
        }),
        forwarded_keys: Vec::new(),
        group: None,
        tags: Vec::new(),
        notes: String::new(),
        jump_host: None,
        last_used: None,
        deleted_at: None,
    }
}

/// What the user reads where a key may be.
pub(crate) fn key_name(contents: &Contents, key: Option<KeyId>) -> String {
    match contents.keys.iter().find(|other| Some(other.id) == key) {
        None => "None".to_owned(),
        Some(key) if key.deleted_at.is_some() => format!("{} (in the trash)", key.name),
        Some(key) => key.name.clone(),
    }
}

/// The element that stands for this Host in a list of all Hosts.
pub fn host_element_id(id: HostId) -> ElementId {
    SharedString::from(format!("{id:?}")).into()
}
