use std::{cell::Cell, rc::Rc};

use cryterm_ui::tokens;
use cryterm_vault::Backup;
use gpui_kit::{
    App, Context, Entity, IntoElement, Render, Role, SharedString, Subscription, TestSupportExt,
    Window,
    component::{
        Disableable,
        button::{Button, ButtonVariants},
        input::InputEvent,
    },
    div,
    prelude::*,
};

use crate::{
    Sessions, VaultPhase, VaultState,
    backup_texts::describe,
    form_dialog::DialogForm,
    new_password_form::{NewPasswordForm, NotRestored},
    open_backup_form::OpenBackupForm,
    question::{Question, answer, ask},
    vault_form::hint,
};

/// Makes a new Vault from a Backup, as long as none is open. If there is a locked
/// one, it takes its place. Whoever shows it has to end it at
/// [`VaultEvent::RestoringStopped`](crate::VaultEvent::RestoringStopped).
pub(crate) struct RestoreForm {
    vault: Entity<VaultState>,
    sessions: Entity<Sessions>,
    open: Entity<OpenBackupForm>,
    /// Once the Backup is open.
    new_password: Option<NewPassword>,
    _enter: Subscription,
}

struct NewPassword {
    form: Entity<NewPasswordForm>,
    /// What the Backup would bring back.
    description: SharedString,
    _failure: Subscription,
}

impl RestoreForm {
    pub fn new(
        vault: Entity<VaultState>,
        sessions: Entity<Sessions>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let restore = cx.weak_entity();
        let open = cx.new(|cx| {
            let on_backup = move |backup, window: &mut Window, cx: &mut App| {
                // Fails when the user has left the form.
                let _ = restore.update(cx, |restore, cx| restore.review(backup, window, cx));
            };
            OpenBackupForm::new(on_backup, window, cx)
        });
        let password = open.read(cx).password().clone();
        // The parent ends it when the Vault says so.
        vault.update(cx, |vault, cx| vault.set_restoring(true, cx));
        cx.on_release(|restore, cx| {
            restore
                .vault
                .update(cx, |vault, cx| vault.set_restoring(false, cx));
        })
        .detach();
        Self {
            _enter: cx.subscribe_in(&password, window, |restore, _, event, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    restore.submit(window, cx);
                }
            }),
            vault,
            sessions,
            open,
            new_password: None,
        }
    }

    pub fn title(&self) -> &'static str {
        match self.new_password {
            None => "Restore a backup",
            Some(_) => "Choose a new master password",
        }
    }

    /// Gives the first field the keyboard.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.new_password {
            None => self.open.update(cx, |open, cx| open.focus(window, cx)),
            Some(NewPassword { form, .. }) => form.update(cx, |form, cx| form.focus(window, cx)),
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open.update(cx, |open, cx| open.submit(window, cx));
    }

    /// Asks before the Backup takes the place of a Vault.
    fn review(&mut self, backup: Backup, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.vault.read(cx).phase(), VaultPhase::Missing) {
            return self.ask_for_password(backup, window, cx);
        }
        let question = Question {
            title: "Replace the vault on this device?".into(),
            description: format!(
                "{} It takes the place of the vault that is on this device now, and all sessions \
                 end. CryTerm keeps the file of the old vault until you have unlocked the new one.",
                describe(&backup)
            )
            .into(),
            is_production: false,
            details: None,
            yes: || answer("Continue"),
        };
        let restore = cx.weak_entity();
        // The answer can come only once, but the dialog cannot know.
        let backup = Rc::new(Cell::new(Some(backup)));
        let go_on = move |window: &mut Window, cx: &mut App| {
            if let Some(backup) = backup.take() {
                // Fails when the form is gone.
                let _ = restore.update(cx, |restore, cx| {
                    restore.ask_for_password(backup, window, cx);
                });
            }
        };
        ask(question, go_on, self.sessions.clone(), window, cx);
    }

    fn ask_for_password(&mut self, backup: Backup, window: &mut Window, cx: &mut Context<Self>) {
        let description = describe(&backup).into();
        let vault = self.vault.clone();
        let form = cx.new(|cx| NewPasswordForm::for_backup(vault, backup, window, cx));
        let failure = cx.subscribe_in(
            &form,
            window,
            |restore, _, NotRestored(problem), window, cx| {
                restore.new_password = None;
                restore.open.update(cx, |open, cx| {
                    open.show_problem(problem.clone(), window, cx);
                });
                cx.notify();
            },
        );
        self.new_password = Some(NewPassword {
            form,
            description,
            _failure: failure,
        });
        self.focus(window, cx);
        cx.notify();
    }
}

impl Render for RestoreForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let form = div().flex().flex_col().gap(tokens::SPACE_M);
        match &self.new_password {
            None => form
                .child(hint(
                    "It brings back everything that was in the vault when the backup was made. You \
                     need the password that was chosen for it.",
                ))
                .child(self.open.clone())
                .child(
                    Button::new("open-backup")
                        .primary()
                        .label("Open backup")
                        .disabled(self.open.read(cx).is_opening())
                        .on_click(cx.listener(|restore, _, window, cx| restore.submit(window, cx))),
                ),
            Some(NewPassword {
                form: new_password,
                description,
                ..
            }) => form
                .child(
                    div()
                        .id("backup-description")
                        .test_support()
                        .role(Role::Label)
                        .aria_label(description.clone())
                        .child(description.clone()),
                )
                .child(hint(
                    "It needs at least 12 characters. You also get a new recovery code.",
                ))
                .child(new_password.clone()),
        }
    }
}
