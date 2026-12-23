use cryterm_ui::tokens;
use gpui_kit::{
    Context, Entity, IntoElement, Render, Subscription, Window,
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
    vault_form::{problem, progress},
    vault_state::explain,
};

/// What the user has to type before the Vault is deleted.
const CONFIRMATION: &str = "delete";

/// Deletes the Vault, after which the setup begins.
pub(crate) struct StartOverForm {
    vault: Entity<VaultState>,
    typed: Entity<InputState>,
    /// Before that, a problem of the Vault is not about deleting it.
    has_tried: bool,
    _subscriptions: [Subscription; 2],
}

impl StartOverForm {
    pub fn new(vault: Entity<VaultState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let typed = cx.new(|cx| InputState::new(window, cx));
        Self {
            _subscriptions: [
                cx.observe(&vault, |_, _, cx| cx.notify()),
                cx.subscribe(&typed, |form, _, event, cx| match event {
                    InputEvent::PressEnter { .. } => form.start_over(cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                }),
            ],
            vault,
            typed,
            has_tried: false,
        }
    }

    /// Gives the field the keyboard.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.typed.update(cx, |typed, cx| typed.focus(window, cx));
    }

    fn start_over(&mut self, cx: &mut Context<Self>) {
        if !self.can_start_over(cx) {
            return;
        }
        self.has_tried = true;
        self.vault
            .update(cx, |vault, cx| vault.start_over(cx))
            .detach();
    }

    fn can_start_over(&self, cx: &Context<Self>) -> bool {
        self.typed.read(cx).value() == CONFIRMATION && !self.is_busy(cx)
    }

    fn is_busy(&self, cx: &Context<Self>) -> bool {
        matches!(self.vault.read(cx).phase(), VaultPhase::Busy)
    }
}

impl Render for StartOverForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let error = match self.vault.read(cx).phase() {
            VaultPhase::Locked(error) if self.has_tried => *error,
            _ => None,
        };
        let label = format!("Type “{CONFIRMATION}” to confirm");
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(label.clone())
            .child(
                Input::new(&self.typed)
                    .aria_label(label)
                    .readonly(self.is_busy(cx)),
            )
            .child(
                Button::new("delete-vault")
                    .danger()
                    .label("Delete the vault")
                    .disabled(!self.can_start_over(cx))
                    .on_click(cx.listener(|form, _, _, cx| form.start_over(cx))),
            )
            .children(error.map(|error| problem(explain(error))))
            .when(self.is_busy(cx), |form| {
                form.child(progress("Deleting the vault…"))
            })
    }
}
