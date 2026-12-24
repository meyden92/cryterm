use cryterm_ui::tokens;
use cryterm_vault::{RecoveryCode, VaultError};
use gpui_kit::{
    App, Context, Entity, IntoElement, Render, Subscription, Task, Window,
    component::{
        Disableable,
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
    },
    div,
    prelude::*,
};

use crate::{
    VaultPhase, VaultState,
    vault_form::{problem, progress, typed_secret},
    vault_state::explain,
};

/// Opens a locked, synced Vault with the Recovery Code, which stays valid.
pub(crate) struct RecoveryCodeForm {
    vault: Entity<VaultState>,
    code: Entity<InputState>,
    problem: Option<String>,
    /// While the Vault is at it.
    unlocking: Option<Task<()>>,
    _code_events: Subscription,
}

impl RecoveryCodeForm {
    pub fn new(vault: Entity<VaultState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let code = cx.new(|cx| InputState::new(window, cx).placeholder("Recovery code"));
        Self {
            _code_events: cx.subscribe_in(&code, window, |form, _, event, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    form.unlock(window, cx);
                }
            }),
            vault,
            code,
            problem: None,
            unlocking: None,
        }
    }

    /// Gives the field the keyboard.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.code.update(cx, |code, cx| code.focus(window, cx));
    }

    /// Whether there is a part of the code that was not submitted.
    pub fn is_typing(&self, cx: &App) -> bool {
        !typed_secret(&self.code, cx).as_str().is_empty()
    }

    fn unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The key in the credential store may be opening the Vault just now.
        let is_busy = matches!(self.vault.read(cx).phase(), VaultPhase::Busy);
        if self.unlocking.is_some() || is_busy {
            return;
        }
        let Some(code) = RecoveryCode::parse(typed_secret(&self.code, cx).as_str()) else {
            self.problem = Some("This is not a complete recovery code.".to_owned());
            return cx.notify();
        };
        self.problem = None;
        self.code
            .update(cx, |code, cx| code.set_value("", window, cx));
        // The button may have it.
        self.focus(window, cx);
        let unlocked = self
            .vault
            .update(cx, |vault, cx| vault.unlock_with_recovery_code(code, cx));
        self.unlocking = Some(cx.spawn(async move |form, cx| {
            let result = unlocked.await;
            // Fails when the Vault is open.
            let _ = form.update(cx, |form, cx| {
                form.unlocking = None;
                form.problem = result.err().map(|error| match error {
                    VaultError::WrongSecret => {
                        "This is not the recovery code of this vault.".to_owned()
                    }
                    _ => explain(error),
                });
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for RecoveryCodeForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_busy = self.unlocking.is_some();
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(
                Input::new(&self.code)
                    .aria_label("Recovery code")
                    .readonly(is_busy),
            )
            .child(
                Button::new("unlock")
                    .primary()
                    .label("Unlock")
                    .disabled(is_busy)
                    .on_click(cx.listener(|form, _, window, cx| form.unlock(window, cx))),
            )
            .children(self.problem.clone().map(problem))
            .when(is_busy, |form| form.child(progress("Unlocking…")))
    }
}
