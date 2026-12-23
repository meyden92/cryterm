use std::{
    future, mem,
    path::{Path, PathBuf},
    time::SystemTime,
};

use cryterm_ssh::{PrivateKey, private_key_text};
use cryterm_vault::{
    Contents, KdfCost, KeyId, Password, RecoveryCode, SecretText, SshKey, Vault, VaultError,
    VaultStatus, status,
};
use gpui_kit::{Context, EventEmitter, Task};
use tokio::sync::{mpsc, oneshot};

use crate::background::BackgroundQueue;

/// Tells the state about the result of a job.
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
    /// Until the window takes it to show it.
    new_recovery_code: Option<RecoveryCode>,
    jobs: BackgroundQueue<Option<Vault>>,
    finished: mpsc::UnboundedSender<Finish>,
}

impl VaultState {
    /// Finds out whether there is a Vault in this folder.
    pub fn new(dir: PathBuf, cx: &mut Context<Self>) -> Self {
        let (finished, mut waiting) = mpsc::unbounded_channel::<Finish>();
        cx.spawn(async move |state, cx| {
            while let Some(finish) = waiting.recv().await {
                // The state may be gone.
                let _ = state.update(cx, finish);
            }
        })
        .detach();
        let state = Self {
            dir: dir.clone(),
            phase: VaultPhase::Busy,
            new_recovery_code: None,
            jobs: BackgroundQueue::new(None, cx),
            finished,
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

    /// The code that belongs to a new Master Password. Nobody but the caller can
    /// still show it.
    pub(crate) fn take_new_recovery_code(&mut self) -> Option<RecoveryCode> {
        self.new_recovery_code.take()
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
                note_entered_password(opened);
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

    /// Opens the locked Vault by giving it a new Master Password. The window shows
    /// the new Recovery Code before anything else.
    pub fn reset_password(
        &mut self,
        recovery_code: RecoveryCode,
        new_password: Password,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.set_phase(VaultPhase::Busy, cx);
        let dir = self.dir.clone();
        self.enqueue(
            move |vault| {
                let (opened, new_code) =
                    Vault::reset_password(&dir, &recovery_code, &new_password)?;
                let opened = vault.insert(opened);
                note_entered_password(opened);
                Ok((opened.contents().clone(), new_code))
            },
            |state, result, cx| match result {
                Ok((contents, new_code)) => {
                    state.new_recovery_code = Some(new_code);
                    state.set_phase(VaultPhase::Open(contents), cx);
                    cx.emit(VaultEvent::Opened);
                    Ok(())
                }
                Err(error) => {
                    // A wrong code says nothing about the Vault.
                    let reason = Some(error).filter(|error| *error != VaultError::WrongSecret);
                    state.set_phase(VaultPhase::Locked(reason), cx);
                    Err(error)
                }
            },
            cx,
        )
    }

    /// Changes the Master Password of the open Vault. The window shows the new
    /// Recovery Code before anything else, also if the Vault is locked by then.
    /// `WrongSecret` if the current password is not right, `Missing` unless the
    /// Vault is open.
    pub fn change_password(
        &mut self,
        current: Password,
        new_password: Password,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        if self.contents().is_none() {
            return Task::ready(Err(VaultError::Missing));
        }
        self.enqueue(
            move |vault| {
                let vault = vault.as_mut().ok_or(VaultError::Missing)?;
                if !vault.verify_password(&current)? {
                    return Err(VaultError::WrongSecret);
                }
                let new_code = vault.change_password(&new_password)?;
                note_entered_password(vault);
                Ok((vault.contents().clone(), new_code))
            },
            |state, result, cx| {
                let (contents, new_code) = result?;
                state.new_recovery_code = Some(new_code);
                // It may have been locked since the call.
                if state.contents().is_some() {
                    state.set_phase(VaultPhase::Open(contents), cx);
                    cx.emit(VaultEvent::Changed);
                }
                cx.notify();
                Ok(())
            },
            cx,
        )
    }

    /// Deletes the locked Vault, also one that cannot be opened.
    pub fn start_over(&mut self, cx: &mut Context<Self>) -> Task<Result<(), VaultError>> {
        self.set_phase(VaultPhase::Busy, cx);
        let dir = self.dir.clone();
        self.enqueue(
            move |_| match cryterm_vault::delete(&dir) {
                // The folder is gone as well.
                Err(VaultError::Missing) => Ok(()),
                result => result,
            },
            |state, result, cx| {
                let phase = match result {
                    Ok(()) => VaultPhase::Missing,
                    Err(error) => VaultPhase::Locked(Some(error)),
                };
                state.set_phase(phase, cx);
                result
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
        self.edit(|vault| vault.change(change), cx)
    }

    /// Adds the key without its passphrase. If there is one with the same
    /// fingerprint, that one is the answer, taken out of the Trash if it was
    /// there. `Missing` unless the Vault is open.
    pub fn add_key(
        &mut self,
        name: String,
        key: PrivateKey,
        cx: &mut Context<Self>,
    ) -> Task<Result<KeyId, VaultError>> {
        // Sealed in the same step, because a new Master Password in between would
        // make the sealed key worthless.
        self.edit(move |vault| add_key(vault, name, &key), cx)
    }

    /// Runs `edit`, which writes what it changes.
    fn edit<R: Send + 'static>(
        &mut self,
        edit: impl FnOnce(&mut Vault) -> Result<R, VaultError> + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<R, VaultError>> {
        if self.contents().is_none() {
            return Task::ready(Err(VaultError::Missing));
        }
        self.enqueue(
            |vault| {
                let vault = vault.as_mut().ok_or(VaultError::Missing)?;
                // When the app quits, nobody is left to be told.
                let answer = edit(vault).inspect_err(|error| {
                    tracing::error!("a change of the vault is not saved: {error}");
                })?;
                Ok((vault.contents().clone(), answer))
            },
            |state, result, cx| match result {
                Ok((contents, answer)) => {
                    // It may have been locked since the call.
                    if state.contents().is_some() {
                        state.set_phase(VaultPhase::Open(contents), cx);
                        cx.emit(VaultEvent::Changed);
                    }
                    Ok(answer)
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
            |state, result, _| {
                // It may have been locked since the call.
                state.contents().ok_or(VaultError::Missing)?;
                result
            },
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
        let finished = self.finished.clone();
        let job = move |vault: &mut Option<Vault>| {
            let result = job(vault);
            // Fails when the state is gone.
            let _ = finished.send(Box::new(move |state, cx| {
                // Nobody has to wait for the answer.
                let _ = answer.send(finish(state, result, cx));
            }));
        };
        self.jobs.push(job, cx);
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

/// Notes that the user has just entered the Master Password. If that cannot be
/// written, the Vault is open all the same.
fn note_entered_password(vault: &mut Vault) {
    let now = SystemTime::now();
    if let Err(error) = vault.change(|contents| contents.settings.password_entered_at = now) {
        tracing::warn!("the time at which the master password was entered is not saved: {error}");
    }
}

/// See [`VaultState::add_key`].
fn add_key(vault: &mut Vault, name: String, key: &PrivateKey) -> Result<KeyId, VaultError> {
    let fingerprint = fingerprint(key);
    let mut keys = vault.contents().keys.iter();
    if let Some(known) = keys.find(|known| known.fingerprint == fingerprint) {
        let id = known.id;
        if known.deleted_at.is_some() {
            vault.change(|contents| contents.restore_key(id))?;
        }
        return Ok(id);
    }
    let text = SecretText::new(mem::take(&mut *private_key_text(key)));
    let public_key = key.public_key().to_openssh();
    let added = SshKey {
        id: KeyId::random(),
        name,
        algorithm: key.algorithm().as_str().to_owned(),
        fingerprint,
        public_key: public_key.expect("a key that has been read can be written"),
        private_key: vault.seal(&text),
        created_at: SystemTime::now(),
        last_used: None,
        deleted_at: None,
    };
    let id = added.id;
    vault.change(|contents| contents.keys.push(added))?;
    Ok(id)
}

/// Tells keys apart, in the notation of OpenSSH.
pub(crate) fn fingerprint(key: &PrivateKey) -> String {
    // SHA-256 is the default.
    key.fingerprint(Default::default()).to_string()
}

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
