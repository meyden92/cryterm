//! Opening the Vault with Quick Unlock: its key lies beside it, in an envelope
//! that the system opens only for the user.

use std::time::{Duration, SystemTime};

use cryterm_sync_protocol::UnlockSecret;
use cryterm_vault::{Password, Protection, Vault, VaultError, VaultId, VaultKey};
use gpui_kit::{Context, Task};

use super::{
    OTHER_SECRET, OpenedVault, VaultPhase, VaultState, explain, note_entered_password, reveal,
};
use crate::quick_unlock::{
    Asked, Availability, QuickUnlockError, QuickUnlocker, delete_envelope, read_envelope,
    write_envelope,
};

/// How long Quick Unlock works after the Master Password was entered.
const PASSWORD_INTERVAL: Duration = Duration::from_secs(14 * 24 * 60 * 60);

/// Why Quick Unlock has not opened the Vault.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QuickUnlockProblem {
    PasswordDue,
    /// The Master Password was entered in the future.
    ClockSetBack,
    /// It is off now, because the envelope never opens this Vault again.
    Invalidated,
    Unavailable,
    Failed,
}

impl QuickUnlockProblem {
    /// Writes to the log what the system says about it.
    fn of(error: QuickUnlockError) -> Option<Self> {
        match error {
            QuickUnlockError::Cancelled => None,
            QuickUnlockError::Invalidated => Some(Self::Invalidated),
            QuickUnlockError::Unavailable => Some(Self::Unavailable),
            QuickUnlockError::Failed(_) => {
                tracing::warn!("quick unlock: {error}");
                Some(Self::Failed)
            }
        }
    }

    /// In words for the user.
    pub fn explain(self, is_synced: bool) -> &'static str {
        match self {
            Self::PasswordDue => {
                "You last entered your master password more than 14 days ago. Enter it now, then \
                 Quick Unlock works again."
            }
            Self::ClockSetBack => {
                "The clock of this computer is behind the time at which you last entered your \
                 master password. Enter it now, then Quick Unlock works again."
            }
            Self::Invalidated if is_synced => {
                "Quick Unlock is off now, because the fingerprints on this device have changed or \
                 its file no longer fits the vault. Sign in to unlock the vault. After that, you \
                 can switch Quick Unlock on again in the settings."
            }
            Self::Invalidated => {
                "Quick Unlock is off now, because the fingerprints on this device have changed or \
                 its file no longer fits the vault. Enter your master password. After that, you \
                 can switch Quick Unlock on again in the settings."
            }
            Self::Unavailable => {
                "Quick Unlock cannot be used now, for example because the lid is closed or a \
                 fingerprint was wrong too often."
            }
            Self::Failed => "Quick Unlock has failed.",
        }
    }
}

/// Shows that it is the user who switches Quick Unlock on.
pub(crate) enum Proof {
    Password(Password),
    /// The user has just signed in.
    SignIn(UnlockSecret),
}

/// Why the Vault stays locked although the user has confirmed.
enum Refusal {
    Problem(QuickUnlockProblem),
    Vault(VaultError),
}

#[derive(Default)]
pub(super) struct QuickUnlockState {
    /// When it was last looked at. `None` until the system has answered once.
    availability: Option<Availability>,
    /// The one in the file. `None` while Quick Unlock is off.
    envelope: Option<Vec<u8>>,
    /// The question that is open, and the task that waits for the answer. Without this,
    /// the dialog closes and an answer counts no more.
    asking: Option<(Asked, Task<()>)>,
    problem: Option<QuickUnlockProblem>,
    /// It was on until its envelope became useless.
    is_offered: bool,
}

impl VaultState {
    /// `None` until it is known.
    pub(crate) fn quick_unlock_availability(&self) -> Option<Availability> {
        self.quick_unlock.availability
    }

    pub(crate) fn has_quick_unlock(&self) -> bool {
        self.quick_unlock.envelope.is_some()
    }

    /// Whether the user can still open the locked Vault in the dialog of the system.
    /// Meanwhile everything else can be done with it as well.
    pub(crate) fn is_asking_for_quick_unlock(&self) -> bool {
        self.quick_unlock.asking.is_some() && matches!(self.phase, VaultPhase::Locked(_))
    }

    /// Whether the user can be asked. The key in the credential store comes first.
    pub(crate) fn is_ready_for_quick_unlock(&self) -> bool {
        self.has_quick_unlock()
            && self.quick_unlock.asking.is_none()
            && matches!(self.phase, VaultPhase::Locked(_))
            && !self.is_asking_for_key()
    }

    pub(crate) fn quick_unlock_problem(&self) -> Option<QuickUnlockProblem> {
        self.quick_unlock.problem
    }

    /// Whether to offer the user to switch it on again.
    pub(crate) fn is_quick_unlock_offered(&self) -> bool {
        self.quick_unlock.is_offered
    }

    pub(crate) fn dismiss_quick_unlock_offer(&mut self, cx: &mut Context<Self>) {
        self.quick_unlock.is_offered = false;
        cx.notify();
    }

    /// Finds out whether Quick Unlock is on for the Vault in the folder.
    pub(super) fn find_quick_unlock(&mut self, vault: VaultId, cx: &mut Context<Self>) {
        let read = move |state: &mut Self, availability, cx: &mut Context<Self>| {
            if availability == Availability::Unsupported {
                return;
            }
            let dir = state.dir.clone();
            let finish = |state: &mut Self, envelope, cx: &mut Context<Self>| {
                state.quick_unlock.envelope = envelope;
                cx.notify();
            };
            state
                .enqueue(move |_| read_envelope(&dir, vault), finish, cx)
                .detach();
        };
        Self::check_availability(read, cx);
    }

    /// Looks again whether Quick Unlock can be used, which the user can change.
    pub(crate) fn check_quick_unlock(&mut self, cx: &mut Context<Self>) {
        Self::check_availability(|_, _, _| (), cx);
    }

    /// Nothing else waits for the system, which may take forever.
    fn check_availability(
        then: impl FnOnce(&mut Self, Availability, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(unlocker) = cx.try_global::<QuickUnlocker>() else {
            return;
        };
        let checked = unlocker.check();
        cx.spawn(async move |state, cx| {
            // Fails when the check has crashed.
            let Ok(availability) = checked.await else {
                return;
            };
            // Fails when the state is gone.
            let _ = state.update(cx, |state, cx| {
                state.quick_unlock.availability = Some(availability);
                then(state, availability, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Switches Quick Unlock on for the open Vault, or tells the user why not.
    pub(crate) fn switch_on_quick_unlock(
        &mut self,
        proof: Proof,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        let system = QuickUnlocker::system(cx);
        let switch_on = move |vault: &mut Option<Vault>| {
            let vault = vault.as_mut().ok_or(explain(VaultError::Missing))?;
            match &proof {
                Proof::Password(password) => {
                    if !vault.verify_password(password).map_err(explain)? {
                        return Err(explain(VaultError::WrongSecret));
                    }
                }
                Proof::SignIn(secret) => {
                    if !vault.verify_unlock_secret(secret).map_err(explain)? {
                        return Err(OTHER_SECRET.to_owned());
                    }
                }
            }
            let sealed = match system {
                Some(system) => system.seal(vault.key()),
                None => Err(QuickUnlockError::Unavailable),
            };
            let envelope = sealed.map_err(|error| {
                let problem = QuickUnlockProblem::of(error);
                let problem = problem.unwrap_or(QuickUnlockProblem::Failed);
                problem
                    .explain(vault.protection() != Protection::Password)
                    .to_owned()
            })?;
            write_envelope(vault, &envelope).map_err(|error| {
                tracing::error!("the file of quick unlock is not written: {error}");
                "The file of Quick Unlock cannot be written.".to_owned()
            })?;
            if let Proof::Password(_) = proof {
                note_entered_password(vault);
            }
            Ok((vault.contents().clone(), envelope))
        };
        let finish = |state: &mut Self, result, cx: &mut Context<Self>| {
            let (contents, envelope) = result?;
            state.quick_unlock.envelope = Some(envelope);
            state.quick_unlock.is_offered = false;
            // It may have been locked since the call.
            if state.contents().is_some() {
                state.set_phase(VaultPhase::Open(Box::new(contents)), cx);
            }
            cx.notify();
            Ok(())
        };
        self.enqueue(switch_on, finish, cx)
    }

    /// Stays on if the file cannot be deleted.
    pub(crate) fn switch_off_quick_unlock(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        let dir = self.dir.clone();
        let finish = |state: &mut Self, result, cx: &mut Context<Self>| {
            if let Err(error) = result {
                tracing::error!("the file of quick unlock is not deleted: {error}");
                return Err("The file of Quick Unlock cannot be deleted.".to_owned());
            }
            state.quick_unlock.envelope = None;
            state.stop_asking_for_quick_unlock(cx);
            Ok(())
        };
        self.enqueue(move |_| delete_envelope(&dir), finish, cx)
    }

    /// Asks the user in a dialog of the system. Whoever opens, locks or replaces the
    /// Vault meanwhile calls that off.
    pub(crate) fn ask_for_quick_unlock(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.phase, VaultPhase::Locked(_)) || self.quick_unlock.asking.is_some() {
            return;
        }
        let Some(envelope) = self.quick_unlock.envelope.clone() else {
            return;
        };
        let Some(unlocker) = cx.try_global::<QuickUnlocker>() else {
            return;
        };
        let (asked, answered) = unlocker.open(envelope);
        self.quick_unlock.problem = None;
        let follow = cx.spawn(async move |state, cx| {
            let no_answer = || Err(QuickUnlockError::Failed("no answer".to_owned()));
            let mut answer = Some(answered.await.unwrap_or_else(|_| no_answer()));
            // Fails when the state is gone.
            while let Ok(Some(others)) =
                state.update(cx, |state, cx| state.follow_answer(&mut answer, cx))
            {
                others.await;
            }
        });
        self.quick_unlock.asking = Some((asked, follow));
        cx.notify();
    }

    /// While something else is being tried with the Vault, such as a password, this
    /// returns what to wait for. If that opens the Vault, the answer counts no more.
    fn follow_answer(
        &mut self,
        answer: &mut Option<Result<VaultKey, QuickUnlockError>>,
        cx: &mut Context<Self>,
    ) -> Option<Task<()>> {
        if matches!(self.phase, VaultPhase::Busy) {
            return Some(self.enqueue(|_| (), |_, (), _| (), cx));
        }
        // Drops the task that runs this.
        self.quick_unlock.asking = None;
        match answer.take()? {
            Ok(key) => self.unlock_with_quick_unlock(key, cx),
            Err(error) => self.tell_problem(QuickUnlockProblem::of(error), cx),
        }
        None
    }

    fn unlock_with_quick_unlock(&mut self, key: VaultKey, cx: &mut Context<Self>) {
        self.set_busy(cx);
        let dir = self.dir.clone();
        let unconfirmed_code = self.unconfirmed_code.clone();
        let unlock = move |vault: &mut Option<Vault>| {
            let opened = Vault::unlock_with_key(&dir, &key).map_err(|error| match error {
                VaultError::WrongSecret => Refusal::Problem(QuickUnlockProblem::Invalidated),
                error => Refusal::Vault(error),
            })?;
            // Without a password nobody can forget it, and the server may be gone.
            if opened.protection() == Protection::Password {
                let entered_at = opened.contents().settings.password_entered_at;
                if let Some(problem) = why_password_is_due(entered_at, SystemTime::now()) {
                    return Err(Refusal::Problem(problem));
                }
            }
            let opened = vault.insert(opened);
            let code = reveal(&unconfirmed_code, opened);
            Ok(OpenedVault::new(opened, code))
        };
        self.enqueue(unlock, Self::finish_quick_unlock, cx).detach();
    }

    fn finish_quick_unlock(
        &mut self,
        result: Result<OpenedVault, Refusal>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(opened) => self.open(opened, cx),
            Err(Refusal::Vault(error)) => self.set_phase(VaultPhase::Locked(Some(error)), cx),
            Err(Refusal::Problem(problem)) => {
                self.set_phase(VaultPhase::Locked(None), cx);
                self.tell_problem(Some(problem), cx);
            }
        }
    }

    fn tell_problem(&mut self, problem: Option<QuickUnlockProblem>, cx: &mut Context<Self>) {
        self.quick_unlock.problem = problem;
        if problem == Some(QuickUnlockProblem::Invalidated) {
            self.delete_useless_envelope(cx);
        }
        cx.notify();
    }

    /// Closes the dialog of the system if it is still open. Its answer counts no more.
    pub(crate) fn stop_asking_for_quick_unlock(&mut self, cx: &mut Context<Self>) {
        self.quick_unlock.asking = None;
        cx.notify();
    }

    /// The Vault is open, in whatever way.
    pub(super) fn end_quick_unlock(&mut self, cx: &mut Context<Self>) {
        self.quick_unlock.problem = None;
        self.stop_asking_for_quick_unlock(cx);
    }

    /// See [`Self::discard_former_key`] and [`Self::lock_out`].
    pub(super) fn discard_quick_unlock(&mut self, cx: &mut Context<Self>) {
        self.end_quick_unlock(cx);
        if self.has_quick_unlock() {
            self.quick_unlock.is_offered = true;
        } else if self.contents().is_some() && self.quick_unlock.availability.is_some() {
            // It is off, but the user may be switching it on with the new password.
            return;
        }
        // Nobody has looked for the envelope of a damaged Vault, or not yet because the
        // system does not answer.
        self.delete_useless_envelope(cx);
    }

    /// If that fails, it opens nothing all the same once the key is replaced or this device
    /// is locked out.
    fn delete_useless_envelope(&mut self, cx: &mut Context<Self>) {
        self.quick_unlock.envelope = None;
        let dir = self.dir.clone();
        let delete = move |_: &mut Option<Vault>| {
            if let Err(error) = delete_envelope(&dir) {
                tracing::warn!("the old file of quick unlock is not deleted: {error}");
            }
        };
        self.enqueue(delete, |_, (), _| (), cx).detach();
    }
}

/// `None` if the Master Password was entered recently enough.
fn why_password_is_due(entered_at: SystemTime, now: SystemTime) -> Option<QuickUnlockProblem> {
    match now.duration_since(entered_at) {
        Err(_) => Some(QuickUnlockProblem::ClockSetBack),
        Ok(passed) if passed > PASSWORD_INTERVAL => Some(QuickUnlockProblem::PasswordDue),
        Ok(_) => None,
    }
}
