use std::time::SystemTime;

use cryterm_vault::{Contents, HostId, HostLogin, Identity, IdentityId, VaultError};
use gpui_kit::{App, Context, Entity, Subscription, Task, WeakEntity};

use crate::{VaultState, keys_area::KeysArea};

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
        Some(match identity.deleted_at {
            None => identity.name.clone(),
            Some(_) => format!("{} (in the trash)", identity.name),
        })
    }

    /// The Hosts that use it, without those in the Trash.
    pub fn hosts(&self, id: IdentityId, cx: &App) -> Vec<HostId> {
        let contents = self.contents(cx).into_iter();
        contents
            .flat_map(|contents| &contents.hosts)
            .filter(|host| host.deleted_at.is_none() && host.login == HostLogin::Identity(id))
            .map(|host| host.id)
            .collect()
    }

    pub fn add(&self, identity: Identity, cx: &mut Context<Self>) -> Task<Result<(), VaultError>> {
        self.change(|contents| contents.identities.push(identity), cx)
    }

    pub fn update(
        &self,
        id: IdentityId,
        update: impl FnOnce(&mut Identity) + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let change = move |contents: &mut Contents| {
            let mut identities = contents.identities.iter_mut();
            if let Some(identity) = identities.find(|identity| identity.id == id) {
                update(identity);
            }
        };
        self.change(change, cx)
    }

    /// Moves it to the Trash. The Hosts keep it, but nobody can log in to them
    /// until it is restored.
    pub fn delete(&self, id: IdentityId, cx: &mut Context<Self>) -> Task<Result<(), VaultError>> {
        let now = SystemTime::now();
        self.update(id, move |identity| identity.deleted_at = Some(now), cx)
    }

    fn change(
        &self,
        change: impl FnOnce(&mut Contents) + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.vault.update(cx, |vault, cx| vault.change(change, cx))
    }

    fn contents<'a>(&self, cx: &'a App) -> Option<&'a Contents> {
        self.vault.read(cx).contents()
    }
}
