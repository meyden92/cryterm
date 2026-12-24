use std::time::SystemTime;

use cryterm_vault::{Contents, Host, HostId, HostLogin, Identity, IdentityId, Vault, VaultError};
use gpui_kit::{App, Context, Entity, Subscription, Task, WeakEntity};

use crate::{
    VaultState,
    hosts::{leave_out_missing_key, name_in_use},
    keys_area::KeysArea,
    login_form::LoginChange,
    login_owner::LoginOwner,
};

/// All Identities in the open Vault that the user can choose from, which leaves
/// out those in the Trash. The window tells if a change cannot be written.
pub struct Identities {
    vault: Entity<VaultState>,
    area: Option<WeakEntity<KeysArea>>,
    _vault_changes: Subscription,
}

impl Identities {
    pub fn new(vault: Entity<VaultState>, cx: &mut Context<Self>) -> Self {
        Self {
            _vault_changes: cx.observe(&vault, |_, _, cx| cx.notify()),
            vault,
            area: None,
        }
    }

    pub(crate) fn set_area(&mut self, area: WeakEntity<KeysArea>) {
        self.area = Some(area);
    }

    /// For whoever does not know the Area.
    pub(crate) fn area(&self) -> Option<Entity<KeysArea>> {
        self.area.as_ref()?.upgrade()
    }

    pub fn list<'a>(&self, cx: &'a App) -> impl Iterator<Item = &'a Identity> + use<'a> {
        let contents = self.contents(cx);
        let identities = contents
            .into_iter()
            .flat_map(|contents| &contents.identities);
        identities.filter(|identity| identity.deleted_at.is_none())
    }

    pub fn get<'a>(&self, id: IdentityId, cx: &'a App) -> Option<&'a Identity> {
        self.list(cx).find(|identity| identity.id == id)
    }

    /// Names it for the user, also if it is in the Trash.
    pub(crate) fn name(&self, id: IdentityId, cx: &App) -> Option<String> {
        let mut identities = self.contents(cx)?.identities.iter();
        let identity = identities.find(|identity| identity.id == id)?;
        Some(name_in_use(&identity.name, identity.deleted_at))
    }

    /// The Hosts that use it, without those in the Trash.
    pub fn hosts(&self, id: IdentityId, cx: &App) -> Vec<HostId> {
        let hosts = self.contents(cx).into_iter();
        let hosts = hosts.flat_map(|contents| hosts_with_identity(contents, id));
        hosts.map(|host| host.id).collect()
    }

    pub(crate) fn add(
        &self,
        mut identity: Identity,
        login: LoginChange,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let add = |vault: &mut Vault| {
            login.seal(vault).apply(&mut identity.login);
            vault.change(|contents| {
                leave_out_missing_key(&mut identity.login, contents);
                contents.identities.push(identity);
            })
        };
        self.vault.update(cx, |vault, cx| vault.edit(add, cx))
    }

    /// See [`Hosts::update`](crate::Hosts::update).
    pub(crate) fn update(
        &self,
        mut shown: Identity,
        update: impl FnOnce(&mut Identity) + Send + 'static,
        login: LoginChange,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let update = move |vault: &mut Vault| {
            let login = login.seal(vault);
            let owner = LoginOwner::Identity(shown.id);
            login.take_over_password(owner, &mut shown.login, vault);
            let mut edited = shown.clone();
            update(&mut edited);
            login.apply(&mut edited.login);
            vault.change(|contents| contents.apply_edit(&shown, edited))
        };
        self.vault.update(cx, |vault, cx| vault.edit(update, cx))
    }

    /// The same if the Identity is gone meanwhile: makes a new one with this ID.
    pub(crate) fn add_again(
        &self,
        mut shown: Identity,
        id: IdentityId,
        update: impl FnOnce(&mut Identity) + Send + 'static,
        login: LoginChange,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let add = move |vault: &mut Vault| {
            let login = login.seal(vault);
            let owner = LoginOwner::Identity(shown.id);
            login.take_over_password(owner, &mut shown.login, vault);
            let mut identity = Identity { id, ..shown };
            update(&mut identity);
            login.apply(&mut identity.login);
            vault.change(|contents| {
                leave_out_missing_key(&mut identity.login, contents);
                contents.identities.push(identity);
            })
        };
        self.vault.update(cx, |vault, cx| vault.edit(add, cx))
    }

    /// Moves it to the Trash. The Hosts keep it, but nobody can log in to them
    /// until it is restored.
    pub fn delete(&self, id: IdentityId, cx: &mut Context<Self>) -> Task<Result<(), VaultError>> {
        let delete = |identity: &mut Identity| identity.deleted_at = Some(SystemTime::now());
        let change = update_identity(id, delete);
        self.vault.update(cx, |vault, cx| vault.change(change, cx))
    }

    fn contents<'a>(&self, cx: &'a App) -> Option<&'a Contents> {
        self.vault.read(cx).contents()
    }
}

/// The Hosts that use the Identity, without those in the Trash.
pub(crate) fn hosts_with_identity(
    contents: &Contents,
    id: IdentityId,
) -> impl Iterator<Item = &Host> {
    let hosts = contents.hosts.iter();
    hosts.filter(move |host| host.deleted_at.is_none() && host.login == HostLogin::Identity(id))
}

fn update_identity(
    id: IdentityId,
    update: impl FnOnce(&mut Identity),
) -> impl FnOnce(&mut Contents) {
    move |contents| {
        let mut identities = contents.identities.iter();
        if let Some(position) = identities.position(|identity| identity.id == id) {
            let mut identity = contents.identities[position].clone();
            update(&mut identity);
            leave_out_missing_key(&mut identity.login, contents);
            contents.identities[position] = identity;
        }
    }
}
