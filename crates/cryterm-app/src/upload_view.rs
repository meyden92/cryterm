use cryterm_sync::{Connection, SignInFor, SyncError, start_over};
use cryterm_sync_protocol::ErrorCode;
use cryterm_ui::tokens;
use cryterm_vault::{JoinSync, RecoveryCode, VaultError};
use gpui_kit::{
    App, Context, Entity, EventEmitter, IntoElement, Render, Subscription, Task, Window, div,
    prelude::*,
};

use crate::{
    VaultPhase, VaultState,
    recovery_code_view::{Confirmed, RecoveryCodeView},
    runtime,
    sign_in_view::{SignInEnded, SignInView},
    sync_texts::{unlock_secret, why_not_signed_in},
    vault_form::progress,
    vault_state::explain,
};

const CODE_HINT: &str = "It opens the vault when you cannot sign in, and brings it to a new \
     device when you have no other one left. CryTerm shows it only now. If you lose it and all \
     your devices, nobody can open the vault.";

/// From here on the sync goes on by itself, or what has kept the Vault from it.
pub(crate) struct UploadEnded(pub Result<(), String>);

/// Gives the open Vault, or a new one if there is none, the key for a sync that begins
/// with it. Until the user has written the Recovery Code down, nothing has changed.
pub(crate) struct UploadView {
    vault: Entity<VaultState>,
    /// `None` if the open Vault is synced already. What it has must not outlive its
    /// locking here.
    new_device: Option<JoinSync>,
    /// Whether there is another one on the Sync Server, which has to go before.
    replaces: bool,
    code: RecoveryCode,
    step: Step,
}

enum Step {
    WritingDown {
        view: Entity<RecoveryCodeView>,
        _confirmed: Subscription,
    },
    Deleting {
        _deleting: Task<()>,
    },
    /// Because the last time was too long ago to delete a Vault.
    SigningIn {
        view: Entity<SignInView>,
        _ended: Subscription,
    },
    Saving,
}

impl UploadView {
    pub fn new(
        vault: Entity<VaultState>,
        new_device: Option<JoinSync>,
        replaces: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let code = RecoveryCode::random();
        let view = cx.new(|cx| RecoveryCodeView::new(code.clone(), CODE_HINT, window, cx));
        let confirmed = cx.subscribe(&view, |upload, _, _: &Confirmed, cx| {
            match upload.replaces {
                true => upload.delete_former(cx),
                false => upload.save(cx),
            }
        });
        Self {
            vault,
            new_device,
            replaces,
            code,
            step: Step::WritingDown {
                view,
                _confirmed: confirmed,
            },
        }
    }

    /// Whether it shows the Recovery Code, which has a title of its own.
    pub fn shows_code(&self) -> bool {
        matches!(self.step, Step::WritingDown { .. })
    }

    /// Whether nothing has changed yet.
    pub fn can_be_cancelled(&self) -> bool {
        matches!(self.step, Step::WritingDown { .. } | Step::SigningIn { .. })
    }

    /// Gives the first field the keyboard.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Step::WritingDown { view, .. } = &self.step {
            view.update(cx, |view, cx| view.focus(window, cx));
        }
    }

    fn show(&mut self, step: Step, cx: &mut Context<Self>) {
        self.step = step;
        cx.notify();
    }

    fn fail(&mut self, problem: impl Into<String>, cx: &mut Context<Self>) {
        cx.emit(UploadEnded(Err(problem.into())));
    }

    /// `None` if the Vault has been locked.
    fn device(&self, cx: &App) -> Option<JoinSync> {
        let known = || self.vault.read(cx).join_again();
        self.new_device.clone().or_else(known)
    }

    fn delete_former(&mut self, cx: &mut Context<Self>) {
        let Some(device) = self.device(cx) else {
            return self.fail("Nothing was deleted, because the vault was locked.", cx);
        };
        let id = device.keys.id;
        let server = device.server.clone();
        let deleted = runtime::spawn(async move {
            start_over(&Connection::new(device.server, device.token)?).await
        });
        let deleting = cx.spawn(async move |upload, cx| {
            let result = deleted.await;
            // Fails when the view is gone.
            let _ = upload.update(cx, |upload, cx| match result {
                Ok(()) => upload.save(cx),
                Err(SyncError::Refused(ErrorCode::SignInTooOld)) => {
                    let device = SignInFor::Unlocking { id };
                    upload.sign_in(cx.new(|cx| SignInView::new(server, device, cx)), cx);
                }
                Err(error) => upload.fail(why_not_signed_in(error), cx),
            });
        });
        let step = Step::Deleting {
            _deleting: deleting,
        };
        self.show(step, cx);
    }

    fn sign_in(&mut self, view: Entity<SignInView>, cx: &mut Context<Self>) {
        let ended = cx.subscribe(&view, |upload, _, ended: &SignInEnded, cx| {
            // Only that it has worked counts here.
            match unlock_secret(ended.0.clone()) {
                Ok(_) => upload.delete_former(cx),
                Err(problem) => upload.fail(problem, cx),
            }
        });
        let step = Step::SigningIn {
            view,
            _ended: ended,
        };
        self.show(step, cx);
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        self.show(Step::Saving, cx);
        let device = self.device(cx);
        let code = self.code.clone();
        let saved = self.vault.update(cx, |vault, cx| match device {
            Some(device) if matches!(vault.phase(), VaultPhase::Missing) => {
                vault.create_synced(device, code, cx)
            }
            // Fails if it has been locked.
            Some(device) => vault.enable_sync(device, code, cx),
            None => Task::ready(Err(VaultError::Missing)),
        });
        cx.spawn(async move |upload, cx| {
            let result = saved.await.map_err(|error| match error {
                VaultError::Missing => "The vault was locked meanwhile. Try it again.".to_owned(),
                error => explain(error),
            });
            // Fails when the window shows the new Vault.
            let _ = upload.update(cx, |_, cx| cx.emit(UploadEnded(result)));
        })
        .detach();
    }
}

impl EventEmitter<UploadEnded> for UploadView {}

impl Render for UploadView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let view = div().flex().flex_col().gap(tokens::SPACE_M);
        match &self.step {
            Step::WritingDown { view: code, .. } => view.child(code.clone()),
            Step::Deleting { .. } => view.child(progress("Deleting the vault on the server…")),
            Step::SigningIn { view: sign_in, .. } => view
                .child("Sign in once more, so that nobody else can delete your vault.")
                .child(sign_in.clone()),
            Step::Saving => view.child(progress("Turning the sync on…")),
        }
    }
}
