use cryterm_ui::{DetailList, SectionHeading, tokens};
use cryterm_vault::Identity;
use gpui_kit::{AnyElement, App, Entity, IntoElement, component::button::Button, div, prelude::*};

use crate::{AreaContext, first_click::first_click, hosts::key_name, keys_area::KeysArea};

/// What the side panel shows about the selected Identity.
pub(crate) fn identity_details(
    identity: &Identity,
    area: &Entity<KeysArea>,
    context: &AreaContext,
    cx: &App,
) -> AnyElement {
    let contents = context.vault.read(cx).contents();
    let key = contents.map(|contents| key_name(contents, identity.login.key));
    let hosts = host_names(identity, context, cx);
    let hosts = match hosts.is_empty() {
        true => "None".to_owned(),
        false => hosts.join(", "),
    };
    let edit = area.clone();
    let delete = area.clone();
    div()
        .flex()
        .flex_col()
        .gap(tokens::SPACE_L)
        .child(SectionHeading::new(
            "side-panel-identity",
            identity.name.clone(),
        ))
        .child(
            DetailList::new("identity-details")
                .row("User", identity.login.user.clone())
                .row("Key", key.unwrap_or_default())
                .row("Hosts", hosts),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(tokens::SPACE_S)
                .child(
                    Button::new("edit-identity")
                        .label("Edit")
                        .on_click(first_click(move |window, cx| {
                            edit.update(cx, |area, cx| area.edit_identity(window, cx));
                        })),
                )
                .child(
                    Button::new("delete-identity")
                        .label("Delete")
                        .on_click(first_click(move |window, cx| {
                            delete.update(cx, |area, cx| area.ask_to_delete(window, cx));
                        })),
                ),
        )
        .into_any_element()
}

/// The names of all Hosts that use the Identity.
pub(crate) fn host_names(identity: &Identity, context: &AreaContext, cx: &App) -> Vec<String> {
    let hosts = context.hosts.read(cx);
    let ids = context.identities.read(cx).hosts(identity.id, cx);
    let hosts = ids.into_iter().filter_map(|id| hosts.get(id, cx));
    hosts.map(|host| host.name.clone()).collect()
}
