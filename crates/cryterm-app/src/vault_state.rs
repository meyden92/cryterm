use std::{
    future, mem,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use cryterm_ssh::{PrivateKey, private_key_text};
use cryterm_vault::{
    Backup, Contents, KdfCost, KeyId, Password, RecoveryCode, SealedSecret, SecretText, SshKey,
    Vault, VaultError, VaultStatus, status,
};
use gpui_kit::{App, Context, EventEmitter, Task};
use tokio::sync::{mpsc, oneshot};

use crate::background::BackgroundQueue;

/// How often the Trash is looked through while the Vault stays open.
const PURGE_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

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
    /// Comes before `Opened` if this is another Vault than the locked one, which
    /// nobody has opened.
    Replaced,
    Locked,
    Changed,
    /// A change could not be written, so the contents have stayed the same.
    ChangeFailed(VaultError),
    /// The Vault has locked meanwhile, so no form can tell it any more.
    PasswordNotChanged(VaultError),
    /// The user may be anywhere in the app by now, or on the lock screen. After an
    /// error there is no new Backup to rely on.
    BackupFinished(Result<(), VaultError>),
}

/// The Recovery Code that the user has not confirmed yet, readable only with the
/// open Vault. The jobs write it, so that it is there for the next one.
type UnconfirmedCode = Arc<Mutex<Option<SealedSecret>>>;

/// The Vault of the app and the only access to it.
///
/// Whatever blocks runs in the background, one after the other in the order of
/// the calls. It goes on when its task is dropped.
pub struct VaultState {
    dir: PathBuf,
    phase: VaultPhase,
    unconfirmed_code: UnconfirmedCode,
    /// The same one to read, until the window takes it to show it. Only while the
    /// Vault is open.
    code_to_show: Option<RecoveryCode>,
    is_setting_password: bool,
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
        cx.spawn(async move |state, cx| {
            loop {
                cx.background_executor().timer(PURGE_INTERVAL).await;
                // Fails when the state is gone.
                if state.update(cx, Self::purge_expired).is_err() {
                    break;
                }
            }
        })
        .detach();
        let state = Self {
            dir: dir.clone(),
            phase: VaultPhase::Busy,
            unconfirmed_code: UnconfirmedCode::default(),
            code_to_show: None,
            is_setting_password: false,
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

    /// Whether the user can work with the contents. After unlocking, a Recovery
    /// Code that is not confirmed yet comes first.
    pub(crate) fn is_usable(&self) -> bool {
        self.contents().is_some() && !self.has_unconfirmed_code()
    }

    /// What the file contains, while the Vault is open.
    pub fn contents(&self) -> Option<&Contents> {
        match &self.phase {
            VaultPhase::Open(contents) => Some(contents),
            _ => None,
        }
    }

    /// The Recovery Code that the window has to show before anything else, again
    /// after every unlocking until [`Self::confirm_recovery_code`].
    pub(crate) fn take_code_to_show(&mut self) -> Option<RecoveryCode> {
        self.code_to_show.take()
    }

    /// The user has written the Recovery Code down.
    pub(crate) fn confirm_recovery_code(&mut self) {
        *self.unconfirmed_code.lock().unwrap() = None;
    }

    /// Whether a Recovery Code would be lost if the app quit now.
    pub(crate) fn has_unconfirmed_code(&self) -> bool {
        self.unconfirmed_code.lock().unwrap().is_some()
    }

    /// Whether a new Recovery Code may be about to come.
    pub(crate) fn is_setting_password(&self) -> bool {
        self.is_setting_password
    }

    /// Creates the Vault and leaves it open. The window shows the Recovery Code
    /// before anything else.
    pub fn create(
        &mut self,
        password: Password,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let fill = fill_new_vault(cx);
        self.open_new_vault(
            move |dir| {
                let (mut created, code) = Vault::create(dir, &password, KdfCost::calibrate())?;
                fill(&mut created);
                Ok((created, code))
            },
            cx,
        )
    }

    /// Like [`Self::create`], but with the contents of the Backup. If there is a
    /// locked Vault, it takes its place.
    pub fn create_from_backup(
        &mut self,
        backup: Backup,
        password: Password,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let create = match self.phase {
            VaultPhase::Locked(_) => Vault::replace_with_backup,
            _ => Vault::create_from_backup,
        };
        self.open_new_vault(
            move |dir| create(dir, backup, &password, KdfCost::calibrate()),
            cx,
        )
    }

    /// Opens the Vault that `create` makes in the folder.
    fn open_new_vault(
        &mut self,
        create: impl FnOnce(&Path) -> Result<(Vault, RecoveryCode), VaultError> + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let replaces = matches!(self.phase, VaultPhase::Locked(_));
        self.is_setting_password = true;
        self.set_phase(VaultPhase::Busy, cx);
        let dir = self.dir.clone();
        let unconfirmed_code = self.unconfirmed_code.clone();
        self.enqueue(
            move |vault| match create(&dir) {
                Ok((created, recovery_code)) => {
                    keep(&unconfirmed_code, &recovery_code, &created);
                    let contents = created.contents().clone();
                    *vault = Some(created);
                    (VaultPhase::Open(contents), Ok(recovery_code))
                }
                // Another CryTerm may have created one.
                Err(error) => (closed_phase(&dir), Err(error)),
            },
            move |state, (phase, result), cx| {
                state.is_setting_password = false;
                state.set_phase(phase, cx);
                state.code_to_show = Some(result?);
                if replaces {
                    cx.emit(VaultEvent::Replaced);
                }
                cx.emit(VaultEvent::Opened);
                Ok(())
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
        let unconfirmed_code = self.unconfirmed_code.clone();
        self.enqueue(
            move |vault| {
                let opened = vault.insert(Vault::unlock(&dir, &password)?);
                note_entered_password(opened);
                let code = reveal(&unconfirmed_code, opened);
                Ok((opened.contents().clone(), code))
            },
            |state, result, cx| match result {
                Ok((contents, code)) => {
                    state.open(contents, code, cx);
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
        self.is_setting_password = true;
        self.set_phase(VaultPhase::Busy, cx);
        let dir = self.dir.clone();
        let unconfirmed_code = self.unconfirmed_code.clone();
        self.enqueue(
            move |vault| {
                let (opened, new_code) =
                    Vault::reset_password(&dir, &recovery_code, &new_password)?;
                keep(&unconfirmed_code, &new_code, &opened);
                let opened = vault.insert(opened);
                note_entered_password(opened);
                Ok((opened.contents().clone(), new_code))
            },
            |state, result, cx| {
                state.is_setting_password = false;
                match result {
                    Ok((contents, new_code)) => {
                        state.open(contents, Some(new_code), cx);
                        Ok(())
                    }
                    Err(error) => {
                        // A wrong code says nothing about the Vault.
                        let reason = Some(error).filter(|error| *error != VaultError::WrongSecret);
                        state.set_phase(VaultPhase::Locked(reason), cx);
                        Err(error)
                    }
                }
            },
            cx,
        )
    }

    /// Changes the Master Password of the open Vault. The window shows the new
    /// Recovery Code before anything else, or after the next unlocking if the
    /// Vault is locked by then. `WrongSecret` if the current password is not right, `Missing` unless the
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
        self.is_setting_password = true;
        let unconfirmed_code = self.unconfirmed_code.clone();
        self.enqueue(
            move |vault| {
                let vault = vault.as_mut().ok_or(VaultError::Missing)?;
                if !vault.verify_password(&current)? {
                    return Err(VaultError::WrongSecret);
                }
                let new_code = vault.change_password(&new_password)?;
                keep(&unconfirmed_code, &new_code, vault);
                note_entered_password(vault);
                Ok((vault.contents().clone(), new_code))
            },
            |state, result, cx| {
                state.is_setting_password = false;
                cx.notify();
                // It may have been locked since the call.
                let is_open = state.contents().is_some();
                match result {
                    Ok((contents, new_code)) if is_open => {
                        state.code_to_show = Some(new_code);
                        state.set_phase(VaultPhase::Open(contents), cx);
                        cx.emit(VaultEvent::Changed);
                    }
                    Ok(_) => {}
                    Err(error) => {
                        if !is_open {
                            cx.emit(VaultEvent::PasswordNotChanged(error));
                        }
                        return Err(error);
                    }
                }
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
                    Ok(()) => {
                        state.confirm_recovery_code();
                        VaultPhase::Missing
                    }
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
        self.code_to_show = None;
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

    /// The same for what the user has not changed. No event tells about it, and an
    /// error is only logged.
    pub fn change_silently(
        &mut self,
        change: impl FnOnce(&mut Contents) + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.write(|vault| vault.change(change), |_, _| {}, cx)
    }

    /// Deletes for good what has been in the Trash for too long. Writes nothing if
    /// there is no such thing. If it cannot be written, the next time will do. Does
    /// nothing unless the Vault is open.
    fn purge_expired(&mut self, cx: &mut Context<Self>) {
        let purge = |vault: &mut Vault| {
            let mut contents = vault.contents().clone();
            contents.purge_expired(SystemTime::now());
            if contents == *vault.contents() {
                return Ok(());
            }
            vault.change(|current| *current = contents)
        };
        self.write(purge, |_, _| {}, cx).detach();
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

    /// Replaces the contents with those of the Backup. What opens the Vault stays,
    /// and so do the settings. `Missing` unless the Vault is open.
    pub fn restore(
        &mut self,
        backup: Backup,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.edit(|vault| vault.restore(backup), cx)
    }

    /// Runs `edit`, which writes what it changes, and tells everyone about it.
    pub(crate) fn edit<R: Send + 'static>(
        &mut self,
        edit: impl FnOnce(&mut Vault) -> Result<R, VaultError> + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<R, VaultError>> {
        self.write(edit, |event, cx| cx.emit(event), cx)
    }

    /// Runs `edit` and passes what has come of it to `tell`.
    fn write<R: Send + 'static>(
        &mut self,
        edit: impl FnOnce(&mut Vault) -> Result<R, VaultError> + Send + 'static,
        tell: impl FnOnce(VaultEvent, &mut Context<Self>) + Send + 'static,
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
                        tell(VaultEvent::Changed, cx);
                    }
                    Ok(answer)
                }
                Err(error) => {
                    tell(VaultEvent::ChangeFailed(error), cx);
                    Err(error)
                }
            },
            cx,
        )
    }

    /// Writes a Backup that only this password opens, and reads it again to check
    /// it. Goes on if the Vault locks meanwhile. The window tells about an error.
    pub fn write_backup(
        &self,
        path: PathBuf,
        password: Password,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.enqueue(
            move |vault| {
                let vault = vault.as_ref().ok_or(VaultError::Missing)?;
                // When the app quits, nobody is left to be told.
                vault
                    .write_backup(&path, &password, KdfCost::calibrate())
                    .inspect_err(|error| tracing::error!("the backup is not saved: {error}"))
            },
            |_, result, cx| {
                cx.emit(VaultEvent::BackupFinished(result));
                result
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

    /// Shows the contents of the Vault, which has just been unlocked. What is due in
    /// the Trash goes right after that, unlike when a Backup becomes the Vault.
    fn open(
        &mut self,
        contents: Contents,
        code_to_show: Option<RecoveryCode>,
        cx: &mut Context<Self>,
    ) {
        self.code_to_show = code_to_show;
        self.set_phase(VaultPhase::Open(contents), cx);
        cx.emit(VaultEvent::Opened);
        self.purge_expired(cx);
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

/// Adds what development builds want a new Vault to start with.
#[cfg(debug_assertions)]
fn fill_new_vault(cx: &App) -> impl FnOnce(&mut Vault) + Send + use<> {
    let examples = cx.try_global::<crate::example_hosts::ExampleHosts>();
    let examples = examples.cloned();
    move |vault| {
        if let Some(examples) = examples
            && let Err(error) = examples.add_to(vault)
        {
            tracing::error!("the example hosts are not saved: {error}");
        }
    }
}

#[cfg(not(debug_assertions))]
fn fill_new_vault(_: &App) -> impl FnOnce(&mut Vault) + Send + use<> {
    |_| {}
}

/// Keeps the code of this Vault until the user has confirmed it.
fn keep(unconfirmed_code: &UnconfirmedCode, code: &RecoveryCode, vault: &Vault) {
    let code = SecretText::new(code.groups().concat());
    *unconfirmed_code.lock().unwrap() = Some(vault.seal(&code));
}

/// The code to show again. Forgets one that is out of date, because another
/// CryTerm has set a new Master Password.
fn reveal(unconfirmed_code: &UnconfirmedCode, vault: &Vault) -> Option<RecoveryCode> {
    let mut unconfirmed_code = unconfirmed_code.lock().unwrap();
    let code = vault.unseal(unconfirmed_code.as_ref()?).ok();
    if code.is_none() {
        *unconfirmed_code = None;
    }
    RecoveryCode::parse(code?.as_str())
}

/// Notes that the user has just entered the Master Password. If that cannot be
/// written, the Vault is open all the same.
fn note_entered_password(vault: &mut Vault) {
    let now = SystemTime::now();
    if let Err(error) = vault.change(|contents| contents.settings.password_entered_at = now) {
        tracing::warn!("the time at which the master password was entered is not saved: {error}");
    }
}

/// See [`VaultState::add_key`].
pub(crate) fn add_key(
    vault: &mut Vault,
    name: String,
    key: &PrivateKey,
) -> Result<KeyId, VaultError> {
    let fingerprint = fingerprint(key);
    let mut keys = vault.contents().keys.iter();
    if let Some(known) = keys.find(|known| known.fingerprint == fingerprint) {
        let id = known.id;
        if known.deleted_at.is_some() {
            vault.change(|contents| contents.restore_key(id))?;
        }
        return Ok(id);
    }
    let added = sealed_key(vault, name, key);
    let id = added.id;
    vault.change(|contents| contents.keys.push(added))?;
    Ok(id)
}

/// A new key for this Vault, which has to get it before its Master Password
/// changes.
pub(crate) fn sealed_key(vault: &Vault, name: String, key: &PrivateKey) -> SshKey {
    let text = SecretText::new(mem::take(&mut *private_key_text(key)));
    let public_key = key.public_key().to_openssh();
    SshKey {
        id: KeyId::random(),
        name,
        algorithm: key.algorithm().as_str().to_owned(),
        fingerprint: fingerprint(key),
        public_key: public_key.expect("a key that has been read can be written"),
        private_key: vault.seal(&text),
        created_at: SystemTime::now(),
        last_used: None,
        deleted_at: None,
    }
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
            "The vault file is damaged and cannot be opened. CryTerm leaves it as it is. Restore \
             a backup to get your hosts and keys back."
                .to_owned()
        }
        VaultError::NewerVersion => {
            "A newer version of CryTerm has written this vault. Update CryTerm to open it."
                .to_owned()
        }
        VaultError::WrongKind => {
            "There is a backup in the place of the vault file. CryTerm leaves it as it is. \
             Restore it like any other backup to use it."
                .to_owned()
        }
        VaultError::Unreadable(reason) => format!("The vault cannot be read: {reason}."),
        VaultError::NotWritten(reason) => format!("The vault cannot be written: {reason}."),
    }
}
