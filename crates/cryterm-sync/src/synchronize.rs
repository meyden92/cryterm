//! Keeps the open Vault the same as the one on the Sync Server.

use std::{
    convert::Infallible,
    future,
    time::{Duration, SystemTime},
};

use cryterm_sync_protocol::{DeviceId, ErrorCode, Event, Pushed, StateId, StoredVault};
use cryterm_vault::{Protection, Relation, SealedError, Vault, VaultError};
use reqwest::Method;
use tokio::{
    select,
    sync::{mpsc, watch},
    time::{Instant, sleep, sleep_until},
};

use crate::{Connection, SyncError, Unreachable, surroundings::Surroundings};

/// How long the user has to change nothing before a change is sent.
const SEND_DELAY: Duration = Duration::from_millis(500);

/// How long to wait before connecting again. Doubles with every failure.
const FIRST_WAIT: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_secs(60);

/// How long a connection has to last to count as one that works. Something on the way
/// may accept every connection and drop it at once.
const STEADY: Duration = Duration::from_secs(10);

/// Access to the open Vault.
pub trait SyncedVault: Clone + Send + Sync + 'static {
    /// Runs `job` where it may block. `VaultError::Missing` if the Vault has
    /// locked meanwhile.
    fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Vault) -> Result<T, VaultError> + Send + 'static,
    ) -> impl Future<Output = Result<T, VaultError>> + Send;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncStatus {
    Syncing,
    UpToDate {
        at: SystemTime,
    },
    Offline {
        since: SystemTime,
        reason: Unreachable,
    },
    /// Such as when the drive is full. It keeps trying.
    NotSaved(VaultError),
}

/// Why the sync cannot go on without the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stopped {
    /// The Sign-in Service no longer lets the user in, or the Sync Server does
    /// not know the device any more.
    SignedOut,
    /// The device has no access to the Vault on the Sync Server, or not its key.
    NeedsApproval,
    UpdateApp,
    UpdateServer,
    /// `verified` if a device that this one knows has proved it.
    Removed {
        verified: bool,
    },
    VaultDeleted,
    TooLarge,
}

/// Another device of the user waits for its Device Approval.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ApprovalRequest {
    pub device: DeviceId,
}

/// Exchanges the changes of the open Vault with the Sync Server, and creates the
/// Vault there if this device is the first. Runs until it is dropped or cannot
/// go on. Nothing but the network happens on the runtime it runs on.
///
/// `changed` tells about every change that does not come from here.
pub async fn synchronize(
    vault: impl SyncedVault,
    mut changed: watch::Receiver<()>,
    status: watch::Sender<SyncStatus>,
    approvals: mpsc::Sender<ApprovalRequest>,
) -> Stopped {
    let surroundings = Surroundings::new();
    let mut sync = Synchronizer {
        vault,
        status,
        approvals,
        wait: FIRST_WAIT,
        connected_at: None,
    };
    loop {
        let failure = select! {
            Err(failure) = sync.stay_connected(&mut changed, &surroundings) => failure,
            () = surroundings.changed() => {
                sync.wait = FIRST_WAIT;
                continue;
            }
        };
        match failure {
            Failure::Stopped(reason) => return reason,
            Failure::Unreachable(reason) => sync.set_offline(reason),
            Failure::NotSaved(error) => {
                tracing::warn!("the vault is not synced: {error}");
                sync.status.send_replace(SyncStatus::NotSaved(error));
            }
        }
        let connected_at = sync.connected_at.take();
        if connected_at.is_some_and(|at| at.elapsed() > STEADY) {
            sync.wait = FIRST_WAIT;
        }
        // Otherwise all devices would come back at the same moment.
        let random = getrandom::u32().expect("the operating system has randomness");
        let share = f64::from(random) / f64::from(u32::MAX);
        select! {
            () = sleep(sync.wait.mul_f64(0.5 + share / 2.)) => {
                sync.wait = (sync.wait * 2).min(LONGEST_WAIT);
            }
            () = surroundings.changed() => sync.wait = FIRST_WAIT,
        }
    }
}

/// What ends a connection.
enum Failure {
    Unreachable(Unreachable),
    NotSaved(VaultError),
    Stopped(Stopped),
}

struct Synchronizer<V> {
    vault: V,
    status: watch::Sender<SyncStatus>,
    approvals: mpsc::Sender<ApprovalRequest>,
    /// How long to wait after the next failure.
    wait: Duration,
    /// When this connection had exchanged everything for the first time.
    connected_at: Option<Instant>,
}

impl<V: SyncedVault> Synchronizer<V> {
    async fn stay_connected(
        &mut self,
        changed: &mut watch::Receiver<()>,
        surroundings: &Surroundings,
    ) -> Result<Infallible, Failure> {
        let connection = self.run(connect).await??;
        // Before fetching, so that no state is missed in between.
        let mut events = match connection.events().await {
            Err(SyncError::Refused(ErrorCode::NotApproved)) => {
                self.create(&connection).await?;
                connection.events().await?
            }
            events => events?,
        };
        surroundings.set_peer(events.peer());
        let ancestor = self.fetch(&connection).await?;
        self.push(&connection, ancestor).await?;

        let mut push_at = None;
        loop {
            let push_time = push_at.unwrap_or_else(Instant::now);
            select! {
                event = events.next() => match event? {
                    Event::Vault { .. } => {
                        let ancestor = self.fetch(&connection).await?;
                        // Otherwise the user is still changing something.
                        if push_at.is_none() && matches!(changed.has_changed(), Ok(false)) {
                            self.push(&connection, ancestor).await?;
                        }
                    }
                    // Nobody has to listen.
                    Event::Approval { device } => {
                        let _ = self.approvals.send(ApprovalRequest { device }).await;
                    }
                    Event::Devices => {}
                },
                Ok(()) = changed.changed() => {
                    push_at = Some(Instant::now() + SEND_DELAY);
                    self.status.send_replace(SyncStatus::Syncing);
                }
                () = sleep_until(push_time), if push_at.is_some() => {
                    push_at = None;
                    self.push(&connection, None).await?;
                }
            }
        }
    }

    /// Creates the Vault on the Sync Server, which approves this device as the
    /// first one.
    async fn create(&self, connection: &Connection) -> Result<(), Failure> {
        let upload = self.run(|vault| {
            let contents = vault.contents();
            let sync = contents.sync.as_ref();
            // Otherwise it has joined a Vault or has had one there before.
            let is_first = contents.recovery.is_some() && sync.is_some_and(|it| it.base.is_none());
            is_first.then(|| vault.prepare_upload()).transpose()
        });
        let upload = upload.await?;
        let upload = upload.ok_or(Failure::Stopped(Stopped::NeedsApproval))?;
        self.status.send_replace(SyncStatus::Syncing);
        // The state can be older than this upload, if the answer to an earlier one
        // was lost. So it is fetched like any other.
        let _: Pushed = connection
            .send(Method::POST, "/vault", Some(&upload))
            .await?;
        Ok(())
    }

    /// Merges the latest state of the Sync Server into the Vault. If that is an older
    /// one, it returns which, and the Vault stays as it is.
    async fn fetch(&self, connection: &Connection) -> Result<Option<StateId>, Failure> {
        let base = self.run(|vault| {
            let sync = vault.contents().sync.as_ref();
            Ok(sync.and_then(|sync| Some(sync.base.as_ref()?.state)))
        });
        let path = match base.await? {
            Some(state) => format!("/vault?known={state}"),
            None => "/vault".to_owned(),
        };
        let stored: Option<StoredVault> = connection.send(Method::GET, &path, None::<&()>).await?;
        let Some(stored) = stored else {
            return Ok(None);
        };
        self.status.send_replace(SyncStatus::Syncing);
        let ancestor = self.run(move |vault| {
            let server = match vault.open_shared(&stored) {
                Ok(server) => server,
                Err(error) => return Ok(Err(error)),
            };
            if vault.relation(&server) == Relation::Ancestor {
                return Ok(Ok(Some(stored.state)));
            }
            match vault.accept(stored.state, server) {
                Ok(()) => Ok(Ok(None)),
                // Not of the file here, but of what has come.
                Err(VaultError::Damaged) => Ok(Err(SealedError::Damaged)),
                Err(error) => Err(error),
            }
        });
        Ok(ancestor.await??)
    }

    /// Sends what the Sync Server lacks. After that, both have the same. `ancestor` is
    /// what [`Self::fetch`] has returned.
    async fn push(
        &mut self,
        connection: &Connection,
        mut ancestor: Option<StateId>,
    ) -> Result<(), Failure> {
        while let Some(push) = self.run(move |it| it.prepare_push(ancestor)).await? {
            self.status.send_replace(SyncStatus::Syncing);
            match connection.send(Method::PUT, "/vault", Some(&push)).await {
                Ok(Pushed { state }) => {
                    self.run(move |vault| vault.pushed(state)).await?;
                    break;
                }
                // Another device was faster.
                Err(SyncError::Refused(ErrorCode::Stale)) => {
                    ancestor = self.fetch(connection).await?;
                }
                Err(error) => return Err(error.into()),
            }
        }
        self.connected_at.get_or_insert_with(Instant::now);
        let at = SystemTime::now();
        self.status.send_replace(SyncStatus::UpToDate { at });
        Ok(())
    }

    async fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Vault) -> Result<T, VaultError> + Send + 'static,
    ) -> Result<T, Failure> {
        match self.vault.run(job).await {
            Ok(result) => Ok(result),
            // It is locked, so whoever has started this is about to drop it.
            Err(VaultError::Missing) => future::pending().await,
            Err(VaultError::TooLargeToSync) => Err(Failure::Stopped(Stopped::TooLarge)),
            Err(error) => Err(Failure::NotSaved(error)),
        }
    }

    fn set_offline(&self, reason: Unreachable) {
        self.status.send_modify(|status| {
            let since = match *status {
                SyncStatus::Offline { since, .. } => since,
                _ => SystemTime::now(),
            };
            *status = SyncStatus::Offline { since, reason };
        });
    }
}

/// Here, because it may read the certificates of the system, which blocks.
fn connect(vault: &mut Vault) -> Result<Result<Connection, SyncError>, VaultError> {
    let sync = vault.contents().sync.as_ref();
    match (vault.protection(), sync) {
        (Protection::SignIn { server, .. }, Some(sync)) => {
            Ok(Connection::new(server, sync.token.clone()))
        }
        _ => Err(VaultError::WrongKind),
    }
}

impl From<SyncError> for Failure {
    fn from(error: SyncError) -> Self {
        Self::Stopped(match error {
            SyncError::Unreachable(reason) => return Self::Unreachable(reason),
            SyncError::UpdateApp => Stopped::UpdateApp,
            SyncError::UpdateServer => Stopped::UpdateServer,
            SyncError::Refused(ErrorCode::SignedOut | ErrorCode::UnknownDevice) => {
                Stopped::SignedOut
            }
            SyncError::Refused(ErrorCode::NotApproved | ErrorCode::VaultExists) => {
                Stopped::NeedsApproval
            }
            SyncError::Refused(ErrorCode::Removed) => Stopped::Removed { verified: false },
            SyncError::Refused(ErrorCode::NoVault) => Stopped::VaultDeleted,
            SyncError::Refused(ErrorCode::TooLarge) => Stopped::TooLarge,
            // Such as a network that shows a page of its own until one signs in.
            _ => return Self::Unreachable(Unreachable::ServerProblem),
        })
    }
}

impl From<SealedError> for Failure {
    fn from(error: SealedError) -> Self {
        match error {
            SealedError::OtherKey => Self::Stopped(Stopped::NeedsApproval),
            SealedError::NewerVersion => Self::Stopped(Stopped::UpdateApp),
            SealedError::Damaged => Self::Unreachable(Unreachable::ServerProblem),
        }
    }
}
