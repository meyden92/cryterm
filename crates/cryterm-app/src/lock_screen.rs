use cryterm_vault::{Password, VaultError};
use gpui_kit::{
    Context, Entity, IntoElement, Render, Subscription, TestSupportExt, Window,
    component::{
        Disableable,
        button::{Button, ButtonVariants},
        input::{InputContentType, InputEvent, InputState},
    },
    div,
    prelude::*,
};

use crate::{
    VaultPhase, VaultState,
    vault_form::{password_field, problem, progress, typed_secret, vault_form},
    vault_state::explain,
};

/// All that the window shows while the Vault is locked.
pub(crate) struct LockScreen {
    vault: Entity<VaultState>,
    password: Entity<InputState>,
    /// What was entered last cannot be a Master Password.
    too_short: bool,
    _subscriptions: [Subscription; 2],
}

impl LockScreen {
    pub fn new(vault: Entity<VaultState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Master password")
        });
        Self {
            _subscriptions: [
                cx.observe(&vault, |_, _, cx| cx.notify()),
                cx.subscribe_in(&password, window, |screen, _, event, window, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        screen.unlock(window, cx);
                    }
                }),
            ],
            vault,
            password,
            too_short: false,
        }
    }

    /// Gives the password field the keyboard.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.password
            .update(cx, |password, cx| password.focus(window, cx));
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

impl Render for LockScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_busy = self.is_busy(cx);
        let error = match self.vault.read(cx).phase() {
            _ if self.too_short => Some(VaultError::WrongSecret),
            VaultPhase::Locked(error) => *error,
            _ => None,
        };
        let form = vault_form("CryTerm is locked")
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
            .when(is_busy, |form| form.child(progress("Unlocking…")));
        div()
            .id("lock-screen")
            .test_support()
            .size_full()
            .flex()
            .child(form)
    }
}
