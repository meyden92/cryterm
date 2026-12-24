use cryterm_sync::{ApprovalQuestion, ApprovalRequest, EndOfApproval, approve};
use cryterm_ui::tokens;
use gpui_kit::{
    App, Context, DismissEvent, Entity, EventEmitter, IntoElement, Render, Role, Task,
    TestSupportExt, Window,
    component::{
        WindowExt,
        button::Button,
        dialog::{DialogEntrance, DialogId},
    },
    div,
    prelude::*,
};
use tokio::sync::oneshot;

use crate::{
    approval_texts::{comparison, why_not_approved},
    runtime,
    vault_form::{problem, progress},
    vault_state::VaultAccess,
};

/// Approves a new device from the one that has the Vault. Dropping it ends that on
/// both devices.
pub(crate) struct ApprovalDialog {
    step: Step,
}

enum Step {
    /// Until the new device answers.
    Connecting(Task<()>),
    Comparing {
        question: ApprovalQuestion,
        answer: oneshot::Sender<bool>,
        _approving: Task<()>,
    },
    Confirmed {
        device_name: String,
        _approving: Task<()>,
    },
    Approved {
        device_name: String,
    },
    Ended(EndOfApproval),
}

/// Opens the dialog, and takes the request over with that. Whoever opens it closes it
/// for its [`DismissEvent`].
pub(crate) fn open(
    vault: VaultAccess,
    request: ApprovalRequest,
    window: &mut Window,
    cx: &mut App,
) -> (DialogId, Entity<ApprovalDialog>) {
    let view = cx.new(|cx| ApprovalDialog::new(vault, request, cx));
    let shown = view.clone();
    let dialog = window.open_dialog(cx, move |dialog, _, _| {
        let shown = shown.clone();
        dialog
            .title("Approve a new device")
            // An animated exit would go on above the lock screen.
            .entrance(DialogEntrance::None)
            .close_button(false)
            // A click beside it would turn the new device down.
            .overlay_closable(false)
            .child(shown.clone())
            // Enter without a focused button confirms nothing.
            .on_ok(|_, _, _| false)
            .on_cancel(move |_, _, cx| {
                shown.update(cx, |_, cx| cx.emit(DismissEvent));
                false
            })
    });
    (dialog, view)
}

impl ApprovalDialog {
    fn new(vault: VaultAccess, request: ApprovalRequest, cx: &mut Context<Self>) -> Self {
        let (question, asked) = oneshot::channel();
        let (answer, answered) = oneshot::channel();
        let approved = runtime::spawn(approve(vault, request, question, answered));
        let approving = cx.spawn(async move |view, cx| {
            if let Ok(question) = asked.await {
                // Fails when the view is gone.
                let _ = view.update(cx, |view, cx| view.compare(question, answer, cx));
            }
            let result = approved.await;
            let _ = view.update(cx, |view, cx| view.finish(result, cx));
        });
        Self {
            step: Step::Connecting(approving),
        }
    }

    /// Whether the new device still waits for this one.
    pub fn is_under_way(&self) -> bool {
        !matches!(self.step, Step::Approved { .. } | Step::Ended(_))
    }

    fn compare(
        &mut self,
        question: ApprovalQuestion,
        answer: oneshot::Sender<bool>,
        cx: &mut Context<Self>,
    ) {
        let ended = Step::Ended(EndOfApproval::Declined);
        if let Step::Connecting(approving) = std::mem::replace(&mut self.step, ended) {
            self.step = Step::Comparing {
                question,
                answer,
                _approving: approving,
            };
            cx.notify();
        }
    }

    fn answer(&mut self, is_the_same: bool, cx: &mut Context<Self>) {
        let ended = Step::Ended(EndOfApproval::Declined);
        if let Step::Comparing {
            question,
            answer,
            _approving,
        } = std::mem::replace(&mut self.step, ended)
        {
            // Fails when the approval has just ended.
            let _ = answer.send(is_the_same);
            self.step = Step::Confirmed {
                device_name: question.device_name,
                _approving,
            };
            cx.notify();
        }
    }

    fn finish(&mut self, result: Result<(), EndOfApproval>, cx: &mut Context<Self>) {
        let step = std::mem::replace(&mut self.step, Step::Ended(EndOfApproval::Declined));
        self.step = match (result, step) {
            (Ok(()), Step::Confirmed { device_name, .. }) => Step::Approved { device_name },
            (Err(reason), _) => Step::Ended(reason),
            // Nobody else confirms.
            (Ok(()), step) => step,
        };
        cx.notify();
    }
}

impl EventEmitter<DismissEvent> for ApprovalDialog {}

impl Render for ApprovalDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = |id: &'static str, text: String| {
            div()
                .id(id)
                .test_support()
                .role(Role::Status)
                .aria_label(text.clone())
                .child(text)
        };
        let view = div().flex().flex_col().gap(tokens::SPACE_M);
        let view = match &self.step {
            Step::Connecting(_) => view.child(progress("Waiting for the new device…")),
            Step::Comparing { question, .. } => {
                let name = &question.device_name;
                let answer = |is_the_same| {
                    cx.listener(move |view: &mut Self, _: &_, _, cx| view.answer(is_the_same, cx))
                };
                view.child(text(
                    "new-device",
                    format!("“{name}” wants your vault, with all hosts, passwords and keys in it."),
                ))
                .child(comparison(question.number, answer(true), answer(false)))
            }
            Step::Confirmed { .. } => view.child(progress("Approving the new device…")),
            Step::Approved { device_name } => view.child(text(
                "device-approved",
                format!(
                    "“{device_name}” is approved. It gets your vault once you have confirmed the \
                     number there as well."
                ),
            )),
            Step::Ended(reason) => view.child(problem(why_not_approved(*reason))),
        };
        let close = Button::new("close-approval")
            .label(match self.is_under_way() {
                true => "Cancel",
                false => "Close",
            })
            .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent)));
        view.child(div().flex().justify_end().child(close))
    }
}
