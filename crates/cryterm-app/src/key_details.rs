use cryterm_ui::{DetailList, EmptyState, SectionHeading, tokens};
use gpui_kit::{
    AnyElement, App, ClipboardItem, Entity, IntoElement, component::button::Button, div, prelude::*,
};

use crate::keys_area::KeysArea;

/// What the side panel shows about the selected key.
pub(crate) fn key_details(area: &Entity<KeysArea>, cx: &App) -> AnyElement {
    let Some(key) = area.read(cx).selected_key(cx) else {
        return EmptyState::new(
            "no-key-selected",
            "No key selected",
            "Select a key to see its details.",
        )
        .into_any_element();
    };
    let public_key = key.public_key.clone();
    div()
        .flex()
        .flex_col()
        .gap(tokens::SPACE_L)
        .child(SectionHeading::new("side-panel-key", key.name.clone()))
        .child(
            DetailList::new("key-details")
                .row("Type", key.algorithm.clone())
                .row("Fingerprint", key.fingerprint.clone())
                .row("Public key", public_key.clone())
                .truncated(),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(tokens::SPACE_S)
                .child(
                    Button::new("copy-public-key")
                        .label("Copy public key")
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(public_key.clone()));
                        }),
                )
                .child(Button::new("rename-key").label("Rename").on_click({
                    let area = area.clone();
                    move |_, window, cx| {
                        area.update(cx, |area, cx| area.ask_for_other_name(window, cx));
                    }
                }))
                .child(Button::new("delete-key").label("Delete").on_click({
                    let area = area.clone();
                    move |_, window, cx| {
                        area.update(cx, |area, cx| area.ask_to_delete(window, cx));
                    }
                })),
        )
        .into_any_element()
}
