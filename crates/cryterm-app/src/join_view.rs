use cryterm_sync::{EndOfApproval, JoinQuestion, Stopped, join};
use cryterm_ui::tokens;
use cryterm_vault::{JoinSync, JoinedKey};
use gpui_kit::{
    App, Context, Entity, EventEmitter, IntoElement, Render, Role, Subscription, Task,
    TestSupportExt, Window,
    component::button::{Button, ButtonVariants},
    div,
    prelude::*,
};
use tokio::sync::oneshot;

use crate::{
    VaultEvent, VaultState,
    approval_texts::{comparison, why_not_approved},
    runtime,
    sync_texts::why_stopped,
    vault_form::{hint, problem, progress},
    vault_state::explain,
};

/// This device has the key of the Vault, and the sync goes on.
pub(crate) struct Joined;

/// The ways to the Vault that the user has on the server already. Whatever happens on
/// the way there, what is on this device stays as it is.
pub(crate) struct JoinView {
    vault: Entity<VaultState>,
    /// `None` if the open Vault is synced already. What it has must not outlive its
    /// locking here.
    new_device: Option<JoinSync>,
    step: Step,
    problem: Option<String>,
    _vault_events: Subscription,
}

enum Step {
    /// A new Device Approval only begins when the user asks for it.
    Choosing,
    /// Until another device answers.
    Waiting(Task<()>),
    Comparing {
        question: JoinQuestion,
        answer: oneshot::Sender<bool>,
        _joining: Task<()>,
    },
    /// Until the user confirms on the other device as well.
    Confirmed {
        _joining: Task<()>,
    },
    Saving,
}

impl JoinView {
    pub fn new(
        vault: Entity<VaultState>,
        new_device: Option<JoinSync>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            _vault_events: cx.subscribe(&vault, |view, _, event, cx| {
                if *event == VaultEvent::Locked && view.is_under_way() {
                    view.fail(why_not_approved(EndOfApproval::Locked), cx);
                }
            }),
            vault,
            new_device,
            step: Step::Choosing,
            problem: None,
        }
    }

    fn is_under_way(&self) -> bool {
        !matches!(self.step, Step::Choosing | Step::Saving)
    }

    /// Whether whoever shows this may offer to go back.
    pub fn can_be_left(&self) -> bool {
        matches!(self.step, Step::Choosing)
    }

    fn show(&mut self, step: Step, cx: &mut Context<Self>) {
        self.step = step;
        self.problem = None;
        cx.notify();
    }

    fn fail(&mut self, problem: impl Into<String>, cx: &mut Context<Self>) {
        self.show(Step::Choosing, cx);
        self.problem = Some(problem.into());
    }

    fn device(&self, cx: &App) -> Option<JoinSync> {
        let known = || self.vault.read(cx).join_again();
        self.new_device.clone().or_else(known)
    }

    fn ask_another_device(&mut self, cx: &mut Context<Self>) {
        // There is always one while this is shown.
        let Some(device) = self.device(cx) else {
            return;
        };
        let (question, asked) = oneshot::channel();
        let (answer, answered) = oneshot::channel();
        let joined = runtime::spawn(join(device, question, answered));
        let joining = cx.spawn(async move |view, cx| {
            if let Ok(question) = asked.await {
                // Fails when the view is gone.
                let _ = view.update(cx, |view, cx| view.compare(question, answer, cx));
            }
            let result = joined.await;
            let _ = view.update(cx, |view, cx| match result {
                Ok(key) => view.save(key, cx),
                Err(reason) => view.fail(why_not_approved(reason), cx),
            });
        });
        self.show(Step::Waiting(joining), cx);
    }

    fn compare(
        &mut self,
        question: JoinQuestion,
        answer: oneshot::Sender<bool>,
        cx: &mut Context<Self>,
    ) {
        if let Step::Waiting(joining) = std::mem::replace(&mut self.step, Step::Choosing) {
            let step = Step::Comparing {
                question,
                answer,
                _joining: joining,
            };
            self.show(step, cx);
        }
    }

    fn answer(&mut self, is_the_same: bool, cx: &mut Context<Self>) {
        let step = std::mem::replace(&mut self.step, Step::Choosing);
        if let Step::Comparing {
            answer, _joining, ..
        } = step
        {
            // Fails when the approval has just ended.
            let _ = answer.send(is_the_same);
            self.show(Step::Confirmed { _joining }, cx);
        }
    }

    fn save(&mut self, key: JoinedKey, cx: &mut Context<Self>) {
        let Some(device) = self.device(cx) else {
            return;
        };
        self.show(Step::Saving, cx);
        let saved = self
            .vault
            .update(cx, |vault, cx| vault.join_sync(device, key, cx));
        cx.spawn(async move |view, cx| {
            let result = saved.await;
            // Fails when the window shows the new Vault.
            let _ = view.update(cx, |view, cx| match result {
                Ok(()) => cx.emit(Joined),
                Err(error) => view.fail(explain(error), cx),
            });
        })
        .detach();
    }
}

impl EventEmitter<Joined> for JoinView {}

impl Render for JoinView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = div().flex().flex_col().gap(tokens::SPACE_M);
        let view = match &self.step {
            Step::Choosing => {
                let text = why_stopped(Stopped::NeedsApproval);
                let ask = Button::new("ask-another-device")
                    .primary()
                    .label("Approve on another device")
                    .on_click(cx.listener(|view, _, _, cx| view.ask_another_device(cx)));
                view.child(
                    div()
                        .id("join-sync")
                        .test_support()
                        .role(Role::Status)
                        .aria_label(text)
                        .child(text),
                )
                .child(div().flex().child(ask))
            }
            Step::Waiting(_) => view.child(progress("Waiting for another device…")).child(hint(
                "Open CryTerm on a device that has your vault already, and unlock it there. Then \
                 choose “Compare…” in the notice about the new device.",
            )),
            Step::Comparing { question, .. } => {
                let is_other = self.new_device.is_none()
                    && self.vault.read(cx).last_open() != Some(question.vault);
                let answer = |is_the_same| {
                    cx.listener(move |view: &mut Self, _: &_, _, cx| view.answer(is_the_same, cx))
                };
                let other = hint(
                    "There is another vault on the server than the one that this device was \
                     synced with. If you go on, both become one.",
                );
                view.when(is_other, |view| {
                    view.child(div().id("another-vault").test_support().child(other))
                })
                .child(comparison(question.number, answer(true), answer(false)))
            }
            Step::Confirmed { .. } => view.child(progress("Confirm the number on the other device…")),
            Step::Saving => view.child(progress("Turning the sync on…")),
        };
        let cancel = self.is_under_way().then(|| {
            let cancel = Button::new("cancel-joining")
                .label("Cancel")
                .on_click(cx.listener(|view, _, _, cx| view.show(Step::Choosing, cx)));
            div().flex().child(cancel)
        });
        view.children(cancel)
            .children(self.problem.clone().map(problem))
    }
}
