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
    vault_form::{hint, named_problem, password_field, progress, typed_secret},
    vault_state::explain,
};

/// Switches Quick Unlock on, which takes the Master Password, and off.
pub(crate) struct QuickUnlockSettings {
    vault: Entity<VaultState>,
    password: Entity<InputState>,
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
            Ok(password) => {
                let switched = self
                    .vault
                    .update(cx, |vault, cx| vault.switch_on_quick_unlock(password, cx));
                self.follow(switched, cx);
            }
            Err(PasswordError::TooShort) => {
                self.problem = Some(explain(VaultError::WrongSecret));
                cx.notify();
            }
        }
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
