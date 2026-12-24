use cryterm_ui::{TruncatedText, tokens};
use cryterm_vault::Contents;
use gpui_kit::{
    App, Context, Entity, IntoElement, Render, Role, SharedString, Subscription, TestSupportExt,
    Window,
    component::{Sizable, button::Button},
    div,
    prelude::*,
    px,
};

use crate::VaultState;

/// Lists the programs that the user has chosen for files, and forgets them.
pub(crate) struct FilesSettings {
    vault: Entity<VaultState>,
    _vault_changes: Subscription,
}

impl FilesSettings {
    pub fn new(vault: Entity<VaultState>, cx: &mut Context<Self>) -> Self {
        Self {
            _vault_changes: cx.observe(&vault, |_, _, cx| cx.notify()),
            vault,
        }
    }

    /// The window tells if this cannot be written.
    fn remove(&self, file_type: String, cx: &mut App) {
        let change = move |contents: &mut Contents| {
            contents.settings.programs.remove(&file_type);
        };
        self.vault
            .update(cx, |vault, cx| vault.change(change, cx))
            .detach();
    }
}

impl Render for FilesSettings {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let contents = self.vault.read(cx).contents();
        let programs = contents
            .into_iter()
            .flat_map(|contents| &contents.settings.programs);
        let rows = programs.map(|(file_type, program)| {
            let to_remove = file_type.clone();
            div()
                .id(SharedString::from(file_type))
                .test_support()
                .flex()
                .items_center()
                .gap(tokens::SPACE_M)
                .child(
                    div()
                        .w(px(80.))
                        .flex_shrink_0()
                        .child(TruncatedText::new("file-type", file_type)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(tokens::TEXT_MUTED)
                        .child(TruncatedText::new(
                            "program",
                            program.to_string_lossy().into_owned(),
                        )),
                )
                .child(
                    Button::new("remove-program")
                        .small()
                        .label("Remove")
                        .accessibility_label(format!("Remove the program for {file_type}"))
                        .on_click(cx.listener(move |settings, _, _, cx| {
                            settings.remove(to_remove.clone(), cx);
                        })),
                )
        });
        let rows: Vec<_> = rows.collect();
        let default = rows.is_empty().then(|| {
            div()
                .id("no-programs")
                .test_support()
                .role(Role::Label)
                .aria_label(DEFAULT_PROGRAM)
                .text_color(tokens::TEXT_MUTED)
                .child(DEFAULT_PROGRAM)
        });
        div()
            .id("programs")
            .flex()
            .flex_col()
            .gap(tokens::SPACE_S)
            .children(default)
            .children(rows)
    }
}

const DEFAULT_PROGRAM: &str = "CryTerm opens files with the default program of this computer.";
