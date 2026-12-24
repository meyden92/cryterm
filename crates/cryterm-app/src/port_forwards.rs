use std::time::SystemTime;

use cryterm_vault::{
    Contents, Endpoint, ForwardRule, PortForward, PortForwardId, Vault, VaultError,
};
use gpui_kit::{App, Context, Entity, Subscription, Task, WeakEntity};

use crate::{
    VaultState, forwarding_area::ForwardingArea, history_section::endpoint_text, route::ARROW,
};

/// All Port Forwards in the open Vault, which leaves out those in the Trash. The window
/// tells if a change cannot be written.
pub struct PortForwards {
    vault: Entity<VaultState>,
    area: Option<WeakEntity<ForwardingArea>>,
    _vault_changes: Subscription,
}

impl PortForwards {
    pub fn new(vault: Entity<VaultState>, cx: &mut Context<Self>) -> Self {
        Self {
            _vault_changes: cx.observe(&vault, |_, _, cx| cx.notify()),
            vault,
            area: None,
        }
    }

    pub(crate) fn set_area(&mut self, area: WeakEntity<ForwardingArea>) {
        self.area = Some(area);
    }

    /// For whoever does not know the Area.
    pub(crate) fn area(&self) -> Option<Entity<ForwardingArea>> {
        self.area.as_ref()?.upgrade()
    }

    pub fn list<'a>(&self, cx: &'a App) -> impl Iterator<Item = &'a PortForward> + use<'a> {
        let contents = self.vault.read(cx).contents().into_iter();
        let forwards = contents.flat_map(|contents| &contents.port_forwards);
        forwards.filter(|forward| forward.deleted_at.is_none())
    }

    pub fn get<'a>(&self, id: PortForwardId, cx: &'a App) -> Option<&'a PortForward> {
        self.list(cx).find(|forward| forward.id == id)
    }

    pub(crate) fn add(
        &self,
        forward: PortForward,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.change(|contents| contents.port_forwards.push(forward), cx)
    }

    /// See [`Hosts::update`](crate::Hosts::update).
    pub(crate) fn update(
        &self,
        shown: PortForward,
        update: impl FnOnce(&mut PortForward) + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let update = move |vault: &mut Vault| {
            let mut edited = shown.clone();
            update(&mut edited);
            let mut forwards = vault.contents().port_forwards.iter();
            let current = forwards.find(|forward| forward.id == shown.id);
            // A name that only follows the rule gives way to one that somebody chose.
            if follows_rule(&shown)
                && follows_rule(&edited)
                && current.is_some_and(|current| !follows_rule(current))
            {
                edited.name.clone_from(&shown.name);
            }
            vault.change(|contents| contents.apply_edit(&shown, edited))
        };
        self.vault.update(cx, |vault, cx| vault.edit(update, cx))
    }

    /// Moves it to the Trash.
    pub fn delete(
        &self,
        id: PortForwardId,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let delete = move |contents: &mut Contents| {
            let mut forwards = contents.port_forwards.iter_mut();
            if let Some(forward) = forwards.find(|forward| forward.id == id) {
                forward.deleted_at = Some(SystemTime::now());
            }
        };
        self.change(delete, cx)
    }

    fn change(
        &self,
        change: impl FnOnce(&mut Contents) + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.vault.update(cx, |vault, cx| vault.change(change, cx))
    }
}

/// The name of a Port Forward to which the user has given none.
pub(crate) fn name_after(rule: &ForwardRule) -> String {
    match rule {
        ForwardRule::Local { bind, destination } | ForwardRule::Remote { bind, destination } => {
            format!("{}{ARROW}{}", bind.port, endpoint_text(destination))
        }
        ForwardRule::Dynamic { bind } => format!("SOCKS5 on {}", bind.port),
    }
}

/// Whether the user has given it no name.
pub(crate) fn follows_rule(forward: &PortForward) -> bool {
    forward.name == name_after(&forward.rule)
}

pub(crate) fn kind(rule: &ForwardRule) -> &'static str {
    match rule {
        ForwardRule::Local { .. } => "Local",
        ForwardRule::Remote { .. } => "Remote",
        ForwardRule::Dynamic { .. } => "Dynamic",
    }
}

/// Where programs connect to. `host` is the name of the Host, on which that is for the
/// kind Remote.
pub(crate) fn listens_on(rule: &ForwardRule, host: &str) -> String {
    match rule {
        ForwardRule::Local { bind, .. } | ForwardRule::Dynamic { bind } => endpoint_text(bind),
        ForwardRule::Remote { bind, .. } => format!("{host}: {}", endpoint_text(bind)),
    }
}

pub(crate) fn destination(rule: &ForwardRule) -> String {
    match rule {
        ForwardRule::Local { destination, .. } | ForwardRule::Remote { destination, .. } => {
            endpoint_text(destination)
        }
        ForwardRule::Dynamic { .. } => "Any (SOCKS5)".to_owned(),
    }
}

/// Whether only programs on the same device get there.
pub(crate) fn is_loopback(address: &str) -> bool {
    let ip = address.parse().map(|ip: std::net::IpAddr| ip.is_loopback());
    ip.unwrap_or(address.eq_ignore_ascii_case("localhost"))
}
