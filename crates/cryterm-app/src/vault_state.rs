use std::{
    future, mem,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use cryterm_ssh::{PrivateKey, private_key_text};
use cryterm_sync_protocol::UnlockSecret;
use cryterm_vault::{
    Backup, Contents, EntryId, JoinSync, KdfCost, KeyId, Password, Protection, RecoveryCode,
    SealedSecret, SecretText, SshKey, Vault, VaultError, VaultId, VaultStatus, status,
};
use gpui_kit::{App, Context, EventEmitter, Task};
use tokio::sync::{mpsc, oneshot};

use crate::background::BackgroundQueue;

mod quick_unlock;
mod stored_key;
mod sync_access;

pub(crate) use quick_unlock::Proof;
use quick_unlock::QuickUnlockState;
use stored_key::StoredKey;
pub(crate) use stored_key::{KeyProblem, KeyStoreStatus};
pub(crate) use sync_access::VaultAccess;

/// How often the Trash is looked through while the Vault stays open.
const PURGE_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// Tells the state about the result of a job.
type Finish = Box<dyn FnOnce(&mut VaultState, &mut Context<VaultState>) + Send>;

/// Returns what still has to be written with the key.
type BeforeLock = Box<dyn Fn(&mut App) -> LastWork>;
pub(crate) type LastWork = Box<dyn FnOnce(&Vault) + Send>;

pub enum VaultPhase {
    /// There is no Vault yet.
    Missing,
    /// The error tells why it has not opened, or that it cannot be opened.
    Locked(Option<VaultError>),
    /// The Vault is being looked for, created or unlocked.
    Busy,
    /// With what the file contains.
    Open(Box<Contents>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VaultEvent {
    Opened,
    /// The locked Vault is gone, without anybody having opened it: the user has
    /// started over, or there is another one, for which `Opened` comes next. It may
    /// have been put there from outside.
    Replaced,
    /// Comes after `Changed` if a Backup has taken the place of all contents.
    Restored,
    /// Nobody may go on with a Backup that has been opened while the Vault is not.
    RestoringStopped,
    Locked,
    Changed,
    /// A change could not be written, so the contents have stayed the same.
    ChangeFailed(VaultError),
    /// The Vault has locked meanwhile, so no form can tell it any more.
    PasswordNotChanged(VaultError),
    /// The user may be anywhere in the app by now, or on the lock screen. After an
    /// error there is no new Backup to rely on.
    BackupFinished(Result<(), VaultError>),
    /// The key of a Vault may still be in the credential store of the system.
    KeyNotDeleted,
    /// The credential store of the system has not taken the key of the Vault.
    KeyNotStored,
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
    /// What opens the Vault. `None` if there is none or it cannot be read.
    protection: Option<Protection>,
    /// The one that was open last. Only who opens this one gets back what the window
    /// has kept while it was locked.
    last_open: Option<VaultId>,
    unconfirmed_code: UnconfirmedCode,
    /// The same one to read, until the window takes it to show it. Only while the
    /// Vault is open.
    code_to_show: Option<RecoveryCode>,
    is_setting_password: bool,
    is_saving_backup: bool,
    /// Whether there is a form that makes a Vault from a Backup.
    is_restoring: bool,
    jobs: BackgroundQueue<Option<Vault>>,
    /// Writes the Backups.
    backups: BackgroundQueue<()>,
    daily_purge: Task<()>,
    stored_key: StoredKey,
    quick_unlock: QuickUnlockState,
    /// The user has locked while the Vault was busy, which nobody can stop. It has to
    /// lock right after that.
    locked_while_busy: bool,
    /// See [`Self::set_before_lock`].
    before_lock: Option<BeforeLock>,
    finished: mpsc::UnboundedSender<Finish>,
}

impl VaultState {
    /// Finds out whether there is a Vault in this folder, and opens it if its key is
    /// in the credential store of the system.
    pub fn new(dir: PathBuf, cx: &mut Context<Self>) -> Self {
        let (finished, mut waiting) = mpsc::unbounded_channel::<Finish>();
        cx.spawn(async move |state, cx| {
            while let Some(finish) = waiting.recv().await {
                // The state may be gone.
                let _ = state.update(cx, |state, cx| {
                    finish(state, cx);
                    if !matches!(state.phase, VaultPhase::Busy)
                        && mem::take(&mut state.locked_while_busy)
                    {
                        state.lock(cx);
                    }
                });
            }
        })
        .detach();
        // Gives the user a day with what an old Backup has brought into the Trash.
        cx.subscribe_self(|state, event, cx| {
            if *event == VaultEvent::Restored {
                state.daily_purge = Self::purge_daily(cx);
            }
        })
        .detach();
        let state = Self {
            dir: dir.clone(),
            phase: VaultPhase::Busy,
            protection: None,
            last_open: None,
            unconfirmed_code: UnconfirmedCode::default(),
            code_to_show: None,
            is_setting_password: false,
            is_saving_backup: false,
            is_restoring: false,
            jobs: BackgroundQueue::new(None, cx),
            backups: BackgroundQueue::new((), cx),
            daily_purge: Self::purge_daily(cx),
            stored_key: StoredKey::new(cx),
            quick_unlock: QuickUnlockState::default(),
            locked_while_busy: false,
            before_lock: None,
            finished,
        };
        let find = |state: &mut Self, status, cx: &mut Context<Self>| {
            state.close_with(&status, cx);
            if let Ok(VaultStatus::Present { id, .. }) = status {
                state.ask_for_key(id, cx);
                state.find_quick_unlock(id, cx);
            }
        };
        state.enqueue(move |_| status(&dir), find, cx).detach();
        state
    }

    pub fn phase(&self) -> &VaultPhase {
        &self.phase
    }

    /// Whether the user can work with the contents. After unlocking, a Recovery
    /// Code that is not confirmed yet comes first.
    pub(crate) fn is_usable(&self) -> bool {
        let contents = self.contents();
        contents.is_some_and(|it| it.unconfirmed_recovery_code.is_none())
            && !self.has_unconfirmed_code()
    }

    /// Whether the synced Vault gets a new key, and with it a Recovery Code, as soon as the
    /// Sync Server has accepted that.
    pub(crate) fn is_getting_new_key(&self) -> bool {
        let sync = self.contents().and_then(|contents| contents.sync.as_ref());
        sync.is_some_and(|sync| sync.pending_key.is_some())
    }

    /// Which Vault is open, or was last.
    pub(crate) fn last_open(&self) -> Option<VaultId> {
        self.last_open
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
    pub(crate) fn confirm_recovery_code(&mut self, cx: &mut Context<Self>) {
        *self.unconfirmed_code.lock().unwrap() = None;
        let contents = self.contents();
        let confirmed = contents.and_then(|it| it.unconfirmed_recovery_code.clone());
        if let Some(confirmed) = confirmed {
            // There may be a new one by now.
            let forget = move |contents: &mut Contents| {
                let code = &mut contents.unconfirmed_recovery_code;
                code.take_if(|code| *code == confirmed);
            };
            self.change_silently(forget, cx).detach();
        }
    }

    /// Whether a Recovery Code would be lost if the app quit now. That of a synced Vault
    /// is in the file.
    pub(crate) fn has_unconfirmed_code(&self) -> bool {
        self.unconfirmed_code.lock().unwrap().is_some()
    }

    /// Whether a new Recovery Code may be about to come.
    pub(crate) fn is_setting_password(&self) -> bool {
        self.is_setting_password
    }

    /// Whether a Backup may be open while the Vault is not. It is as secret, so it
    /// ends with [`Self::lock`] as well.
    pub(crate) fn is_restoring(&self) -> bool {
        self.is_restoring && !matches!(self.phase, VaultPhase::Busy)
    }

    /// For the form that opens the Backup.
    pub(crate) fn set_restoring(&mut self, is_restoring: bool, cx: &mut Context<Self>) {
        self.is_restoring = is_restoring;
        cx.notify();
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
                Ok((created, Some(code)))
            },
            cx,
        )
    }

    /// Creates a Vault that is synced from the beginning and leaves it open. The user
    /// has written the Recovery Code down before.
    pub(crate) fn create_synced(
        &mut self,
        join: JoinSync,
        recovery_code: RecoveryCode,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let fill = fill_new_vault(cx);
        self.open_new_vault(
            move |dir| {
                let mut created = Vault::create_synced(dir, join, &recovery_code)?;
                fill(&mut created);
                Ok((created, None))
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
            move |dir| {
                let (created, code) = create(dir, backup, &password, KdfCost::calibrate())?;
                Ok((created, Some(code)))
            },
            cx,
        )
    }

    /// Opens the Vault that `create` makes in the folder. If there is a Recovery Code,
    /// the user does not know it yet.
    fn open_new_vault(
        &mut self,
        create: impl FnOnce(&Path) -> Result<(Vault, Option<RecoveryCode>), VaultError> + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let replaces = matches!(self.phase, VaultPhase::Locked(_));
        self.is_setting_password = true;
        self.set_busy(cx);
        if replaces {
            // Before the Vault goes, because later nobody would know its ID.
            self.discard_former_key(cx);
        }
        let dir = self.dir.clone();
        let unconfirmed_code = self.unconfirmed_code.clone();
        self.enqueue(
            move |vault| match create(&dir) {
                Ok((created, recovery_code)) => {
                    if let Some(code) = &recovery_code {
                        keep(&unconfirmed_code, code, &created);
                    }
                    let created = vault.insert(created);
                    Ok(OpenedVault::new(created, recovery_code))
                }
                // Another CryTerm may have created one.
                Err(error) => Err((status(&dir), error)),
            },
            move |state, result, cx| {
                state.is_setting_password = false;
                match result {
                    Ok(created) => {
                        state.show(created, cx);
                        Ok(())
                    }
                    Err((status, error)) => {
                        state.close_with(&status, cx);
                        Err(error)
                    }
                }
            },
            cx,
        )
    }

    pub fn unlock(
        &mut self,
        password: Password,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let open = move |dir: &Path| {
            let mut opened = Vault::unlock(dir, &password)?;
            note_entered_password(&mut opened);
            Ok(opened)
        };
        self.unlock_with(open, cx)
    }

    /// Opens a synced Vault with what the Sync Server gives out after signing in.
    pub fn unlock_with_secret(
        &mut self,
        secret: UnlockSecret,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.unlock_with(move |dir| Vault::unlock_with_secret(dir, &secret), cx)
    }

    /// Opens a synced Vault without the Sync Server. The code stays valid.
    pub fn unlock_with_recovery_code(
        &mut self,
        code: RecoveryCode,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.unlock_with(move |dir| Vault::unlock_with_recovery_code(dir, &code), cx)
    }

    fn unlock_with(
        &mut self,
        open: impl FnOnce(&Path) -> Result<Vault, VaultError> + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.set_busy(cx);
        let dir = self.dir.clone();
        let unconfirmed_code = self.unconfirmed_code.clone();
        self.enqueue(
            move |vault| {
                let opened = vault.insert(open(&dir)?);
                let code = reveal(&unconfirmed_code, opened);
                Ok(OpenedVault::new(opened, code))
            },
            |state, result, cx| match result {
                Ok(opened) => {
                    state.open(opened, cx);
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
        self.set_busy(cx);
        let dir = self.dir.clone();
        let unconfirmed_code = self.unconfirmed_code.clone();
        self.enqueue(
            move |vault| {
                let (opened, new_code) =
                    Vault::reset_password(&dir, &recovery_code, &new_password)?;
                keep(&unconfirmed_code, &new_code, &opened);
                let opened = vault.insert(opened);
                note_entered_password(opened);
                Ok(OpenedVault::new(opened, Some(new_code)))
            },
            |state, result, cx| {
                state.is_setting_password = false;
                match result {
                    Ok(opened) => {
                        state.discard_former_key(cx);
                        state.open(opened, cx);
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
        let change = move |vault: &mut Vault| {
            if !vault.verify_password(&current)? {
                return Err(VaultError::WrongSecret);
            }
            vault.change_password(&new_password)
        };
        self.set_password(change, cx)
    }

    /// Runs `change`, after which the open Vault has a new Master Password.
    fn set_password(
        &mut self,
        change: impl FnOnce(&mut Vault) -> Result<RecoveryCode, VaultError> + Send + 'static,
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
                let new_code = change(vault)?;
                keep(&unconfirmed_code, &new_code, vault);
                note_entered_password(vault);
                Ok((vault.protection(), vault.contents().clone(), new_code))
            },
            |state, result, cx| {
                state.is_setting_password = false;
                cx.notify();
                // It may have been locked since the call.
                let is_open = state.contents().is_some();
                if let Ok((protection, ..)) = &result {
                    state.protection = Some(protection.clone());
                    state.discard_former_key(cx);
                }
                match result {
                    Ok((_, contents, new_code)) if is_open => {
                        state.code_to_show = Some(new_code);
                        state.set_phase(VaultPhase::Open(Box::new(contents)), cx);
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

    /// Deletes the Vault, also one that cannot be opened. An open one locks before.
    pub fn start_over(&mut self, cx: &mut Context<Self>) -> Task<Result<(), VaultError>> {
        if self.contents().is_some() {
            self.lock(cx);
        }
        self.set_busy(cx);
        // Before the Vault goes, because later nobody would know its ID.
        self.discard_former_key(cx);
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
                        state.confirm_recovery_code(cx);
                        state.protection = None;
                        cx.emit(VaultEvent::Replaced);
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
    /// before are written. While the Vault is being opened, it locks right after that.
    /// Otherwise it only ends the restoring of a Backup. The key in the credential store
    /// of the system goes in any case.
    pub fn lock(&mut self, cx: &mut Context<Self>) {
        self.delete_key_for_locking(cx);
        self.stop_asking_for_quick_unlock(cx);
        if self.contents().is_none() {
            self.locked_while_busy = matches!(self.phase, VaultPhase::Busy);
            if self.is_restoring() {
                cx.emit(VaultEvent::RestoringStopped);
            }
            return;
        }
        self.code_to_show = None;
        if let Some(before_lock) = &self.before_lock {
            let work = before_lock(cx);
            self.jobs.push(|vault| vault.as_ref().map_or((), work), cx);
        }
        self.set_phase(VaultPhase::Locked(None), cx);
        cx.emit(VaultEvent::Locked);
        self.enqueue(|vault| *vault = None, |_, (), _| (), cx)
            .detach();
    }

    /// Every time the open Vault locks, this is called and its result runs before the key
    /// is gone. It cannot access the state.
    pub(crate) fn set_before_lock(&mut self, before_lock: impl Fn(&mut App) -> LastWork + 'static) {
        self.before_lock = Some(Box::new(before_lock));
    }

    /// Reads or writes files beside the Vault, which changes nothing in it. `Missing` unless
    /// the Vault is open.
    pub(crate) fn work_beside<R: Send + 'static>(
        &self,
        work: impl FnOnce(&Vault) -> R + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<R, VaultError>> {
        if self.contents().is_none() {
            return Task::ready(Err(VaultError::Missing));
        }
        let work = |vault: &mut Option<Vault>| vault.as_ref().ok_or(VaultError::Missing).map(work);
        self.enqueue(work, |_, result, _| result, cx)
    }

    /// Another device has proved that it has removed this one. From now on, only the
    /// Recovery Code opens the Vault here: the Sync Server gives a removed device nothing
    /// for signing in. Does nothing if that is the case already, and returns whether it has
    /// locked.
    pub(crate) fn lock_out(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.note_lock_out(true, cx) {
            return false;
        }
        self.lock(cx);
        self.discard_quick_unlock(cx);
        // Switching it on again takes signing in.
        self.dismiss_quick_unlock_offer(cx);
        true
    }

    /// Returns whether that is news.
    pub(crate) fn note_lock_out(&mut self, is_locked_out: bool, cx: &mut Context<Self>) -> bool {
        let sync = self.contents().and_then(|contents| contents.sync.as_ref());
        if sync.is_none_or(|sync| sync.is_locked_out == is_locked_out) {
            return false;
        }
        let note = move |contents: &mut Contents| {
            if let Some(sync) = &mut contents.sync {
                sync.is_locked_out = is_locked_out;
            }
        };
        self.change_silently(note, cx).detach();
        true
    }

    pub(crate) fn has_conflict(&self, entry: EntryId) -> bool {
        let contents = self.contents();
        contents.is_some_and(|contents| contents.conflicts_of(entry).next().is_some())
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
        self.write(|vault| vault.change(change), |_, _, _| {}, cx)
    }

    fn purge_daily(cx: &Context<Self>) -> Task<()> {
        cx.spawn(async move |state, cx| {
            loop {
                cx.background_executor().timer(PURGE_INTERVAL).await;
                // Fails when the state is gone.
                if state.update(cx, Self::purge_expired).is_err() {
                    break;
                }
            }
        })
    }

    /// Deletes for good what has been in the Trash for too long, also on the Sync
    /// Server. Writes nothing if there is no such thing. If it cannot be written, the
    /// next time will do. Does nothing unless the Vault is open.
    fn purge_expired(&mut self, cx: &mut Context<Self>) {
        let purge = |vault: &mut Vault| {
            let mut contents = vault.contents().clone();
            contents.purge_expired(SystemTime::now());
            if contents == *vault.contents() {
                return Ok(());
            }
            vault.change(|current| *current = contents)
        };
        let tell = |_: &mut Self, event, cx: &mut Context<Self>| {
            if event == VaultEvent::Changed {
                cx.emit(event);
            }
        };
        self.write(purge, tell, cx).detach();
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
    /// and so do the settings. `Missing` unless the Vault is open. Whoever calls
    /// this has to tell about an error.
    pub fn restore(
        &mut self,
        backup: Backup,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let tell = |_: &mut Self, event, cx: &mut Context<Self>| {
            if event == VaultEvent::Changed {
                cx.emit(VaultEvent::Changed);
                cx.emit(VaultEvent::Restored);
            }
        };
        self.write(|vault| vault.restore(backup), tell, cx)
    }

    /// Runs `edit`, which writes what it changes, and tells everyone about it.
    pub(crate) fn edit<R: Send + 'static>(
        &mut self,
        edit: impl FnOnce(&mut Vault) -> Result<R, VaultError> + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<R, VaultError>> {
        self.write(edit, |_, event, cx| cx.emit(event), cx)
    }

    /// Runs `edit` and passes what has come of it to `tell`.
    fn write<R: Send + 'static>(
        &mut self,
        edit: impl FnOnce(&mut Vault) -> Result<R, VaultError> + Send + 'static,
        tell: impl FnOnce(&mut Self, VaultEvent, &mut Context<Self>) + Send + 'static,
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
                        state.set_phase(VaultPhase::Open(Box::new(contents)), cx);
                        tell(state, VaultEvent::Changed, cx);
                    }
                    Ok(answer)
                }
                Err(error) => {
                    tell(state, VaultEvent::ChangeFailed(error), cx);
                    Err(error)
                }
            },
            cx,
        )
    }

    /// Makes a Backup that only this password opens, checks it and saves it.
    /// [`VaultEvent::BackupFinished`] tells what has come of it. Goes on if the
    /// Vault locks meanwhile. Not while [`Self::is_saving_backup`].
    pub fn save_backup(&mut self, path: PathBuf, password: Password, cx: &mut Context<Self>) {
        self.is_saving_backup = true;
        let finished = self.finished.clone();
        let finish = move |result: Result<(), VaultError>| {
            // When the app quits, nobody is left to be told.
            if let Err(error) = result {
                tracing::error!("the backup is not saved: {error}");
            }
            // Fails when the state is gone.
            let _ = finished.send(Box::new(move |state, cx| {
                state.is_saving_backup = false;
                cx.emit(VaultEvent::BackupFinished(result));
                cx.notify();
            }));
        };
        // The drive of the user may hang, and must not keep the Vault waiting.
        let writing = self.backups.announce(cx);
        let prepare = move |vault: &mut Option<Vault>| {
            let vault = vault.as_ref().ok_or(VaultError::Missing);
            match vault.and_then(|vault| vault.prepare_backup(&password, KdfCost::calibrate())) {
                Ok(prepared) => writing.push(move |_| finish(prepared.write(&path))),
                Err(error) => finish(Err(error)),
            }
        };
        self.jobs.push(prepare, cx);
        cx.notify();
    }

    /// Whether a Backup may still fail. There is only one at a time.
    pub(crate) fn is_saving_backup(&self) -> bool {
        self.is_saving_backup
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

    /// See [`Vault::unseal`]. `Missing` if the Vault is not open.
    pub fn unseal(
        &self,
        secret: &SealedSecret,
        cx: &mut Context<Self>,
    ) -> Task<Result<SecretText, VaultError>> {
        if self.contents().is_none() {
            return Task::ready(Err(VaultError::Missing));
        }
        let secret = secret.clone();
        self.enqueue(
            move |vault| vault.as_ref().ok_or(VaultError::Missing)?.unseal(&secret),
            |state, result, _| {
                // It may have been locked since the call.
                state.contents().ok_or(VaultError::Missing)?;
                result
            },
            cx,
        )
    }

    /// Shows the Vault, which has just been unlocked. What is due in the Trash goes
    /// right after that, unlike when a Backup becomes the Vault.
    fn open(&mut self, opened: OpenedVault, cx: &mut Context<Self>) {
        self.end_quick_unlock(cx);
        self.show(opened, cx);
        self.purge_expired(cx);
        self.follow_auto_lock(cx);
    }

    fn show(&mut self, opened: OpenedVault, cx: &mut Context<Self>) {
        let last_open = self.last_open.replace(opened.id);
        if last_open.is_some_and(|id| id != opened.id) {
            cx.emit(VaultEvent::Replaced);
        }
        self.code_to_show = opened.code_to_show;
        self.protection = Some(opened.protection);
        self.set_phase(VaultPhase::Open(Box::new(opened.contents)), cx);
        cx.emit(VaultEvent::Opened);
    }

    /// Whatever the user has begun takes the place of opening the Vault with the key
    /// in the credential store.
    fn set_busy(&mut self, cx: &mut Context<Self>) {
        self.stop_asking_for_key();
        self.set_phase(VaultPhase::Busy, cx);
    }

    /// Before anybody has opened the Vault.
    fn close_with(&mut self, status: &Result<VaultStatus, VaultError>, cx: &mut Context<Self>) {
        self.protection = match status {
            Ok(VaultStatus::Present { protection, .. }) => Some(protection.clone()),
            _ => None,
        };
        self.set_phase(closed_phase(status), cx);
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

/// What a job tells about the Vault that it has opened.
struct OpenedVault {
    id: VaultId,
    protection: Protection,
    contents: Contents,
    code_to_show: Option<RecoveryCode>,
}

impl OpenedVault {
    fn new(vault: &Vault, code_to_show: Option<RecoveryCode>) -> Self {
        Self {
            id: vault.id(),
            protection: vault.protection(),
            contents: vault.contents().clone(),
            code_to_show,
        }
    }
}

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
    if let Some(code) = &vault.contents().unconfirmed_recovery_code {
        return Some(code.clone());
    }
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
    let mut keys = UsedKeys::default();
    let id = keys.add(vault, name, key);
    let mut known = vault.contents().keys.iter();
    if !known.any(|known| known.id == id && known.deleted_at.is_none()) {
        vault.change(|contents| keys.put_into(contents))?;
    }
    Ok(id)
}

/// Keys that a single change of the Vault brings in or takes out of the Trash.
#[derive(Default)]
pub(crate) struct UsedKeys {
    new: Vec<SshKey>,
    ids: Vec<KeyId>,
}

impl UsedKeys {
    /// If there is a key with the same fingerprint, that one is the answer.
    /// Otherwise the new one is sealed for this Vault, which has to get it before
    /// its Master Password changes.
    pub fn add(&mut self, vault: &Vault, name: String, key: &PrivateKey) -> KeyId {
        let fingerprint = fingerprint(key);
        let mut known = vault.contents().keys.iter().chain(&self.new);
        let id = match known.find(|known| known.fingerprint == fingerprint) {
            Some(known) => known.id,
            None => {
                let key = sealed_key(vault, name, key, fingerprint);
                let id = key.id;
                self.new.push(key);
                id
            }
        };
        self.add_known(id);
        id
    }

    /// Adds one that is in the Vault, maybe in the Trash.
    pub fn add_known(&mut self, id: KeyId) {
        self.ids.push(id);
    }

    pub fn put_into(self, contents: &mut Contents) {
        contents.keys.extend(self.new);
        for id in self.ids {
            contents.restore_key(id);
        }
    }
}

fn sealed_key(vault: &Vault, name: String, key: &PrivateKey, fingerprint: String) -> SshKey {
    let text = SecretText::new(mem::take(&mut *private_key_text(key)));
    let public_key = key.public_key().to_openssh();
    SshKey {
        id: KeyId::random(),
        name,
        algorithm: key.algorithm().as_str().to_owned(),
        fingerprint,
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
fn closed_phase(status: &Result<VaultStatus, VaultError>) -> VaultPhase {
    match status {
        Ok(VaultStatus::Missing) => VaultPhase::Missing,
        Ok(VaultStatus::Present { .. }) => VaultPhase::Locked(None),
        Err(error) => VaultPhase::Locked(Some(*error)),
    }
}

/// The Sync Server gives out only what this device has left there.
pub(crate) const OTHER_SECRET: &str = "You are signed in, but the sync server has sent something \
                                       that does not open this vault.";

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
        VaultError::TooLargeToSync => "The vault is too large for the sync server.".to_owned(),
    }
}
