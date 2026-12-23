use cryterm_vault::{Password, VaultError};
use gpui_kit::{
    Context, Div, Entity, IntoElement, Render, Subscription, TestSupportExt, Window,
    component::{
        Disableable,
        button::{Button, ButtonVariants},
        input::{InputContentType, InputEvent, InputState},
    },
    div,
    prelude::*,
};

use crate::{
    Sessions, VaultEvent, VaultPhase, VaultState,
    new_password_form::{NewPasswordForm, Purpose},
    restore_form::RestoreForm,
    start_over_form::StartOverForm,
    vault_form::{hint, password_field, problem, progress, typed_secret, vault_form},
    vault_state::explain,
};

/// What the lock screen offers.
enum Form {
    Unlock,
    ResetPassword(Entity<NewPasswordForm>),
    Restore(Entity<RestoreForm>),
    StartOver(Entity<StartOverForm>),
}

/// All that the window shows while the Vault is locked.
pub(crate) struct LockScreen {
    vault: Entity<VaultState>,
    sessions: Entity<Sessions>,
    form: Form,
    password: Entity<InputState>,
    /// What was entered last cannot be a Master Password.
    too_short: bool,
    /// A form has set a new Master Password, but the Vault was locked right after that.
    has_new_password: bool,
    _subscriptions: [Subscription; 3],
}

impl LockScreen {
    pub fn new(
        vault: Entity<VaultState>,
        sessions: Entity<Sessions>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Master password")
        });
        Self {
            _subscriptions: [
                cx.observe(&vault, |_, _, cx| cx.notify()),
                cx.subscribe_in(&vault, window, |screen, vault, event, window, cx| {
                    match event {
                        VaultEvent::RestoringStopped => {}
                        // The Vault was locked while a form was still opening it.
                        VaultEvent::Locked => {
                            screen.has_new_password = !matches!(screen.form, Form::Unlock)
                                && vault.read(cx).has_unconfirmed_code();
                        }
                        _ => return,
                    }
                    screen.show(Form::Unlock, window, cx);
                }),
                cx.subscribe_in(&password, window, |screen, _, event, window, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        screen.unlock(window, cx);
                    }
                }),
            ],
            vault,
            sessions,
            form: Form::Unlock,
            password,
            too_short: false,
            has_new_password: false,
        }
    }

    /// Gives the first field of the form the keyboard.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.form {
            Form::Unlock => self
                .password
                .update(cx, |password, cx| password.focus(window, cx)),
            Form::ResetPassword(form) => form.update(cx, |form, cx| form.focus(window, cx)),
            Form::Restore(form) => form.update(cx, |form, cx| form.focus(window, cx)),
            Form::StartOver(form) => form.update(cx, |form, cx| form.focus(window, cx)),
        }
    }

    fn show(&mut self, form: Form, window: &mut Window, cx: &mut Context<Self>) {
        self.form = form;
        self.focus(window, cx);
        cx.notify();
    }

    fn show_reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let vault = self.vault.clone();
        let form = cx.new(|cx| NewPasswordForm::new(vault, Purpose::Reset, window, cx));
        self.show(Form::ResetPassword(form), window, cx);
    }

    fn show_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (vault, sessions) = (self.vault.clone(), self.sessions.clone());
        let form = cx.new(|cx| RestoreForm::new(vault, sessions, window, cx));
        self.show(Form::Restore(form), window, cx);
    }

    fn show_start_over(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let vault = self.vault.clone();
        let form = cx.new(|cx| StartOverForm::new(vault, window, cx));
        self.show(Form::StartOver(form), window, cx);
    }

    fn unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = typed_secret(&self.password, cx);
        if self.is_busy(cx) || typed.as_str().is_empty() {
            return;
        }
        self.password
            .update(cx, |password, cx| password.set_value("", window, cx));
        // The button may have it.
        self.focus(window, cx);
        let password = Password::new(typed.as_str());
        self.too_short = password.is_err();
        if let Ok(password) = password {
            self.vault
                .update(cx, |vault, cx| vault.unlock(password, cx))
                .detach();
        }
        cx.notify();
    }

    fn is_busy(&self, cx: &Context<Self>) -> bool {
        matches!(self.vault.read(cx).phase(), VaultPhase::Busy)
    }
}

impl LockScreen {
    fn unlock_form(&self, cx: &mut Context<Self>) -> Div {
        let is_busy = self.is_busy(cx);
        let error = match self.vault.read(cx).phase() {
            // What keeps the Vault from opening matters more.
            VaultPhase::Locked(error) => {
                error.or(self.too_short.then_some(VaultError::WrongSecret))
            }
            _ => None,
        };
        vault_form("CryTerm is locked")
            .when(self.has_new_password, |form| {
                form.child(hint(
                    "The new master password is set. Unlock the vault with it to see the new \
                     recovery code.",
                ))
            })
            .child(password_field(
                "Master password",
                &self.password,
                InputContentType::Password,
                is_busy,
            ))
            .child(
                Button::new("unlock")
                    .primary()
                    .label("Unlock")
                    .disabled(is_busy)
                    .on_click(cx.listener(|screen, _, window, cx| screen.unlock(window, cx))),
            )
            .children(error.map(|error| problem(explain(error))))
            .when(is_busy, |form| form.child(progress("Unlocking…")))
            .when(self.vault.read(cx).is_asking_for_key(), |form| {
                form.child(progress(
                    "Looking for the key in the credential store of the system…",
                ))
            })
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(
                        Button::new("forgot-password")
                            .link()
                            .label("Forgot your password?")
                            .disabled(is_busy)
                            .on_click(cx.listener(|screen, _, window, cx| {
                                screen.show_reset(window, cx);
                            })),
                    )
                    .child(
                        Button::new("restore-backup")
                            .link()
                            .label("Restore a backup")
                            .disabled(is_busy)
                            .on_click(cx.listener(|screen, _, window, cx| {
                                screen.show_restore(window, cx);
                            })),
                    )
                    .child(
                        Button::new("start-over")
                            .link()
                            .label("Start over")
                            .disabled(is_busy)
                            .on_click(cx.listener(|screen, _, window, cx| {
                                screen.show_start_over(window, cx);
                            })),
                    ),
            )
    }

    fn back_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("back-to-unlocking")
            .label("Back")
            .disabled(self.is_busy(cx))
            .on_click(cx.listener(|screen, _, window, cx| {
                screen.show(Form::Unlock, window, cx);
            }))
    }
}

impl Render for LockScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let form = match &self.form {
            Form::Unlock => self.unlock_form(cx),
            Form::ResetPassword(form) => vault_form("Reset your master password")
                .child(hint(
                    "Choose a new master password with at least 12 characters. You also get a \
                     new recovery code, and this one stops working.",
                ))
                .child(form.clone())
                .child(self.back_button(cx)),
            Form::Restore(form) => vault_form(form.read(cx).title())
                .child(form.clone())
                .child(self.back_button(cx)),
            Form::StartOver(form) => vault_form("Start over")
                .child(hint(
                    "This deletes the vault with all hosts, keys and passwords in it for good, \
                     and ends all sessions. After that you create a new vault.",
                ))
                .child(form.clone())
                .child(self.back_button(cx)),
        };
        div()
            .id("lock-screen")
            .test_support()
            .size_full()
            .flex()
            .child(form)
    }
}
