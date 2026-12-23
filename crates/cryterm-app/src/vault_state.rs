use std::{
    future,
    path::{Path, PathBuf},
};

use cryterm_vault::{
    Contents, KdfCost, KeyId, Password, RecoveryCode, SecretText, Vault, VaultError, VaultStatus,
    status,
};
use gpui_kit::{Context, EventEmitter, Task, prelude::*};
use tokio::sync::{mpsc, oneshot};

/// Something to do with the Vault away from the user interface. What it returns
/// tells the state about the result.
type Job = Box<dyn FnOnce(&mut Option<Vault>) -> Finish + Send>;
type Finish = Box<dyn FnOnce(&mut VaultState, &mut Context<VaultState>) + Send>;

pub enum VaultPhase {
    /// There is no Vault yet.
    Missing,
    /// The error tells why it has not opened, or that it cannot be opened.
    Locked(Option<VaultError>),
    /// The Vault is being looked for, created or unlocked.
    Busy,
    /// With what the file contains.
    Open(Contents),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VaultEvent {
    Opened,
    Locked,
    Changed,
    /// A change could not be written, so the contents have stayed the same.
    ChangeFailed(VaultError),
}

/// The Vault of the app and the only access to it.
///
/// Whatever blocks runs in the background, one after the other in the order of
/// the calls. It goes on when its task is dropped.
pub struct VaultState {
    dir: PathBuf,
    phase: VaultPhase,
    jobs: mpsc::UnboundedSender<Job>,
}

impl VaultState {
    /// Finds out whether there is a Vault in this folder.
    pub fn new(dir: PathBuf, cx: &mut Context<Self>) -> Self {
        let (jobs, mut waiting) = mpsc::unbounded_channel::<Job>();
        cx.spawn(async move |state, cx| {
            let mut vault = None;
            while let Some(job) = waiting.recv().await {
                let done = cx.background_spawn(async move {
                    let finish = job(&mut vault);
                    (vault, finish)
                });
                let finish;
                (vault, finish) = done.await;
                // The state may be gone, but the jobs it has accepted still count.
                let _ = state.update(cx, finish);
            }
        })
        .detach();
        let state = Self {
            dir: dir.clone(),
            phase: VaultPhase::Busy,
            jobs,
        };
        state
            .enqueue(move |_| closed_phase(&dir), Self::set_phase, cx)
            .detach();
        state
    }

    pub fn phase(&self) -> &VaultPhase {
        &self.phase
    }

    /// What the file contains, while the Vault is open.
    pub fn contents(&self) -> Option<&Contents> {
        match &self.phase {
            VaultPhase::Open(contents) => Some(contents),
            _ => None,
        }
    }

    /// Creates the Vault and leaves it open.
    pub fn create(
        &mut self,
        password: Password,
        cx: &mut Context<Self>,
    ) -> Task<Result<RecoveryCode, VaultError>> {
        self.set_phase(VaultPhase::Busy, cx);
        let dir = self.dir.clone();
        self.enqueue(
            move |vault| match Vault::create(&dir, &password, KdfCost::calibrate()) {
                Ok((created, recovery_code)) => {
                    let contents = created.contents().clone();
                    *vault = Some(created);
                    (VaultPhase::Open(contents), Ok(recovery_code))
                }
                // Another CryTerm may have created one.
                Err(error) => (closed_phase(&dir), Err(error)),
            },
            |state, (phase, result), cx| {
                state.set_phase(phase, cx);
                if result.is_ok() {
                    cx.emit(VaultEvent::Opened);
                }
                result
            },
            cx,
        )
    }

    pub fn unlock(
        &mut self,
        password: Password,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.set_phase(VaultPhase::Busy, cx);
        let dir = self.dir.clone();
        self.enqueue(
            move |vault| {
                let opened = vault.insert(Vault::unlock(&dir, &password)?);
                Ok(opened.contents().clone())
            },
            |state, result, cx| match result {
                Ok(contents) => {
                    state.set_phase(VaultPhase::Open(contents), cx);
                    cx.emit(VaultEvent::Opened);
                    Ok(())
                }
                Err(error) => {
                    state.set_phase(VaultPhase::Locked(Some(error)), cx);
                    Err(error)
                }
            },
            cx,
        )
    }

    /// Forgets the contents at once, and the key as soon as the changes made
    /// before are written. Does nothing unless the Vault is open.
    pub fn lock(&mut self, cx: &mut Context<Self>) {
        if self.contents().is_none() {
            return;
        }
        self.set_phase(VaultPhase::Locked(None), cx);
        cx.emit(VaultEvent::Locked);
        self.enqueue(|vault| *vault = None, |_, (), _| (), cx)
            .detach();
    }

    /// Changes the contents and writes them. `Missing` unless the Vault is open.
    pub fn change(
        &mut self,
        change: impl FnOnce(&mut Contents) + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        if self.contents().is_none() {
            return Task::ready(Err(VaultError::Missing));
        }
        self.enqueue(
            |vault| {
                let vault = vault.as_mut().ok_or(VaultError::Missing)?;
                vault.change(change)?;
                Ok(vault.contents().clone())
            },
            |state, result, cx| match result {
                Ok(contents) => {
                    // It may have been locked since the call.
                    if state.contents().is_some() {
                        state.set_phase(VaultPhase::Open(contents), cx);
                        cx.emit(VaultEvent::Changed);
                    }
                    Ok(())
                }
                Err(error) => {
                    cx.emit(VaultEvent::ChangeFailed(error));
                    Err(error)
                }
            },
            cx,
        )
    }

    /// `Missing` if there is no such key, or if the Vault is not open.
    pub fn private_key(
        &self,
        id: KeyId,
        cx: &mut Context<Self>,
    ) -> Task<Result<SecretText, VaultError>> {
        if self.contents().is_none() {
            return Task::ready(Err(VaultError::Missing));
        }
        self.enqueue(
            move |vault| {
                let vault = vault.as_ref().ok_or(VaultError::Missing)?;
                vault.private_key(id)
            },
            |_, result, _| result,
            cx,
        )
    }

    fn set_phase(&mut self, phase: VaultPhase, cx: &mut Context<Self>) {
        self.phase = phase;
        cx.notify();
    }

    /// Runs `job` in the background and passes its result to `finish`.
    fn enqueue<T: Send + 'static, R: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Option<Vault>) -> T + Send + 'static,
        finish: impl FnOnce(&mut Self, T, &mut Context<Self>) -> R + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<R> {
        let (answer, answered) = oneshot::channel();
        let job: Job = Box::new(move |vault| {
            let result = job(vault);
            Box::new(move |state, cx| {
                // Nobody has to wait for the answer.
                let _ = answer.send(finish(state, result, cx));
            })
        });
        // The receiver exists for as long as this state.
        let _ = self.jobs.send(job);
        cx.foreground_executor().spawn(async move {
            match answered.await {
                Ok(result) => result,
                // The state is gone, and with it the window.
                Err(_) => future::pending().await,
            }
        })
    }
}

impl EventEmitter<VaultEvent> for VaultState {}

/// How things stand before anybody has entered a password.
fn closed_phase(dir: &Path) -> VaultPhase {
    match status(dir) {
        Ok(VaultStatus::Missing) => VaultPhase::Missing,
        Ok(VaultStatus::Present(_)) => VaultPhase::Locked(None),
        Err(error) => VaultPhase::Locked(Some(error)),
    }
}

/// Why the Vault does not open or a change was not written, in words for the user.
pub(crate) fn explain(error: VaultError) -> String {
    match error {
        VaultError::Missing => "The vault file is gone.".to_owned(),
        VaultError::InUse => {
            "The vault is already open in another CryTerm. Quit that one first.".to_owned()
        }
        VaultError::WrongSecret => "This is not the master password.".to_owned(),
        VaultError::Damaged => {
            "The vault file is damaged and cannot be opened. CryTerm leaves it as it is.".to_owned()
        }
        VaultError::NewerVersion => {
            "A newer version of CryTerm has written this vault. Update CryTerm to open it."
                .to_owned()
        }
        VaultError::WrongKind => {
            "The vault file is a backup. CryTerm leaves it as it is.".to_owned()
        }
        VaultError::Unreadable(reason) => format!("The vault cannot be read: {reason}."),
        VaultError::NotWritten(reason) => format!("The vault cannot be written: {reason}."),
    }
}
