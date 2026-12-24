use cryterm_ui::tokens;
use gpui_kit::{Context, Entity, IntoElement, Render, Subscription, Window, div, prelude::*};

use crate::{
    VaultPhase, VaultState,
    deletion_form::{DeletionConfirmed, DeletionForm},
    vault_form::{problem, progress},
    vault_state::explain,
};

/// Deletes the Vault, after which the setup begins.
pub(crate) struct StartOverForm {
    vault: Entity<VaultState>,
    form: Entity<DeletionForm>,
    /// Before that, a problem of the Vault is not about deleting it.
    has_tried: bool,
    _subscriptions: [Subscription; 2],
}

impl StartOverForm {
    pub fn new(vault: Entity<VaultState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let form = cx.new(|cx| DeletionForm::new("Delete the vault", window, cx));
        Self {
            _subscriptions: [
                cx.observe(&vault, |start_over, vault, cx| {
                    let is_busy = matches!(vault.read(cx).phase(), VaultPhase::Busy);
                    start_over
                        .form
                        .update(cx, |form, cx| form.set_busy(is_busy, cx));
                    cx.notify();
                }),
                cx.subscribe(&form, |form, _, _: &DeletionConfirmed, cx| {
                    form.has_tried = true;
                    form.vault
                        .update(cx, |vault, cx| vault.start_over(cx))
                        .detach();
                }),
            ],
            vault,
            form,
            has_tried: false,
        }
    }

    /// Gives the field the keyboard.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.form.update(cx, |form, cx| form.focus(window, cx));
    }
}

impl Render for StartOverForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let phase = self.vault.read(cx).phase();
        let error = match phase {
            VaultPhase::Locked(error) if self.has_tried => *error,
            _ => None,
        };
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(self.form.clone())
            .children(error.map(|error| problem(explain(error))))
            .when(matches!(phase, VaultPhase::Busy), |form| {
                form.child(progress("Deleting the vault…"))
            })
    }
}
