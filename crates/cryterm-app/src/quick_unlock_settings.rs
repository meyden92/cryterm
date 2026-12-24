use cryterm_ui::tokens;
use cryterm_vault::{Password, PasswordError, VaultError};
use gpui_kit::{
    AnyElement, Context, Entity, IntoElement, Render, Subscription, Task, Window,
    component::{
        Disableable,
        button::{Button, ButtonVariants},
        input::{InputContentType, InputEvent, InputState},
    },
    div,
    prelude::*,
};

use crate::{
    VaultEvent, VaultState,
    quick_unlock::Availability,
    sign_in_view::{SignInEnded, SignInView},
    sync_texts::unlock_secret,
    vault_form::{hint, named_problem, password_field, progress, typed_secret},
    vault_state::{Proof, explain},
};

/// Switches Quick Unlock on, which takes the Master Password or signing in, and off.
pub(crate) struct QuickUnlockSettings {
    vault: Entity<VaultState>,
    /// Only for a Vault with a Master Password.
    password: Entity<InputState>,
    /// Only for a synced Vault, while the user signs in to switch it on.
    signing_in: Option<(Entity<SignInView>, Subscription)>,
    problem: Option<String>,
    /// While the Vault is at it.
    switching: Option<Task<()>>,
    _subscriptions: [Subscription; 3],
}

impl QuickUnlockSettings {
    pub fn new(vault: Entity<VaultState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Master password")
        });
        Self {
            _subscriptions: [
                cx.subscribe_in(&vault, window, |settings, vault, event, window, cx| {
                    match event {
                        VaultEvent::Opened => {
                            vault.update(cx, |vault, cx| vault.check_quick_unlock(cx));
                        }
                        VaultEvent::Locked => {
                            // The Vault goes on without it.
                            settings.switching = None;
                            settings.signing_in = None;
                            settings.problem = None;
                            settings.clear(window, cx);
                        }
                        _ => {}
                    }
                }),
                cx.subscribe_in(&password, window, |settings, _, event, window, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        settings.switch_on(window, cx);
                    }
                }),
                // The user may have set up a finger in the settings of the system.
                cx.observe_window_activation(window, |settings, window, cx| {
                    if window.is_window_active() {
                        settings
                            .vault
                            .update(cx, |vault, cx| vault.check_quick_unlock(cx));
                    }
                }),
            ],
            vault,
            password,
            signing_in: None,
            problem: None,
            switching: None,
        }
    }

    fn clear(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.password
            .update(cx, |password, cx| password.set_value("", window, cx));
    }

    fn switch_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = typed_secret(&self.password, cx);
        if self.switching.is_some() || typed.as_str().is_empty() {
            return;
        }
        self.clear(window, cx);
        match Password::new(typed.as_str()) {
            Ok(password) => self.switch_on_with(Proof::Password(password), cx),
            Err(PasswordError::TooShort) => {
                self.problem = Some(explain(VaultError::WrongSecret));
                cx.notify();
            }
        }
    }

    fn sign_in(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.vault.update(cx, |vault, cx| vault.sign_in(cx)) else {
            return;
        };
        let ended = cx.subscribe(&view, |settings, _, ended: &SignInEnded, cx| {
            settings.signing_in = None;
            match unlock_secret(ended.0.clone()) {
                Ok(secret) => settings.switch_on_with(Proof::SignIn(secret), cx),
                Err(problem) => settings.problem = Some(problem.to_owned()),
            }
            cx.notify();
        });
        self.signing_in = Some((view, ended));
        self.problem = None;
        cx.notify();
    }

    fn switch_on_with(&mut self, proof: Proof, cx: &mut Context<Self>) {
        let switched = self
            .vault
            .update(cx, |vault, cx| vault.switch_on_quick_unlock(proof, cx));
        self.follow(switched, cx);
    }

    fn switch_off(&mut self, cx: &mut Context<Self>) {
        let switched = self.vault.update(cx, VaultState::switch_off_quick_unlock);
        self.follow(switched, cx);
    }

    fn follow(&mut self, switched: Task<Result<(), String>>, cx: &mut Context<Self>) {
        self.problem = None;
        self.switching = Some(cx.spawn(async move |settings, cx| {
            let result = switched.await;
            // Fails when the window is gone.
            let _ = settings.update(cx, |settings, cx| {
                settings.switching = None;
                settings.problem = result.err();
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn password_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_busy = self.switching.is_some();
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(
                password_field(
                    "Master password",
                    &self.password,
                    InputContentType::Password,
                    is_busy,
                )
                .id("quick-unlock-password"),
            )
            .child(
                Button::new("switch-on-quick-unlock")
                    .primary()
                    .label("Switch on Quick Unlock")
                    .disabled(is_busy)
                    .on_click(cx.listener(|settings, _, window, cx| {
                        settings.switch_on(window, cx);
                    })),
            )
            .when(is_busy, |form| form.child(progress("Switching it on…")))
            .into_any_element()
    }

    fn sign_in_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let form = div().flex().flex_col().gap(tokens::SPACE_M);
        if let Some((view, _)) = &self.signing_in {
            return form
                .child(view.clone())
                .child(
                    div().flex().child(
                        Button::new("cancel-switching-on")
                            .label("Cancel")
                            .on_click(cx.listener(|settings, _, _, cx| {
                                settings.signing_in = None;
                                cx.notify();
                            })),
                    ),
                )
                .into_any_element();
        }
        let is_busy = self.switching.is_some();
        form.child(
            Button::new("switch-on-quick-unlock")
                .primary()
                .label("Sign in to switch on Quick Unlock")
                .disabled(is_busy)
                .on_click(cx.listener(|settings, _, _, cx| settings.sign_in(cx))),
        )
        .when(is_busy, |form| form.child(progress("Switching it on…")))
        .into_any_element()
    }
}

impl Render for QuickUnlockSettings {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vault = self.vault.read(cx);
        let content = if vault.has_quick_unlock() {
            Button::new("switch-off-quick-unlock")
                .label("Switch off Quick Unlock")
                .disabled(self.switching.is_some())
                .on_click(cx.listener(|settings, _, _, cx| settings.switch_off(cx)))
                .into_any_element()
        } else {
            match vault.quick_unlock_availability() {
                Some(Availability::Available) if vault.sync_server().is_some() => {
                    self.sign_in_form(cx)
                }
                Some(Availability::Available) => self.password_form(cx),
                Some(Availability::NotSetUp) => hint(
                    "It cannot be switched on, because no fingerprint is set up on this device. \
                     Add one in the settings of the system first.",
                )
                .into_any_element(),
                _ => hint(
                    "It cannot be switched on, because this device has no fingerprint sensor or \
                     the sensor cannot be used now, for example because the lid is closed.",
                )
                .into_any_element(),
            }
        };
        let problem = self.problem.clone();
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(content)
            .children(problem.map(|problem| named_problem("quick-unlock-problem", problem)))
    }
}
