use cryterm_sync::Stopped;
use cryterm_ui::tokens;
use gpui_kit::{
    Context, Entity, IntoElement, Render, Subscription, Task, Window, component::button::Button,
    div, prelude::*,
};

use crate::{
    SyncState, VaultEvent, VaultState,
    deletion_form::{DeletionConfirmed, DeletionForm},
    new_password_form::NewPasswordForm,
    sync_texts::why_not_signed_in,
    vault_form::{named_problem, progress},
};

/// Turns the sync off on this device, or deletes the Vault from the Sync Server.
pub(crate) struct LeaveSync {
    vault: Entity<VaultState>,
    sync: Entity<SyncState>,
    step: Step,
    problem: Option<&'static str>,
    _subscriptions: [Subscription; 2],
}

enum Step {
    Choosing,
    TurningOff(Entity<NewPasswordForm>),
    Confirming {
        form: Entity<DeletionForm>,
        _confirmed: Subscription,
    },
    Deleting(#[expect(dead_code, reason = "ends when it is dropped")] Task<()>),
}

impl LeaveSync {
    pub fn new(vault: Entity<VaultState>, sync: Entity<SyncState>, cx: &mut Context<Self>) -> Self {
        Self {
            _subscriptions: [
                cx.subscribe(&vault, |view, _, event, cx| {
                    if *event == VaultEvent::Locked {
                        view.show(Step::Choosing, cx);
                    }
                }),
                cx.observe(&vault, |view, vault, cx| {
                    let is_off = vault.read(cx).sync_server().is_none();
                    if is_off && !view.is_at_start() {
                        view.show(Step::Choosing, cx);
                    }
                }),
            ],
            vault,
            sync,
            step: Step::Choosing,
            problem: None,
        }
    }

    /// Whether the user has not begun anything here.
    pub fn is_at_start(&self) -> bool {
        matches!(self.step, Step::Choosing)
    }

    fn show(&mut self, step: Step, cx: &mut Context<Self>) {
        self.step = step;
        self.problem = None;
        cx.notify();
    }

    fn ask_for_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (vault, sync) = (self.vault.clone(), self.sync.clone());
        let form = cx.new(|cx| NewPasswordForm::for_synced_vault(vault, sync, window, cx));
        form.update(cx, |form, cx| form.focus(window, cx));
        self.show(Step::TurningOff(form), cx);
    }

    fn ask_to_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = cx.new(|cx| DeletionForm::new("Delete the vault from the server", window, cx));
        form.update(cx, |form, cx| form.focus(window, cx));
        let confirmed = cx.subscribe(&form, |view, _, _: &DeletionConfirmed, cx| view.delete(cx));
        let step = Step::Confirming {
            form,
            _confirmed: confirmed,
        };
        self.show(step, cx);
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        let deleted = self.sync.update(cx, SyncState::delete_from_server);
        let deleting = cx.spawn(async move |view, cx| {
            let result = deleted.await;
            // Fails when the view is gone.
            let _ = view.update(cx, |view, cx| {
                view.show(Step::Choosing, cx);
                view.problem = result.err().map(why_not_signed_in);
            });
        });
        self.show(Step::Deleting(deleting), cx);
    }
}

impl Render for LeaveSync {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = div().flex().flex_col().gap(tokens::SPACE_M);
        let view = match &self.step {
            Step::Choosing => {
                let turn_off = Button::new("turn-off-sync")
                    .label("Turn off sync…")
                    .on_click(cx.listener(|view, _, window, cx| view.ask_for_password(window, cx)));
                let delete = Button::new("delete-from-server")
                    .label("Delete vault from server…")
                    .on_click(cx.listener(|view, _, window, cx| view.ask_to_delete(window, cx)));
                // A lost device can make the Vault there look like one of a newer app.
                let can_delete =
                    matches!(self.sync.read(cx).stopped(), None | Some(Stopped::UpdateApp));
                view.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(tokens::SPACE_M)
                        .child(turn_off)
                        .children(can_delete.then_some(delete)),
                )
            }
            Step::TurningOff(form) => view
                .child(
                    "Only this device stops syncing, and it keeps the vault. For your other devices \
                     nothing changes. Choose a master password, which opens the vault here from \
                     then on. You also get a new recovery code.",
                )
                .children((!self.sync.read(cx).has_sent_all()).then(|| {
                    let text = "This device may not have sent everything yet. What stays unsent \
                                does not reach your other devices any more, such as that a device \
                                is lost or removed. You have to report that on one of them again.";
                    named_problem("not-all-sent", text)
                }))
                .child(form.clone()),
            Step::Confirming { form, .. } => view
                .child(
                    "The vault on the server is deleted for good. This device and your others keep \
                     theirs, but stop syncing, until you upload one again.",
                )
                .child(form.clone()),
            Step::Deleting(_) => view.child(progress("Deleting the vault on the server…")),
        };
        // Once the Vault is at it, it goes through.
        let can_be_cancelled = matches!(self.step, Step::TurningOff(_) | Step::Confirming { .. })
            && !self.vault.read(cx).is_setting_password();
        let cancel = can_be_cancelled.then(|| {
            let cancel = Button::new("cancel-leaving")
                .label("Cancel")
                .on_click(cx.listener(|view, _, _, cx| view.show(Step::Choosing, cx)));
            div().flex().child(cancel)
        });
        let problem = self
            .problem
            .map(|text| named_problem("leaving-problem", text));
        view.children(cancel).children(problem)
    }
}
