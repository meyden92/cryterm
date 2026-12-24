use cryterm_vault::{Password, VaultError};
use gpui_kit::{
    App, Context, Div, Entity, IntoElement, Render, Subscription, TestSupportExt, Window,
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
    vault_form::{
        hint, named_problem, password_field, problem, progress, typed_secret, vault_form,
    },
    vault_state::explain,
};

/// What the lock screen offers.
enum Form {
    Unlock,
    ResetPassword(Entity<NewPasswordForm>),
    Restore(Entity<RestoreForm>),
    StartOver(Entity<StartOverForm>),
}

/// When the lock screen asks for Quick Unlock by itself, which it does once at most.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OwnQuestion {
    /// As soon as the window is active and the Vault can be opened that way.
    Due,
    /// Only when the user comes back from another window.
    AfterReturn,
    /// Somebody has asked already.
    Over,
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
    own_question: OwnQuestion,
    _subscriptions: [Subscription; 4],
}

impl LockScreen {
    /// Whoever has just locked the Vault by hand does not want to open it at once.
    pub fn new(
        vault: Entity<VaultState>,
        sessions: Entity<Sessions>,
        is_locked_by_hand: bool,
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
                cx.observe_in(&vault, window, |screen, _, window, cx| {
                    screen.ask_by_itself(window, cx);
                    cx.notify();
                }),
                cx.observe_window_activation(window, |screen, window, cx| {
                    if !window.is_window_active() && screen.own_question == OwnQuestion::AfterReturn
                    {
                        screen.own_question = OwnQuestion::Due;
                    }
                    screen.ask_by_itself(window, cx);
                }),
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
            own_question: match is_locked_by_hand {
                true => OwnQuestion::AfterReturn,
                false => OwnQuestion::Due,
            },
        }
    }

    /// Asks for Quick Unlock if it is time for that.
    pub fn ask_by_itself(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.own_question == OwnQuestion::Due
            && matches!(self.form, Form::Unlock)
            && window.is_window_active()
            && self.vault.read(cx).is_ready_for_quick_unlock()
        {
            self.ask_for_quick_unlock(cx);
        }
    }

    fn ask_for_quick_unlock(&mut self, cx: &mut Context<Self>) {
        self.own_question = OwnQuestion::Over;
        self.vault
            .update(cx, |vault, cx| vault.ask_for_quick_unlock(cx));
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

    /// Whether there is a part of the Master Password that was not submitted.
    pub fn is_typing(&self, cx: &App) -> bool {
        matches!(self.form, Form::Unlock) && !typed_secret(&self.password, cx).as_str().is_empty()
    }

    fn show(&mut self, form: Form, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(form, Form::Unlock) {
            // The user has decided against it, and nothing may open the Vault underneath.
            self.vault
                .update(cx, |vault, cx| vault.stop_asking_for_quick_unlock(cx));
        }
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
        let vault = self.vault.read(cx);
        let is_asking = vault.is_asking_for_quick_unlock();
        let quick_unlock = vault.has_quick_unlock().then(|| {
            Button::new("quick-unlock")
                .label("Use Quick Unlock")
                .disabled(is_busy || is_asking)
                .on_click(cx.listener(|screen, _, window, cx| {
                    screen.ask_for_quick_unlock(cx);
                    // The button has it now.
                    screen.focus(window, cx);
                }))
        });
        let quick_unlock_problem = vault.quick_unlock_problem();
        let progress_text = if is_busy {
            Some("Unlocking…")
        } else if vault.is_asking_for_key() {
            Some("Looking for the key in the credential store of the system…")
        } else if is_asking {
            Some("Confirm with your fingerprint, or enter your master password.")
        } else {
            None
        };
        let error = match vault.phase() {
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
            .children(quick_unlock)
            .children(error.map(|error| problem(explain(error))))
            .children(
                quick_unlock_problem
                    .map(|problem| named_problem("quick-unlock-problem", problem.explain())),
            )
            .children(progress_text.map(progress))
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
