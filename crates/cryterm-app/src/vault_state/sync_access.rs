//! What the sync needs of the Vault.

use std::path::Path;

use cryterm_sync::{SignInFor, SyncedVault};
use cryterm_sync_protocol::{DeviceId, DeviceToken, ServerAddress};
use cryterm_vault::{
    DeviceKeys, JoinSync, JoinedKey, KdfCost, Password, Protection, RecoveryCode, Vault, VaultError,
};
use gpui_kit::{App, AppContext, Context, Entity, Task};
use tokio::sync::{mpsc, oneshot};

use super::{Finish, VaultEvent, VaultPhase, VaultState};
use crate::{background::QueueHandle, sign_in_view::SignInView};

impl VaultState {
    /// The Sync Server of the Vault, also while it is locked. `None` if it is not
    /// synced.
    pub(crate) fn sync_server(&self) -> Option<&ServerAddress> {
        match self.protection.as_ref()? {
            Protection::Password => None,
            Protection::SignIn { server, .. } => Some(server),
        }
    }

    /// What this device is called on the Sync Server. `None` if the Vault is not synced.
    pub(crate) fn own_device(&self) -> Option<DeviceId> {
        match self.protection.as_ref()? {
            Protection::Password => None,
            Protection::SignIn { device, .. } => Some(*device),
        }
    }

    /// Signs in for what opens the Vault, also while it is locked. `None` if it is not
    /// synced.
    pub(crate) fn sign_in(&self, cx: &mut App) -> Option<Entity<SignInView>> {
        match self.protection.as_ref()? {
            Protection::Password => None,
            Protection::SignIn { server, device } => {
                let (server, id) = (server.clone(), *device);
                Some(cx.new(|cx| SignInView::new(server, SignInFor::Unlocking { id }, cx)))
            }
        }
    }

    /// Turns the sync on. The user has written the Recovery Code down before.
    /// `Missing` unless the Vault is open.
    pub(crate) fn enable_sync(
        &mut self,
        join: JoinSync,
        recovery_code: RecoveryCode,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        if self.contents().is_none() {
            return Task::ready(Err(VaultError::Missing));
        }
        self.sync_with(move |vault| vault.enable_sync(join, &recovery_code), cx)
    }

    /// Makes this another device of the same Vault, because the Sync Server does not know it
    /// any more.
    pub(crate) fn register_again(
        &mut self,
        keys: DeviceKeys,
        token: DeviceToken,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.sync_with(move |vault| vault.register_again(keys, token), cx)
    }

    /// Runs `change`, after which the open Vault is synced and can have a new key.
    fn sync_with(
        &mut self,
        change: impl FnOnce(&mut Vault) -> Result<(), VaultError> + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.enqueue(
            |vault| {
                let vault = vault.as_mut().ok_or(VaultError::Missing)?;
                let former = vault.key().clone();
                change(vault)?;
                let has_new_key = vault.key().as_bytes() != former.as_bytes();
                Ok((
                    vault.id(),
                    vault.contents().clone(),
                    vault.protection(),
                    has_new_key,
                ))
            },
            |state, result: Result<_, VaultError>, cx| {
                let (id, contents, protection, has_new_key) = result?;
                state.protection = Some(protection);
                if state.last_open.replace(id) != Some(id) {
                    state.delete_key_of_former_id(cx);
                }
                if has_new_key {
                    state.discard_former_key(cx);
                }
                // It may have been locked since the call.
                if state.contents().is_some() {
                    if has_new_key {
                        state.code_to_show = contents.unconfirmed_recovery_code.clone();
                    }
                    state.set_phase(VaultPhase::Open(Box::new(contents)), cx);
                    cx.emit(VaultEvent::Changed);
                }
                Ok(())
            },
            cx,
        )
    }

    /// Puts this device into the sync of a Vault whose key it has got. If there is a
    /// Vault here, it has to be open, and what is in it stays.
    pub(crate) fn join_sync(
        &mut self,
        join: JoinSync,
        joined: JoinedKey,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        match self.phase {
            VaultPhase::Open(_) => {}
            VaultPhase::Missing => {
                let create = |dir: &Path| Ok((Vault::create_joined(dir, join, joined)?, None));
                return self.open_new_vault(create, cx);
            }
            VaultPhase::Locked(_) | VaultPhase::Busy => {
                return Task::ready(Err(VaultError::Missing));
            }
        }
        self.sync_with(move |vault| vault.join_sync(join, joined), cx)
    }

    /// Turns the sync off, but only here: the Sync Server does not hear of it. After that,
    /// the window shows the new Recovery Code like after [`Self::change_password`].
    pub(crate) fn disable_sync(
        &mut self,
        password: Password,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let disable = move |vault: &mut Vault| vault.disable_sync(&password, KdfCost::calibrate());
        self.set_password(disable, cx)
    }

    /// What this device needs to join the sync of the open Vault once more.
    pub(crate) fn join_again(&self) -> Option<JoinSync> {
        self.contents()?.join_again(self.protection.as_ref()?)
    }

    pub(crate) fn access(&self, cx: &mut Context<Self>) -> VaultAccess {
        VaultAccess {
            jobs: self.jobs.handle(cx),
            finished: self.finished.clone(),
        }
    }
}

/// Lets the sync work with the open Vault from any thread. What it changes is not
/// from the user, so no event tells about it.
#[derive(Clone)]
pub(crate) struct VaultAccess {
    jobs: QueueHandle<Option<Vault>>,
    finished: mpsc::UnboundedSender<Finish>,
}

impl SyncedVault for VaultAccess {
    async fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Vault) -> Result<T, VaultError> + Send + 'static,
    ) -> Result<T, VaultError> {
        let (answer, answered) = oneshot::channel();
        let finished = self.finished.clone();
        self.jobs.push(move |vault| {
            let Some(vault) = vault else {
                return;
            };
            let (before, former) = (vault.contents().clone(), vault.generation());
            let result = job(vault);
            if *vault.contents() != before {
                let contents = Box::new(vault.contents().clone());
                let has_new_key = vault.generation() != former;
                // Fails when the state is gone.
                let _ = finished.send(Box::new(move |state, cx| {
                    if has_new_key {
                        state.discard_former_key(cx);
                    }
                    // It may have been locked since the job was done.
                    if state.contents().is_some() {
                        if has_new_key {
                            state.code_to_show = contents.unconfirmed_recovery_code.clone();
                        }
                        state.set_phase(VaultPhase::Open(contents), cx);
                    }
                }));
            }
            // Nobody has to wait for the answer.
            let _ = answer.send(result);
        });
        // Dropped without an answer if the Vault is locked or gone.
        answered.await.unwrap_or(Err(VaultError::Missing))
    }
}
