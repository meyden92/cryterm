use cryterm_ui::{SectionHeading, tokens};
use gpui_kit::{
    AnyView, App, Context, IntoElement, Render, Window, component::scroll::ScrollableElement, div,
    prelude::*,
};

use crate::{
    AreaContext,
    backup_settings::BackupSettings,
    lock_settings::LockSettings,
    new_password_form::{NewPasswordForm, Purpose},
    vault_form::{WIDTH, hint},
};

/// A part of the settings below a heading of its own.
struct Section {
    title: &'static str,
    /// What the user should know before changing it.
    hint: &'static str,
    /// Creates its view, once for every window.
    view: fn(&AreaContext, &mut Window, &mut App) -> AnyView,
}

/// All sections in their order.
const SECTIONS: &[Section] = &[
    Section {
        title: "Lock the vault",
        hint: "While it is locked, CryTerm shows nothing but the lock screen. Connected sessions go \
               on.",
        view: |context, window, cx| {
            let vault = context.vault.clone();
            cx.new(|cx| LockSettings::new(vault, window, cx)).into()
        },
    },
    Section {
        title: "Master password",
        hint: "With a new master password you also get a new recovery code, and the old one stops \
               working. Backups keep the password they were made with.",
        view: |context, window, cx| {
            let vault = context.vault.clone();
            cx.new(|cx| NewPasswordForm::new(vault, Purpose::Change, window, cx))
                .into()
        },
    },
    Section {
        title: "Backup",
        hint: "A backup is one encrypted file with everything in the vault, also the trash, but \
               not the settings. Keep it on another device: it brings all of it back if this one \
               is lost or the vault is damaged.",
        view: |context, _, cx| cx.new(|cx| BackupSettings::new(context.clone(), cx)).into(),
    },
];

/// The Area with the settings of the app.
pub struct SettingsArea {
    /// The view of every section in [`SECTIONS`].
    views: Vec<AnyView>,
}

impl SettingsArea {
    pub fn new(context: &AreaContext, window: &mut Window, cx: &mut App) -> Self {
        let views = SECTIONS.iter().map(|it| (it.view)(context, window, cx));
        Self {
            views: views.collect(),
        }
    }
}

impl Render for SettingsArea {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let sections = SECTIONS.iter().zip(&self.views).map(|(section, view)| {
            div()
                .id(section.title)
                .w(WIDTH)
                .flex()
                .flex_col()
                .gap(tokens::SPACE_M)
                .child(SectionHeading::new("heading", section.title))
                .child(hint(section.hint))
                .child(view.clone())
        });
        div()
            .size_full()
            .p(tokens::SPACE_XL)
            .flex()
            .flex_col()
            .gap(tokens::SPACE_XL)
            .children(sections)
            .overflow_y_scrollbar()
    }
}
