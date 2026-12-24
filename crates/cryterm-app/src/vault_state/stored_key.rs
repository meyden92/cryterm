//! Keeping the Vault open across restarts: its key stays in the credential store
//! of the system until the user locks the Vault.

use std::time::Duration;

use cryterm_vault::{AutoLock, Vault, VaultError, VaultId, VaultKey};
use gpui_kit::{Context, FutureExt, Task};

use super::{OpenedVault, VaultEvent, VaultPhase, VaultState, reveal};
use crate::{
    background::QUIT_LIMIT,
    key_store::{Answer, KeyStoreError, StoredKeys},
};

/// How long the store may take, which may have to ask the user.
const ANSWER_LIMIT: Duration = Duration::from_secs(30);

/// Whether the choice to keep the Vault open can be offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyStoreStatus {
    Checking,
    Ready,
    Missing,
}

/// What the user has to know about the last request to the store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyProblem {
    NotStored,
    /// The Vault was locked, but the key in the store may still open it.
    OpensAfterRestart,
    /// A key that opens this Vault no more, or must not any more.
    LeftBehind,
}

/// What is known about the store.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Entry {
    /// It has no key of ours.
    None,
    /// It has the key that opens this Vault.
    Current(VaultId),
    /// It may have a key of this Vault.
    Unknown(VaultId),
}

/// A deletion that the store has not answered yet.
struct Deletion {
    id: VaultId,
    /// What a failure would mean.
    problem: KeyProblem,
    /// The user has been told already.
    is_overdue: bool,
    _answer: Task<()>,
}

pub(super) struct StoredKey {
    status: KeyStoreStatus,
    entry: Entry,
    /// Whether the key of the open Vault belongs into the store. The setting
    /// follows as soon as it is there.
    is_wanted: bool,
    /// Waits for the key that the store may have. Without this, the answer counts no
    /// more.
    opening: Option<Task<()>>,
    /// Waits until the store has taken the key. Without this, the answer counts no
    /// more.
    storing: Option<Task<()>>,
    /// Not once the same key has been stored again.
    deletion: Option<Deletion>,
    /// Counts what the user has chosen, so that only the last choice is followed.
    choices: usize,
    is_not_stored: bool,
    /// The key that may still be in the store, although it must not.
    left_behind: Option<(VaultId, KeyProblem)>,
}

impl StoredKey {
    pub fn new(cx: &mut Context<VaultState>) -> Self {
        let checked = cx.try_global::<StoredKeys>().map(StoredKeys::check);
        let status = match checked {
            None => KeyStoreStatus::Missing,
            Some(checked) => {
                cx.spawn(async move |state, cx| {
                    let status = match checked.await {
                        Ok(Ok(())) => KeyStoreStatus::Ready,
                        _ => KeyStoreStatus::Missing,
                    };
                    // Fails when the state is gone.
                    let _ = state.update(cx, |state, cx| {
                        state.stored_key.status = status;
                        cx.notify();
                    });
                })
                .detach();
                KeyStoreStatus::Checking
            }
        };
        Self {
            status,
            entry: Entry::None,
            is_wanted: false,
            opening: None,
            storing: None,
            deletion: None,
            choices: 0,
            is_not_stored: false,
            left_behind: None,
        }
    }
}

impl VaultState {
    pub(crate) fn key_store_status(&self) -> KeyStoreStatus {
        self.stored_key.status
    }

    /// Whether the key in the store may still open the locked Vault. Meanwhile
    /// everything else can be done with it as well.
    pub(crate) fn is_asking_for_key(&self) -> bool {
        self.stored_key.opening.is_some() && matches!(self.phase, VaultPhase::Locked(_))
    }

    /// Whether the user has chosen to keep the Vault open and that is not done yet.
    pub(crate) fn is_about_to_be_kept_open(&self) -> bool {
        self.stored_key.is_wanted && self.contents().is_some() && !self.is_kept_open()
    }

    /// Whether the outcome of a deletion has to be waited for before quitting.
    pub(crate) fn is_deleting_key(&self) -> bool {
        let deletion = self.stored_key.deletion.as_ref();
        deletion.is_some_and(|deletion| !deletion.is_overdue)
    }

    /// Tells about the deletion at once, because nobody waits for it any longer.
    pub(crate) fn stop_waiting_for_deletion(&mut self, cx: &mut Context<Self>) {
        self.finish_deleting(Err(KeyStoreError::NoAnswer), cx);
    }

    pub(crate) fn key_problems(&self) -> impl Iterator<Item = KeyProblem> + use<> {
        let not_stored = self
            .stored_key
            .is_not_stored
            .then_some(KeyProblem::NotStored);
        let left_behind = self.stored_key.left_behind.map(|(_, problem)| problem);
        not_stored.into_iter().chain(left_behind)
    }

    pub(crate) fn dismiss_key_problems(&mut self, cx: &mut Context<Self>) {
        self.stored_key.is_not_stored = false;
        self.stored_key.left_behind = None;
        cx.notify();
    }

    /// Puts the key of the open Vault into the store. Only once it is there,
    /// [`AutoLock::Never`] is saved. If that fails, the setting stays as it is.
    pub(crate) fn keep_open(&mut self, cx: &mut Context<Self>) {
        if self.contents().is_none() {
            return;
        }
        self.stored_key.choices += 1;
        self.stored_key.is_wanted = true;
        self.store_key(cx);
        cx.notify();
    }

    /// Chooses when the open Vault locks by itself. For [`AutoLock::Never`] there is
    /// [`Self::keep_open`].
    pub(crate) fn set_auto_lock(
        &mut self,
        auto_lock: AutoLock,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.stored_key.choices += 1;
        self.stored_key.is_wanted = false;
        self.save_auto_lock(auto_lock, cx)
    }

    fn save_auto_lock(
        &mut self,
        auto_lock: AutoLock,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let choice = self.stored_key.choices;
        self.write(
            move |vault| vault.change(|contents| contents.settings.auto_lock = auto_lock),
            move |state, event, cx| {
                // What the user has chosen since then is still on its way.
                if state.stored_key.choices == choice {
                    state.follow_auto_lock(cx);
                }
                cx.emit(event);
            },
            cx,
        )
    }

    /// Whether the open Vault says that only the user locks it.
    fn is_kept_open(&self) -> bool {
        self.contents()
            .is_some_and(|contents| contents.settings.auto_lock == AutoLock::Never)
    }

    /// Brings the store in line with the setting of the open Vault.
    pub(super) fn follow_auto_lock(&mut self, cx: &mut Context<Self>) {
        if self.contents().is_none() {
            return;
        }
        if !self.is_kept_open() {
            return self.delete_key(KeyProblem::LeftBehind, cx);
        }
        self.stored_key.is_wanted = true;
        if !matches!(self.stored_key.entry, Entry::Current(_)) {
            self.store_key(cx);
        }
    }

    /// The key of the Vault has been replaced, or the locked Vault is about to go.
    /// Besides [`Self::lock_out`], this is the only place that takes back what was kept to
    /// open it with that key.
    pub(super) fn discard_former_key(&mut self, cx: &mut Context<Self>) {
        self.discard_quick_unlock(cx);
        if self.stored_key.is_wanted && self.contents().is_some() {
            // The new key takes the place of the old one. If the store refuses it,
            // the old one is deleted.
            self.store_key(cx);
        } else {
            self.delete_key(KeyProblem::LeftBehind, cx);
        }
    }

    /// The open Vault has got the ID of another one. The store keeps its keys by ID, so
    /// the new key would not take the place of the old one.
    pub(super) fn delete_key_of_former_id(&mut self, cx: &mut Context<Self>) {
        let is_wanted = self.stored_key.is_wanted;
        self.delete_key(KeyProblem::LeftBehind, cx);
        self.stored_key.is_wanted = is_wanted;
    }

    /// Nobody may open the Vault with the key any more until the user has unlocked
    /// it.
    pub(super) fn delete_key_for_locking(&mut self, cx: &mut Context<Self>) {
        let problem = match self.phase {
            VaultPhase::Missing => KeyProblem::LeftBehind,
            VaultPhase::Open(_) if !self.stored_key.is_wanted => KeyProblem::LeftBehind,
            _ => KeyProblem::OpensAfterRestart,
        };
        self.delete_key(problem, cx);
    }

    /// The user opens, replaces or deletes the Vault without waiting for the store.
    pub(super) fn stop_asking_for_key(&mut self) {
        self.stored_key.opening = None;
    }

    /// Opens the locked Vault if the store has its key.
    pub(super) fn ask_for_key(&mut self, vault: VaultId, cx: &mut Context<Self>) {
        let Some(stored_keys) = cx.try_global::<StoredKeys>() else {
            return;
        };
        let loaded = stored_keys.load(vault);
        self.stored_key.entry = Entry::Unknown(vault);
        let answer = move |state: &mut Self, result, cx: &mut Context<Self>| {
            // Drops the task that runs this, and with it a later answer.
            state.stored_key.opening = None;
            match result {
                Ok(Some(key)) => state.unlock_with_stored_key(vault, key, cx),
                Ok(None) | Err(KeyStoreError::Missing) => state.stored_key.entry = Entry::None,
                Err(error) => tracing::warn!("the vault stays locked: {error}"),
            }
            cx.notify();
        };
        self.stored_key.opening = Some(Self::wait(loaded, ANSWER_LIMIT, answer, cx));
    }

    fn unlock_with_stored_key(&mut self, id: VaultId, key: VaultKey, cx: &mut Context<Self>) {
        self.set_phase(VaultPhase::Busy, cx);
        let dir = self.dir.clone();
        let unconfirmed_code = self.unconfirmed_code.clone();
        self.enqueue(
            move |vault| {
                let opened = match Vault::unlock_with_key(&dir, &key) {
                    Ok(opened) => opened,
                    Err(VaultError::WrongSecret) => return Ok(None),
                    Err(error) => return Err(error),
                };
                // An earlier deletion may have failed.
                if opened.contents().settings.auto_lock != AutoLock::Never {
                    return Ok(None);
                }
                let opened = vault.insert(opened);
                let code = reveal(&unconfirmed_code, opened);
                Ok(Some(OpenedVault::new(opened, code)))
            },
            move |state, result, cx| match result {
                Ok(Some(opened)) => {
                    state.stored_key.entry = Entry::Current(id);
                    state.open(opened, cx);
                }
                Ok(None) => {
                    state.set_phase(VaultPhase::Locked(None), cx);
                    state.delete_key(KeyProblem::LeftBehind, cx);
                }
                Err(error) => state.set_phase(VaultPhase::Locked(Some(error)), cx),
            },
            cx,
        )
        .detach();
    }

    /// Stores the key that the open Vault has now, if that is still wanted then.
    fn store_key(&mut self, cx: &mut Context<Self>) {
        let read_key = |vault: &mut Option<Vault>| {
            let vault = vault.as_ref()?;
            Some((vault.id(), VaultKey::from_bytes(vault.key().as_bytes())))
        };
        let store = |state: &mut Self, read: Option<(VaultId, VaultKey)>, cx: &mut Context<_>| {
            let Some((id, key)) = read.filter(|_| state.stored_key.is_wanted) else {
                return;
            };
            let Some(stored) = StoredKeys::store(id, key, cx) else {
                return;
            };
            state.stored_key.entry = Entry::Unknown(id);
            state.stored_key.is_not_stored = false;
            let _ = state
                .stored_key
                .deletion
                .take_if(|deletion| deletion.id == id);
            let answer = move |state: &mut Self, result, cx: &mut Context<_>| {
                state.finish_storing(id, result, cx);
            };
            state.stored_key.storing = Some(Self::wait(stored, ANSWER_LIMIT, answer, cx));
        };
        self.enqueue(read_key, store, cx).detach();
    }

    fn finish_storing(
        &mut self,
        id: VaultId,
        result: Result<(), KeyStoreError>,
        cx: &mut Context<Self>,
    ) {
        if !self.stored_key.is_wanted {
            // The user has just chosen something else, which is still being saved.
            return;
        }
        match result {
            Ok(()) => {
                self.stored_key.entry = Entry::Current(id);
                self.stored_key.is_not_stored = false;
                self.forget_left_behind(id);
                if !self.is_kept_open() {
                    self.save_auto_lock(AutoLock::Never, cx).detach();
                }
            }
            Err(error) => {
                let is_kept_open = self.is_kept_open();
                // Then a late answer still counts, and a store that is missing now may
                // have a key of an earlier start.
                let can_wait = matches!(error, KeyStoreError::NoAnswer | KeyStoreError::Missing);
                if !is_kept_open || !can_wait {
                    // An older key may be there, or this one may get there later.
                    self.delete_key(KeyProblem::LeftBehind, cx);
                    self.stored_key.is_wanted = is_kept_open;
                }
                self.stored_key.is_not_stored = true;
                cx.emit(VaultEvent::KeyNotStored);
            }
        }
        cx.notify();
    }

    /// Deletes the key if the store may have one, and tells with `problem` if that
    /// fails.
    fn delete_key(&mut self, problem: KeyProblem, cx: &mut Context<Self>) {
        self.stored_key.is_wanted = false;
        self.stored_key.opening = None;
        self.stored_key.storing = None;
        let (Entry::Current(id) | Entry::Unknown(id)) = self.stored_key.entry else {
            return;
        };
        self.stored_key.entry = Entry::Unknown(id);
        cx.notify();
        if let Some(deletion) = &mut self.stored_key.deletion
            && deletion.id == id
        {
            // Asking again would only start the wait anew.
            deletion.problem = problem;
            if deletion.is_overdue {
                self.stored_key.left_behind = Some((id, problem));
            }
            return;
        }
        let Some(deleted) = StoredKeys::delete(id, cx) else {
            return;
        };
        self.stored_key.deletion = Some(Deletion {
            id,
            problem,
            is_overdue: false,
            _answer: Self::wait(deleted, QUIT_LIMIT, Self::finish_deleting, cx),
        });
    }

    fn finish_deleting(&mut self, result: Result<(), KeyStoreError>, cx: &mut Context<Self>) {
        let Some(deletion) = &mut self.stored_key.deletion else {
            return;
        };
        let (id, problem) = (deletion.id, deletion.problem);
        match (result, problem) {
            // Without a store there is no key either, unless one of an earlier start
            // might still open the Vault.
            (Ok(()), _) | (Err(KeyStoreError::Missing), KeyProblem::LeftBehind) => {
                self.stored_key.deletion = None;
                if self.stored_key.entry == Entry::Unknown(id) {
                    self.stored_key.entry = Entry::None;
                }
                self.forget_left_behind(id);
            }
            (Err(KeyStoreError::NoAnswer), _) if deletion.is_overdue => return,
            (Err(error), _) => {
                tracing::error!("the key is not deleted: {error}");
                match error {
                    KeyStoreError::NoAnswer => deletion.is_overdue = true,
                    _ => self.stored_key.deletion = None,
                }
                self.stored_key.left_behind = Some((id, problem));
                cx.emit(VaultEvent::KeyNotDeleted);
            }
        }
        cx.notify();
    }

    /// The store has no key of this Vault any more that must not be there.
    fn forget_left_behind(&mut self, id: VaultId) {
        let _ = self.stored_key.left_behind.take_if(|(left, _)| *left == id);
    }

    /// Passes the answer on. If it takes longer than `limit`, that is passed on
    /// first, and the answer when it comes after all.
    fn wait<T: 'static>(
        mut answer: Answer<T>,
        limit: Duration,
        pass_on: impl Fn(&mut Self, Result<T, KeyStoreError>, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> Task<()> {
        cx.spawn(async move |state, cx| {
            let in_time = (&mut answer)
                .with_timeout(limit, cx.background_executor())
                .await;
            let answered = match in_time {
                Ok(answered) => answered,
                Err(_) => {
                    let no_answer = Err(KeyStoreError::NoAnswer);
                    // Fails when the state is gone.
                    if state
                        .update(cx, |state, cx| pass_on(state, no_answer, cx))
                        .is_err()
                    {
                        return;
                    }
                    answer.await
                }
            };
            let result = answered.unwrap_or(Err(KeyStoreError::Refused));
            // Fails when the state is gone.
            let _ = state.update(cx, |state, cx| pass_on(state, result, cx));
        })
    }
}
