use cryterm_ui::{DetailList, SectionHeading, tokens};
use cryterm_vault::SshKey;
use gpui_kit::{App, ClipboardItem, Div, Entity, component::button::Button, div, prelude::*};

use crate::{keys_area::KeysArea, side_panel::sections};

/// What the side panel shows about the selected key.
pub(crate) fn key_details(key: &SshKey, area: &Entity<KeysArea>, cx: &App) -> Div {
    let public_key = key.public_key.clone();
    let export = area.read(cx).export().clone();
    let (id, name) = (key.id, key.name.clone());
    let save = export.clone();
    sections()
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
                .child(
                    Button::new("copy-private-key")
                        .label("Copy private key")
                        .on_click({
                            let name = name.clone();
                            move |_, window, cx| {
                                export.update(cx, |export, cx| {
                                    export.ask_to_copy(id, name.clone(), window, cx);
                                });
                            }
                        }),
                )
                .child(
                    Button::new("save-private-key")
                        .label("Save as file…")
                        .on_click(move |_, window, cx| {
                            save.update(cx, |export, cx| {
                                export.ask_to_save(id, name.clone(), window, cx);
                            });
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
}
