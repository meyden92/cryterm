use cryterm_ui::{SectionHeading, tokens};
use gpui_kit::{
    AnyView, App, Context, Entity, IntoElement, Render, ScrollHandle, Window,
    component::scroll::ScrollableElement, div, prelude::*,
};

use crate::{
    AreaContext, VaultState,
    backup_settings::BackupSettings,
    devices_section::DevicesSection,
    files_settings::FilesSettings,
    global_terminal_settings::GlobalTerminalSettings,
    lock_settings::LockSettings,
    new_password_form::{NewPasswordForm, Purpose},
    production_settings::ProductionSettings,
    quick_unlock::Availability,
    quick_unlock_settings::QuickUnlockSettings,
    recovery_code_settings::RecoveryCodeSettings,
    shortcut_settings::ShortcutSettings,
    sync_settings::SyncSettings,
    vault_form::{WIDTH, hint},
};

/// A part of the settings below a heading of its own.
struct Section {
    title: &'static str,
    /// What the user should know before changing it.
    hint: &'static str,
    /// Whether this system and this Vault have it at all.
    is_there: fn(&VaultState) -> bool,
    /// Creates its view, once for every window.
    view: fn(&AreaContext, &mut Window, &mut App) -> AnyView,
}

pub const QUICK_UNLOCK: &str = "Quick Unlock";
pub const SYNC: &str = "Sync";

/// All sections in their order.
const SECTIONS: &[Section] = &[
    Section {
        title: "Terminal",
        hint: "How all terminals look, on all your devices. A host can have values of its own.",
        is_there: |_| true,
        view: |context, window, cx| {
            let vault = context.vault.clone();
            cx.new(|cx| GlobalTerminalSettings::new(vault, window, cx))
                .into()
        },
    },
    Section {
        title: "Keyboard shortcuts",
        hint: "They go with the vault to all your devices, but macOS has its own: what you change \
               there does not apply to Windows and Linux, and the other way around.",
        is_there: |_| true,
        view: |context, _, cx| {
            let context = context.clone();
            cx.new(|cx| ShortcutSettings::new(context, cx)).into()
        },
    },
    Section {
        title: "Lock the vault",
        hint: "While it is locked, CryTerm shows nothing but the lock screen. Connected sessions go \
               on.",
        is_there: |_| true,
        view: |context, window, cx| {
            let context = context.clone();
            cx.new(|cx| LockSettings::new(context, window, cx)).into()
        },
    },
    Section {
        title: QUICK_UNLOCK,
        hint: "Opens the vault with your fingerprint, also after a restart. If the vault has a \
               master password, CryTerm asks for it again after 14 days. Other programs of your \
               user account can ask for your fingerprint as well, so cancel every request that you \
               have not caused.",
        is_there: |vault| {
            let availability = vault.quick_unlock_availability();
            availability.is_some_and(|it| it != Availability::Unsupported)
        },
        view: |context, window, cx| {
            let vault = context.vault.clone();
            cx.new(|cx| QuickUnlockSettings::new(vault, window, cx))
                .into()
        },
    },
    Section {
        title: "Master password",
        hint: "With a new master password you also get a new recovery code, and the old one stops \
               working. Backups keep the password they were made with.",
        is_there: |vault| vault.sync_server().is_none(),
        view: |context, window, cx| {
            let vault = context.vault.clone();
            cx.new(|cx| NewPasswordForm::new(vault, Purpose::Change, window, cx))
                .into()
        },
    },
    Section {
        title: "Backup",
        hint: "A backup is one encrypted file with everything in the vault, also the trash, but \
               without what applies to this device alone, such as when it locks. Keep it on \
               another device: it brings all of it back if this one is lost or the vault is \
               damaged.",
        is_there: |_| true,
        view: |context, _, cx| cx.new(|cx| BackupSettings::new(context.clone(), cx)).into(),
    },
    Section {
        title: SYNC,
        hint: "Keeps the vault the same on all your devices, with a sync server that you or \
               somebody you know runs. The server cannot read the vault. Instead of the master \
               password, you sign in to open it.",
        is_there: |_| true,
        view: |context, window, cx| cx.new(|cx| SyncSettings::new(context, window, cx)).into(),
    },
    Section {
        title: "Devices",
        hint: "All of these have the vault. Remove a device before you give it away. This one leaves \
               with “Turn off sync…”.",
        is_there: |vault| vault.sync_server().is_some(),
        view: |context, _, cx| cx.new(|cx| DevicesSection::new(context.clone(), cx)).into(),
    },
    Section {
        title: "Recovery code",
        hint: "Opens the vault when you cannot sign in, and brings it to a new device when you \
               have no other one left. Get a new one if you have lost it, or if somebody else may \
               have seen it.",
        is_there: |vault| vault.sync_server().is_some(),
        view: |context, _, cx| {
            let context = context.clone();
            cx.new(|cx| RecoveryCodeSettings::new(context, cx)).into()
        },
    },
    Section {
        title: "Files",
        hint: "The programs that you have chosen for files of a type. They apply to this device \
               alone.",
        is_there: |_| true,
        view: |context, _, cx| {
            let vault = context.vault.clone();
            cx.new(|cx| FilesSettings::new(vault, cx)).into()
        },
    },
    Section {
        title: "Production hosts",
        hint: "Before a command that matches one of these patterns goes to a production host, \
               CryTerm asks, and also before pasted text with a line break does. The words of a \
               pattern have to be in the command in this order. “*” stands for any characters in a \
               word, and alone for any number of words. This catches mistakes, but not what an \
               alias or a script does. Your own patterns apply on all your devices.",
        is_there: |_| true,
        view: |context, window, cx| {
            let vault = context.vault.clone();
            cx.new(|cx| ProductionSettings::new(vault, window, cx))
                .into()
        },
    },
];

/// The Area with the settings of the app.
pub struct SettingsArea {
    /// The view of every section in [`SECTIONS`].
    views: Vec<AnyView>,
    vault: Entity<VaultState>,
    scroll: ScrollHandle,
}

impl SettingsArea {
    pub fn new(context: &AreaContext, window: &mut Window, cx: &mut App) -> Self {
        let views = SECTIONS.iter().map(|it| (it.view)(context, window, cx));
        Self {
            views: views.collect(),
            vault: context.vault.clone(),
            scroll: ScrollHandle::new(),
        }
    }

    /// Scrolls to the section with this title, which this Vault must have.
    pub fn show(&self, title: &str, cx: &App) {
        let vault = self.vault.read(cx);
        let mut sections = SECTIONS.iter().filter(|section| (section.is_there)(vault));
        let position = sections.position(|section| section.title == title);
        self.scroll
            .scroll_to_top_of_item(position.expect("this Vault has the section"));
    }
}

impl Render for SettingsArea {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vault = self.vault.read(cx);
        let sections = SECTIONS.iter().zip(&self.views);
        let sections = sections.filter(|(section, _)| (section.is_there)(vault));
        let sections = sections.map(|(section, view)| {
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
        let sections = div()
            .id("settings")
            .size_full()
            .p(tokens::SPACE_XL)
            .flex()
            .flex_col()
            .gap(tokens::SPACE_XL)
            .children(sections)
            .overflow_y_scroll()
            .track_scroll(&self.scroll);
        // Outside of what scrolls, or it would scroll as well.
        div()
            .relative()
            .size_full()
            .child(sections)
            .vertical_scrollbar(&self.scroll)
    }
}
