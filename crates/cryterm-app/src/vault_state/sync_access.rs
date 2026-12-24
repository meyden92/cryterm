//! What the sync needs of the Vault.

use cryterm_sync::{SignInFor, SyncedVault};
use cryterm_sync_protocol::ServerAddress;
use cryterm_vault::{JoinSync, Protection, RecoveryCode, Vault, VaultError};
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
        self.enqueue(
            move |vault| {
                let vault = vault.as_mut().ok_or(VaultError::Missing)?;
                vault.enable_sync(join, &recovery_code)?;
                Ok((vault.contents().clone(), vault.protection()))
            },
            |state, result: Result<_, VaultError>, cx| {
                let (contents, protection) = result?;
                state.protection = Some(protection);
                state.discard_former_key(cx);
                // It may have been locked since the call.
                if state.contents().is_some() {
                    state.set_phase(VaultPhase::Open(Box::new(contents)), cx);
                    cx.emit(VaultEvent::Changed);
                }
                Ok(())
            },
            cx,
        )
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
            let before = vault.contents().clone();
            let result = job(vault);
            if *vault.contents() != before {
                let contents = Box::new(vault.contents().clone());
                // Fails when the state is gone.
                let _ = finished.send(Box::new(move |state, cx| {
                    // It may have been locked since the job was done.
                    if state.contents().is_some() {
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
