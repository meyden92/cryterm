use std::{cmp::Reverse, collections::BTreeSet, mem, time::SystemTime};

use cryterm_vault::{
    Conflict, Contents, EntryValue, Host, HostId, HostLogin, KeyId, Login, Resolution,
    SealedSecret, SecretText, SshKey, Vault, VaultError,
};
use gpui_kit::{App, Context, ElementId, Entity, SharedString, Subscription, Task, WeakEntity};

use cryterm_terminal::TerminalSettings;

use crate::{
    KnownHosts, QuickTarget, VaultState,
    disputed_way::{DisputedWay, Goal, disputed_way},
    hosts_area::HostsArea,
    identities::hosts_with_identity,
    login_dialog::SavePlace,
    login_form::LoginChange,
    login_owner::LoginOwner,
    route::{self, Leg, Obstacle, RouteError, Waypoint},
    terminal_settings::for_terminal,
};

pub(crate) const DEFAULT_PORT: u16 = 22;

/// An address as the user reads it. The usual port goes without saying.
pub(crate) fn address_with_port(address: &str, port: u16) -> String {
    match port {
        DEFAULT_PORT => address.to_owned(),
        port => format!("{address}:{port}"),
    }
}

/// Whether each word of the text is in one of the details, in any case.
pub(crate) fn contains_words<'a>(text: &str, details: impl Iterator<Item = &'a str>) -> bool {
    let text = text.to_lowercase();
    let mut words = text.split_whitespace().peekable();
    if words.peek().is_none() {
        return true;
    }
    let details: Vec<_> = details.map(str::to_lowercase).collect();
    words.all(|word| details.iter().any(|detail| detail.contains(word)))
}

const TAG_MAX_LENGTH: usize = 50;
/// What stands between two Tags.
pub(crate) const TAG_SEPARATORS: [char; 3] = [',', '\n', '\r'];

/// What the search finds a production Host by, as its mark says it.
pub(crate) const PRODUCTION: &str = "Production";

/// All Hosts in the open Vault that the user can choose from, which leaves out
/// those in the Trash. The window tells if a change cannot be written.
pub struct Hosts {
    vault: Entity<VaultState>,
    area: Option<WeakEntity<HostsArea>>,
    _vault_changes: Subscription,
}

/// Why nobody can log in to a Host.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoAccess {
    NoUser,
    KeyInTrash,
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

    /// The Host, and be it in the Trash.
    pub(crate) fn find<'a>(&self, id: HostId, cx: &'a App) -> Option<&'a Host> {
        let mut hosts = self.contents(cx).into_iter().flat_map(|c| &c.hosts);
        hosts.find(|host| host.id == id)
    }

    /// The only Host with this name, if the target may be one, or else the only one that
    /// is reached there by this user.
    pub(crate) fn for_target<'a>(&self, target: &QuickTarget, cx: &'a App) -> Option<&'a Host> {
        let contents = self.contents(cx)?;
        let is_named = |host: &&Host| {
            let (name, other) = (host.name.to_lowercase(), target.address.to_lowercase());
            target.may_be_name && name == other
        };
        let is_there = |host: &&Host| {
            is_reached_at(contents, host, &target.address, target.port, &target.user)
        };
        single(self.list(cx).filter(is_named)).or_else(|| single(self.list(cx).filter(is_there)))
    }

    /// Whether [`Self::save`] makes sense for a Host that is not in the Vault: neither it
    /// nor one that is as good may be there by now.
    pub(crate) fn can_save(&self, host: &Host, cx: &App) -> bool {
        let Some(contents) = self.contents(cx) else {
            return false;
        };
        let user = self.user(host, cx);
        !self.is_known(host.id, cx)
            && !self
                .list(cx)
                .any(|other| is_reached_at(contents, other, &host.address, host.port, &user))
    }

    /// Whether the Host is in the Vault, and be it in the Trash.
    pub(crate) fn is_known(&self, id: HostId, cx: &App) -> bool {
        self.find(id, cx).is_some()
    }

    /// The Host in the Vault that is meant by this one: itself, or else one that is
    /// reached in the same way by the same user.
    pub(crate) fn saved_as(&self, host: &Host, cx: &App) -> Option<HostId> {
        if self.is_known(host.id, cx) {
            return Some(host.id);
        }
        let same = self
            .list(cx)
            .find(|other| self.is_same_way(other, host, cx));
        same.map(|host| host.id)
    }

    /// The Hosts that lead there, for one that has got another ID.
    pub(crate) fn at_the_end_of<'a>(
        &self,
        way: &[Leg],
        cx: &'a App,
    ) -> impl Iterator<Item = &'a Host> {
        self.contents(cx).into_iter().flat_map(move |contents| {
            let hosts = self.list(cx);
            hosts.filter(move |host| route::way(contents, host).is_some_and(|it| it == way))
        })
    }

    /// See [`route::way`]. `None` also for a Host that is not in the Vault.
    pub(crate) fn way_to(&self, id: HostId, cx: &App) -> Option<Vec<Leg>> {
        let contents = self.contents(cx)?;
        self.find(id, cx)
            .and_then(|host| route::way(contents, host))
    }

    /// Whether both lead to the same address for the same user.
    pub(crate) fn is_same_way(&self, host: &Host, other: &Host, cx: &App) -> bool {
        let user = self.user(other, cx);
        self.contents(cx).is_some_and(|contents| {
            host.jump_host == other.jump_host
                && is_reached_at(contents, host, &other.address, other.port, &user)
        })
    }

    /// The Host as it is in the Vault now, also in the Trash, for whoever has kept it
    /// for a while. One that is gone stays as it was.
    pub(crate) fn current<'a>(&self, host: &'a Host, cx: &'a App) -> &'a Host {
        self.find(host.id, cx).unwrap_or(host)
    }

    /// Whether the user has marked the Host. One that is not saved never is.
    pub fn is_production(&self, id: HostId, cx: &App) -> bool {
        self.find(id, cx).is_some_and(|host| host.is_production)
    }

    /// What the user wants to be asked about on production Hosts, besides what CryTerm
    /// always asks about.
    pub(crate) fn risky_patterns<'a>(&self, cx: &'a App) -> &'a [String] {
        let contents = self.contents(cx);
        contents.map_or(&[], |contents| &contents.risky_patterns)
    }

    /// How the terminal of this Host looks and behaves now, or that of anything else. A
    /// Host that is not in the Vault still has its own values. `None` while the Vault is
    /// locked.
    pub fn terminal_settings(&self, host: Option<&Host>, cx: &App) -> Option<TerminalSettings> {
        let contents = self.contents(cx)?;
        let settings = match host {
            Some(host) => contents.terminal_settings(self.current(host, cx)),
            None => contents.terminal.clone(),
        };
        Some(for_terminal(&settings, cx))
    }

    /// The Hosts that contain every word of the text, each in any of their details,
    /// and that have all of these Tags. The case of letters makes no difference.
    pub fn matching<'a>(
        &self,
        text: &str,
        tags: &[SharedString],
        cx: &'a App,
    ) -> impl Iterator<Item = &'a Host> + use<'a> {
        let (text, tags) = (text.to_owned(), tags.to_vec());
        let contents = self.contents(cx);
        self.list(cx).filter(move |host| {
            let has_tag =
                |tag: &SharedString| host.tags.iter().any(|other| is_same_tag(other, tag));
            if !tags.iter().all(has_tag) {
                return false;
            }
            let login = contents.and_then(|contents| contents.login(host));
            let details = [&host.name, &host.address, &host.notes].into_iter();
            let details = details.chain(login.map(|login| &login.user));
            let details = details.chain(&host.group).chain(&host.tags);
            let mark = host.is_production.then_some(PRODUCTION);
            contains_words(&text, details.map(String::as_str).chain(mark))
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

    /// All Tags, sorted.
    pub fn tags(&self, cx: &App) -> Vec<String> {
        let tags = self.list(cx).flat_map(|host| &host.tags);
        let mut tags: Vec<_> = tags.cloned().collect();
        tags.sort_by_cached_key(|tag| tag.to_lowercase());
        tags.dedup_by(|tag, other| is_same_tag(tag, other));
        tags
    }

    /// The user that logs in to the Host. Empty if its Identity is in the Trash.
    pub(crate) fn user(&self, host: &Host, cx: &App) -> String {
        let login = self.login(host, cx);
        login.map(|login| login.user.clone()).unwrap_or_default()
    }

    /// The usual way to write who logs in where, such as "root@192.0.2.1".
    pub(crate) fn user_at_host(&self, host: &Host, cx: &App) -> String {
        let user = self.user(host, cx);
        match user.is_empty() {
            true => host.address.clone(),
            false => format!("{user}@{}", host.address),
        }
    }

    /// Names the key of the Host for the user.
    pub(crate) fn key_name(&self, host: &Host, cx: &App) -> String {
        let key = self.login(host, cx).and_then(|login| login.key);
        self.contents(cx)
            .map(|contents| key_name(contents, key))
            .unwrap_or_default()
    }

    /// The Jump Hosts in the order of the way, and then the Host as it is now.
    pub fn route<'a>(&self, host: &'a Host, cx: &'a App) -> Result<Vec<&'a Host>, RouteError> {
        let host = self.current(host, cx);
        match self.contents(cx) {
            Some(contents) => route::route(contents, host),
            None if host.jump_host.is_none() => Ok(vec![host]),
            None => Err(RouteError::Missing),
        }
    }

    /// The Hosts over which a way to this one can lead, or `None` for a new one. Leaves
    /// out the Host itself and those whose way leads over it.
    pub fn jump_host_choices<'a>(&self, id: Option<HostId>, cx: &'a App) -> Vec<&'a Host> {
        let contents = self.contents(cx);
        contents.map_or(Vec::new(), |contents| {
            route::jump_host_choices(contents, id)
        })
    }

    /// See [`route::through`].
    pub(crate) fn through(&self, host: &Host, cx: &App) -> Option<String> {
        route::through(self.contents(cx)?, self.current(host, cx))
    }

    /// See [`route::jump_host_name`].
    pub(crate) fn jump_host_name(&self, id: HostId, cx: &App) -> Option<String> {
        Some(route::jump_host_name(self.contents(cx)?, id))
    }

    /// The way to the Host with all that is needed to log in, also if the Host is in
    /// the Trash itself. There is no other way around an obstacle, least of all a
    /// direct one.
    pub(crate) fn way(&self, host: &Host, cx: &App) -> Result<Vec<Waypoint>, Obstacle> {
        let hosts = self.route(host, cx).map_err(Obstacle::Route)?;
        let way = hosts.into_iter().map(|stop| match self.access(stop, cx) {
            Ok(login) => Ok(Waypoint {
                host: stop.clone(),
                login: login.clone(),
            }),
            Err(reason) => Err(Obstacle::Login {
                jump_host: (stop.id != host.id).then(|| stop.name.clone()),
                reason,
            }),
        });
        way.collect()
    }

    /// Why nobody can connect to the Host.
    pub(crate) fn obstacle(&self, host: &Host, cx: &App) -> Option<Obstacle> {
        self.way(host, cx).err()
    }

    /// The same for whoever knows only the ID.
    pub(crate) fn obstacle_to(&self, id: HostId, cx: &App) -> Option<Obstacle> {
        let contents = self.contents(cx)?;
        match contents.hosts.iter().find(|host| host.id == id) {
            None => Some(Obstacle::MissingHost),
            Some(host) if host.deleted_at.is_some() => Some(Obstacle::HostInTrash {
                name: host.name.clone(),
            }),
            Some(host) => self.obstacle(host, cx),
        }
    }

    /// How to log in to the Host.
    fn access<'a>(&self, host: &'a Host, cx: &'a App) -> Result<&'a Login, NoAccess> {
        let login = self.login(host, cx).ok_or(NoAccess::IdentityInTrash)?;
        let mut keys = self.contents(cx).into_iter().flat_map(|c| &c.keys);
        let key = keys.find(|key| Some(key.id) == login.key);
        if login.user.is_empty() {
            Err(NoAccess::NoUser)
        } else if key.is_some_and(|key| key.deleted_at.is_some()) {
            Err(NoAccess::KeyInTrash)
        } else {
            Ok(login)
        }
    }

    pub(crate) fn is_open(&self, cx: &App) -> bool {
        self.contents(cx).is_some()
    }

    /// The key, unless it is gone or in the Trash or the Vault is locked.
    pub(crate) fn usable_key<'a>(&self, id: KeyId, cx: &'a App) -> Option<&'a SshKey> {
        let mut keys = self.contents(cx)?.keys.iter();
        keys.find(|key| key.id == id && key.deleted_at.is_none())
    }

    /// All keys that are not in the Trash, beginning with the one last used.
    pub(crate) fn keys_by_use<'a>(&self, cx: &'a App) -> Vec<&'a SshKey> {
        let keys = self.contents(cx).into_iter().flat_map(|c| &c.keys);
        let mut keys: Vec<_> = keys.filter(|key| key.deleted_at.is_none()).collect();
        keys.sort_by_key(|key| Reverse(key.last_used));
        keys
    }

    /// See [`VaultState::private_key`].
    pub(crate) fn private_key(
        &self,
        id: KeyId,
        cx: &mut Context<Self>,
    ) -> Task<Result<SecretText, VaultError>> {
        self.vault.update(cx, |vault, cx| vault.private_key(id, cx))
    }

    /// See [`VaultState::unseal`].
    pub(crate) fn unseal(
        &self,
        secret: &SealedSecret,
        cx: &mut Context<Self>,
    ) -> Task<Result<SecretText, VaultError>> {
        self.vault.update(cx, |vault, cx| vault.unseal(secret, cx))
    }

    /// See [`disputed_way`].
    pub(crate) fn disputed_way(
        &self,
        goal: Goal,
        accepted: Option<&[EntryValue]>,
        cx: &App,
    ) -> Option<DisputedWay> {
        disputed_way(goal, accepted, self.contents(cx)?)
    }

    /// Ends these Conflicts with the values that do not apply yet.
    pub(crate) fn use_others(
        &self,
        conflicts: Vec<Conflict>,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let use_others = |contents: &mut Contents| {
            for conflict in conflicts {
                // One that cannot be used by now stays a Conflict.
                let _ = contents.resolve(conflict.id, Resolution::UseOther);
            }
        };
        self.change(use_others, cx)
    }

    /// `own_login` only counts if the Host has a login of its own.
    pub(crate) fn add(
        &self,
        mut host: Host,
        own_login: LoginChange,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let add = |vault: &mut Vault| {
            own_login.seal(vault).apply_to_own(&mut host);
            vault.change(|contents| {
                leave_out_what_is_missing(&mut host, contents);
                let id = host.id;
                contents.hosts.push(host);
                spell_tags_like_others(contents, id);
            })
        };
        self.vault.update(cx, |vault, cx| vault.edit(add, cx))
    }

    /// Adds a Host with which a Session goes on already, unless it is there.
    pub(crate) fn save(&self, host: Host, cx: &mut Context<Self>) -> Task<Result<(), VaultError>> {
        self.change(|contents| add_missing_host(host, contents), cx)
    }

    /// Saves what the user has made of the Host that they were `shown`. `update`
    /// comes first. See [`Contents::apply_edit`] for what has changed elsewhere since.
    pub(crate) fn update(
        &self,
        mut shown: Host,
        update: impl FnOnce(&mut Host) + Send + 'static,
        own_login: LoginChange,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let update = move |vault: &mut Vault| {
            let own_login = own_login.seal(vault);
            own_login.take_over_own_password(&mut shown, vault);
            let mut edited = shown.clone();
            update(&mut edited);
            own_login.apply_to_own(&mut edited);
            let mut hosts = vault.contents().hosts.iter();
            let current = hosts.find(|host| host.id == shown.id);
            // A name that only follows the address gives way to one that somebody chose.
            let follows = |host: &Host| host.name == host.address;
            if follows(&shown) && follows(&edited) && current.is_some_and(|host| !follows(host)) {
                edited.name.clone_from(&shown.name);
            }
            // A Tag stays the same one if only its spelling has changed.
            for tag in &mut shown.tags {
                let tags = || current.iter().flat_map(|host| &host.tags);
                let same = tags().find(|other| *other == tag);
                let same = same.or_else(|| tags().find(|other| is_same_tag(tag, other)));
                let Some(spelling) = same else {
                    continue;
                };
                let kept = edited.tags.iter_mut().find(|kept| *kept == tag);
                if let Some(kept) = kept {
                    kept.clone_from(spelling);
                }
                tag.clone_from(spelling);
            }
            vault.change(|contents| {
                contents.apply_edit(&shown, edited);
                spell_tags_like_others(contents, shown.id);
            })
        };
        self.vault.update(cx, |vault, cx| vault.edit(update, cx))
    }

    /// The same if the Host is gone meanwhile: makes a new one with this ID.
    pub(crate) fn add_again(
        &self,
        mut shown: Host,
        id: HostId,
        update: impl FnOnce(&mut Host) + Send + 'static,
        own_login: LoginChange,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let add = move |vault: &mut Vault| {
            let own_login = own_login.seal(vault);
            own_login.take_over_own_password(&mut shown, vault);
            let mut host = Host { id, ..shown };
            update(&mut host);
            own_login.apply_to_own(&mut host);
            vault.change(|contents| {
                leave_out_what_is_missing(&mut host, contents);
                contents.hosts.push(host);
                spell_tags_like_others(contents, id);
            })
        };
        self.vault.update(cx, |vault, cx| vault.edit(add, cx))
    }

    /// Where the password of this user can be saved. `None` if the Host, which the
    /// caller has kept for a while, has another address, way, user or place for its
    /// login by now, or if one of them is in the Trash.
    pub(crate) fn save_place(&self, host: &Host, user: &str, cx: &App) -> Option<SavePlace> {
        let contents = self.contents(cx)?;
        if !uses_login(contents, host, user) {
            return None;
        }
        match LoginOwner::of(host) {
            LoginOwner::Host(_) => Some(SavePlace::Host),
            LoginOwner::Identity(id) => {
                let mut identities = contents.identities.iter();
                let identity = identities.find(|identity| identity.id == id)?;
                let hosts = hosts_with_identity(contents, id).count();
                Some(SavePlace::Identity(identity.name.clone(), hosts))
            }
        }
    }

    /// Saves the password with which this user has logged in to the Host, but only
    /// where [`Self::save_place`] allows it.
    pub(crate) fn save_password(
        &self,
        host: &Host,
        user: String,
        password: SecretText,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        // Nobody has to hear of a change that is none.
        if self.save_place(host, &user, cx).is_none() {
            return Task::ready(Ok(()));
        }
        let host = host.clone();
        let save = move |vault: &mut Vault| {
            // Another change may have come before.
            if !uses_login(vault.contents(), &host, &user) {
                return Ok(());
            }
            let password = vault.seal(&password);
            vault.change(|contents| {
                if let Some(login) = LoginOwner::of(&host).login_mut(contents) {
                    login.password = Some(password);
                }
            })
        };
        self.vault.update(cx, |vault, cx| vault.edit(save, cx))
    }

    /// Moves the Host to the Trash. Its Sessions go on.
    pub fn delete(&self, id: HostId, cx: &mut Context<Self>) -> Task<Result<(), VaultError>> {
        let delete = |host: &mut Host| host.deleted_at = Some(SystemTime::now());
        self.change(update_host(id, delete), cx)
    }

    /// Joins the Group with the one that has the new name already, if there is
    /// one.
    pub fn rename_group(
        &self,
        from: String,
        to: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.change_group(from, move |host| host.group = Some(to.clone()), cx)
    }

    /// Leaves the Hosts of the Group without one.
    pub fn dissolve_group(
        &self,
        name: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.change_group(name, |host| host.group = None, cx)
    }

    /// Marks all Hosts of the Group as production or none of them.
    pub fn mark_group(
        &self,
        name: String,
        is_production: bool,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let mark = move |host: &mut Host| host.is_production = is_production;
        self.change_group(name, mark, cx)
    }

    /// Joins the Tag with the one that has the new name already, if there is one.
    pub fn rename_tag(
        &self,
        from: &str,
        to: &str,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.change_tag(from.to_owned(), Some(to.to_owned()), cx)
    }

    /// The Tag with which this one becomes one if it gets the new name. Finds it on
    /// Hosts in the Trash as well, because they change with the others.
    pub(crate) fn other_tag(&self, from: &str, to: &str, cx: &App) -> Option<String> {
        other_tag(self.contents(cx)?, from, to)
    }

    /// Takes the Tag from all Hosts.
    pub fn remove_tag(&self, tag: &str, cx: &mut Context<Self>) -> Task<Result<(), VaultError>> {
        self.change_tag(tag.to_owned(), None, cx)
    }

    /// Notes that the user connects to the Host now. Nobody is told if it cannot be
    /// saved.
    pub fn mark_used(&self, id: HostId, cx: &mut Context<Self>) -> Task<Result<(), VaultError>> {
        let change = update_host(id, |host| host.last_used = Some(SystemTime::now()));
        self.vault
            .update(cx, |vault, cx| vault.change_silently(change, cx))
    }

    /// The same once the login has succeeded, for which the key was offered. A Host that
    /// is not in the Vault may use one from there.
    pub(crate) fn mark_connected(
        &self,
        id: HostId,
        key: Option<KeyId>,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let change = move |contents: &mut Contents| {
            let now = Some(SystemTime::now());
            let mut keys = contents.keys.iter_mut();
            if let Some(key) = keys.find(|other| Some(other.id) == key) {
                key.last_used = now;
            }
            update_host(id, |host| host.last_used = now)(contents);
        };
        self.vault
            .update(cx, |vault, cx| vault.change_silently(change, cx))
    }

    /// Those in the Trash change as well, or else the old Group would come back
    /// with them.
    fn change_group(
        &self,
        name: String,
        change: impl Fn(&mut Host) + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let change = move |contents: &mut Contents| {
            let hosts = contents.hosts.iter_mut();
            let hosts = hosts.filter(|host| host.group.as_ref() == Some(&name));
            hosts.for_each(change);
        };
        self.change(change, cx)
    }

    /// Those in the Trash change as well, for the same reason.
    fn change_tag(
        &self,
        from: String,
        to: Option<String>,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let change = move |contents: &mut Contents| {
            let to = to.map(|to| other_tag(contents, &from, &to).unwrap_or(to));
            for host in &mut contents.hosts {
                for tag in mem::take(&mut host.tags) {
                    match is_same_tag(&tag, &from) {
                        true => to.iter().for_each(|to| add_tag(&mut host.tags, to.clone())),
                        false => add_tag(&mut host.tags, tag),
                    }
                }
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

    /// `None` if its Identity is in the Trash.
    pub(crate) fn login<'a>(&self, host: &'a Host, cx: &'a App) -> Option<&'a Login> {
        self.contents(cx)?.login(host)
    }

    fn contents<'a>(&self, cx: &'a App) -> Option<&'a Contents> {
        self.vault.read(cx).contents()
    }
}

/// Whether the Host is still at the same address behind the same Jump Host and takes
/// its login from the same place, for this user. Not if one of them is in the Trash.
fn uses_login(contents: &Contents, kept: &Host, user: &str) -> bool {
    let mut hosts = contents.hosts.iter();
    let host = hosts.find(|host| host.id == kept.id && host.deleted_at.is_none());
    host.is_some_and(|host| {
        let login = contents.login(host);
        (&host.address, host.port, host.jump_host) == (&kept.address, kept.port, kept.jump_host)
            && LoginOwner::of(host) == LoginOwner::of(kept)
            && login.is_some_and(|login| login.user == user)
    })
}

/// Whether this user gets to the Host with this address and port.
fn is_reached_at(contents: &Contents, host: &Host, address: &str, port: u16, user: &str) -> bool {
    let login = contents.login(host);
    host.address.eq_ignore_ascii_case(address)
        && host.port == port
        && login.is_some_and(|login| login.user == user)
}

/// `None` if there are several.
fn single<T>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let item = items.next()?;
    items.next().is_none().then_some(item)
}

fn update_host(id: HostId, update: impl FnOnce(&mut Host)) -> impl FnOnce(&mut Contents) {
    move |contents| {
        if let Some(position) = contents.hosts.iter().position(|host| host.id == id) {
            let mut host = contents.hosts[position].clone();
            update(&mut host);
            leave_out_what_is_missing(&mut host, contents);
            contents.hosts[position] = host;
        }
    }
}

/// The case of letters makes no difference.
pub(crate) fn is_same_tag(tag: &str, other: &str) -> bool {
    tag.to_lowercase() == other.to_lowercase()
}

/// Adds the Tag unless it is there already.
pub(crate) fn add_tag(tags: &mut Vec<String>, tag: String) {
    if !tags.iter().any(|other| is_same_tag(other, &tag)) {
        tags.push(tag);
    }
}

/// The Tags in a text that the user has typed or pasted.
pub(crate) fn split_tags(text: &str) -> impl Iterator<Item = &str> {
    let tags = text.split(TAG_SEPARATORS).map(str::trim);
    tags.filter(|tag| !tag.is_empty())
}

/// What is wrong with the name of a Tag.
pub(crate) fn tag_problem(tag: &str) -> Option<&'static str> {
    if tag.is_empty() {
        Some("The tag needs a name.")
    } else if tag.contains(TAG_SEPARATORS) {
        Some("A tag cannot contain a comma.")
    } else if tag.chars().count() > TAG_MAX_LENGTH {
        Some("A tag has at most 50 characters.")
    } else {
        None
    }
}

/// See [`Hosts::other_tag`].
fn other_tag(contents: &Contents, from: &str, to: &str) -> Option<String> {
    let mut tags = contents.hosts.iter().flat_map(|host| &host.tags);
    let other = tags.find(|tag| is_same_tag(tag, to) && !is_same_tag(tag, from));
    other.cloned()
}

/// A Tag that exists already keeps its spelling, also if only a Host in the Trash
/// has it.
fn spell_tags_like_others(contents: &mut Contents, id: HostId) {
    let Some(index) = contents.hosts.iter().position(|host| host.id == id) else {
        return;
    };
    for tag in mem::take(&mut contents.hosts[index].tags) {
        let mut others = contents.hosts.iter().flat_map(|host| &host.tags);
        let existing = others.find(|other| is_same_tag(other, &tag)).cloned();
        add_tag(&mut contents.hosts[index].tags, existing.unwrap_or(tag));
    }
}

fn leave_out_what_is_missing(host: &mut Host, contents: &Contents) {
    match &mut host.login {
        HostLogin::Own(login) => leave_out_missing_key(login, contents),
        HostLogin::Identity(id) => {
            if !contents.identities.iter().any(|other| other.id == *id) {
                host.login = blank_host().login;
            }
        }
    }
    let is_there = |id: &KeyId| contents.keys.iter().any(|key| key.id == *id);
    host.forwarded_keys.retain(is_there);
}

/// See [`Hosts::save`].
pub(crate) fn add_missing_host(mut host: Host, contents: &mut Contents) {
    if !contents.hosts.iter().any(|other| other.id == host.id) {
        leave_out_what_is_missing(&mut host, contents);
        // It may have been in the Trash before it was gone for good.
        host.deleted_at = None;
        contents.hosts.push(host);
    }
}

/// The user may have deleted the key for good after choosing it.
pub(crate) fn leave_out_missing_key(login: &mut Login, contents: &Contents) {
    let is_there = |id: &KeyId| contents.keys.iter().any(|key| key.id == *id);
    login.key = login.key.filter(is_there);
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
        is_production: false,
        terminal: Default::default(),
        last_used: None,
        deleted_at: None,
    }
}

/// What the user reads where a key may be.
pub(crate) fn key_name(contents: &Contents, key: Option<KeyId>) -> String {
    match contents.keys.iter().find(|other| Some(other.id) == key) {
        None => "None".to_owned(),
        Some(key) => name_in_use(&key.name, key.deleted_at),
    }
}

/// How an entry is named where another one uses it.
pub(crate) fn name_in_use(name: &str, deleted_at: Option<SystemTime>) -> String {
    match deleted_at {
        Some(_) => format!("{name} (in the trash)"),
        None => name.to_owned(),
    }
}

/// The element that stands for this Host in a list of all Hosts.
pub fn host_element_id(id: HostId) -> ElementId {
    SharedString::from(format!("{id:?}")).into()
}
