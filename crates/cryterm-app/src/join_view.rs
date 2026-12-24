use cryterm_sync::{Connection, EndOfApproval, JoinQuestion, Stopped, join, recover};
use cryterm_ui::tokens;
use cryterm_vault::{JoinSync, JoinedKey, RecoveryCode};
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
    deletion_form::{DeletionConfirmed, DeletionForm},
    recovery_code_form::RecoveryCodeForm,
    runtime,
    sync_texts::{why_not_signed_in, why_stopped},
    upload_view::{UploadEnded, UploadView},
    vault_form::{hint, problem, progress},
    vault_state::explain,
};

/// This device has the key of the Vault, and the sync goes on.
pub(crate) struct Joined;

/// The ways to the Vault that the user has on the server already, or past it. Whatever
/// happens on the way there, what is on this device stays as it is.
pub(crate) struct JoinView {
    vault: Entity<VaultState>,
    /// `None` if the open Vault is synced already. What it has must not outlive its
    /// locking here.
    new_device: Option<JoinSync>,
    /// Why this device has no access.
    reason: Stopped,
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
    Recovering(Entity<RecoveryCodeForm>),
    /// Until the user has confirmed that the Vault on the server goes.
    StartingOver {
        form: Entity<DeletionForm>,
        _confirmed: Subscription,
    },
    Uploading {
        view: Entity<UploadView>,
        _ended: Subscription,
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
                if *event != VaultEvent::Locked {
                    return;
                }
                match view.step {
                    Step::Waiting(_) | Step::Comparing { .. } | Step::Confirmed { .. } => {
                        view.fail(why_not_approved(EndOfApproval::Locked), cx);
                    }
                    Step::Recovering(_) | Step::StartingOver { .. } => {
                        view.show(Step::Choosing, cx);
                    }
                    Step::Choosing | Step::Uploading { .. } | Step::Saving => {}
                }
            }),
            vault,
            new_device,
            reason: Stopped::NeedsApproval { is_other: false },
            step: Step::Choosing,
            problem: None,
        }
    }

    /// For an open Vault that has been synced already.
    pub fn set_reason(&mut self, reason: Stopped) {
        self.reason = reason;
    }

    /// Whether it shows a Recovery Code, which has a title of its own.
    pub fn shows_code(&self, cx: &App) -> bool {
        matches!(&self.step, Step::Uploading { view, .. } if view.read(cx).shows_code())
    }

    fn can_be_cancelled(&self, cx: &App) -> bool {
        match &self.step {
            Step::Choosing | Step::Saving => false,
            Step::Uploading { view, .. } => view.read(cx).can_be_cancelled(),
            _ => true,
        }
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

    fn ask_for_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        let submit = move |code, cx: &mut App| {
            // Fails when the view is gone.
            let recovering = view.update(cx, |view, cx| view.recover(code, cx));
            recovering.ok().flatten()
        };
        let labels = ["Get the vault", "Checking the recovery code…"];
        let form = cx.new(|cx| RecoveryCodeForm::new(labels, submit, window, cx));
        form.update(cx, |form, cx| form.focus(window, cx));
        self.show(Step::Recovering(form), cx);
    }

    fn recover(
        &self,
        code: RecoveryCode,
        cx: &mut Context<Self>,
    ) -> Option<Task<Result<(), String>>> {
        let device = self.device(cx)?;
        let recovered = runtime::spawn(async move {
            recover(&Connection::new(device.server, device.token)?, &code).await
        });
        Some(cx.spawn(async move |view, cx| {
            let key = recovered.await.map_err(why_not_signed_in)?;
            // Fails when the view is gone.
            let _ = view.update(cx, |view, cx| view.save(key, cx));
            Ok(())
        }))
    }

    fn ask_to_start_over(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let label = match self.has_vault(cx) {
            true => "Replace the vault on the server",
            false => "Start over",
        };
        let form = cx.new(|cx| DeletionForm::new(label, window, cx));
        form.update(cx, |form, cx| form.focus(window, cx));
        let confirmed = cx.subscribe_in(
            &form,
            window,
            |view, _, _: &DeletionConfirmed, window, cx| view.upload(true, window, cx),
        );
        let step = Step::StartingOver {
            form,
            _confirmed: confirmed,
        };
        self.show(step, cx);
    }

    /// Whether what is on this device can take the place of the Vault on the server.
    fn has_vault(&self, cx: &App) -> bool {
        self.vault.read(cx).contents().is_some()
    }

    /// Puts what is on this device on the server, or a new Vault if there is none. Unless
    /// it `replaces` the one there, there must be none.
    fn upload(&mut self, replaces: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (vault, new_device) = (self.vault.clone(), self.new_device.clone());
        let view = cx.new(|cx| UploadView::new(vault, new_device, replaces, window, cx));
        view.update(cx, |view, cx| view.focus(window, cx));
        let ended = cx.subscribe(&view, |view, _, ended: &UploadEnded, cx| match &ended.0 {
            Ok(()) => cx.emit(Joined),
            Err(problem) => view.fail(problem, cx),
        });
        let step = Step::Uploading {
            view,
            _ended: ended,
        };
        self.show(step, cx);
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
                let text = match self.new_device {
                    Some(_) => {
                        "There is a vault of yours on this server already. Another device of \
                         yours has to approve this one before both have the same."
                    }
                    None => why_stopped(self.reason),
                };
                let upload = Button::new("upload-vault")
                    .primary()
                    .label("Upload this vault")
                    .on_click(cx.listener(|view, _, window, cx| view.upload(false, window, cx)));
                let ask = Button::new("ask-another-device")
                    .primary()
                    .label("Approve on another device")
                    .on_click(cx.listener(|view, _, _, cx| view.ask_another_device(cx)));
                let use_code = Button::new("use-recovery-code")
                    .label("Use the recovery code")
                    .on_click(cx.listener(|view, _, window, cx| view.ask_for_code(window, cx)));
                let start_over = Button::new("have-neither")
                    .label("I have neither")
                    .on_click(
                        cx.listener(|view, _, window, cx| view.ask_to_start_over(window, cx)),
                    );
                view.child(
                    div()
                        .id("join-sync")
                        .test_support()
                        .role(Role::Status)
                        .aria_label(text)
                        .child(text),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(tokens::SPACE_M)
                        .map(|choices| match self.reason {
                            Stopped::VaultDeleted => choices.child(upload),
                            _ => choices.child(ask).child(use_code).child(start_over),
                        }),
                )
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
            Step::Recovering(form) => view.child(form.clone()).child(hint(
                "The app showed it when the sync was turned on. It stays valid.",
            )),
            Step::StartingOver { form, .. } => view
                .child(match self.has_vault(cx) {
                    true => {
                        "The vault on the server is deleted for good, and the one on this device \
                         takes its place. Your other devices keep what they have, but stop \
                         syncing until you approve them."
                    }
                    false => {
                        "Without another device and the recovery code, nobody can open the vault \
                         on the server. It is deleted for good, and you begin with an empty one. \
                         Your other devices keep what they have, but stop syncing until you \
                         approve them."
                    }
                })
                .child(form.clone()),
            Step::Uploading { view: upload, .. } => view.child(upload.clone()),
            Step::Saving => view.child(progress("Turning the sync on…")),
        };
        let cancel = self.can_be_cancelled(cx).then(|| {
            let cancel = Button::new("cancel-joining")
                .label("Cancel")
                .on_click(cx.listener(|view, _, _, cx| view.show(Step::Choosing, cx)));
            div().flex().child(cancel)
        });
        view.children(cancel)
            .children(self.problem.clone().map(problem))
    }
}
