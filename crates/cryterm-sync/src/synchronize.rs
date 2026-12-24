//! Keeps the open Vault the same as the one on the Sync Server.

use std::{
    convert::Infallible,
    future,
    time::{Duration, SystemTime},
};

use cryterm_sync_protocol::{
    DeviceInfo, DeviceState, ErrorCode, Event, KeyChange, KeyChanged, OwnDevice, Push, Pushed,
    StoredVault,
};
use cryterm_vault::{OlderState, Protection, SealedError, Vault, VaultError};
use reqwest::Method;
use tokio::{
    select,
    sync::{mpsc, watch},
    time::{Instant, sleep, sleep_until},
};

use crate::{
    ApprovalRequest, Connection, SyncError, Unreachable,
    devices::{fetch_devices, own_id, removal_notice, remove_device},
    surroundings::Surroundings,
};

/// How long the user has to change nothing before a change is sent.
const SEND_DELAY: Duration = Duration::from_millis(500);

/// How long to wait before connecting again. Doubles with every failure.
const FIRST_WAIT: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_secs(60);

/// How long a connection has to last to count as one that works. Something on the way
/// may accept every connection and drop it at once.
const STEADY: Duration = Duration::from_secs(10);

/// Whoever starts over on another device deletes the Vault on the Sync Server, and its
/// successor is there after this time.
const REPLACEMENT_TIME: Duration = Duration::from_secs(5);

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
    /// The Sign-in Service no longer lets the user in.
    SignedOut,
    /// The Sync Server does not know the device any more, such as after an old backup.
    UnknownDevice,
    /// The device has no access to the Vault on the Sync Server, or not its key.
    NeedsApproval {
        /// The Vault there is not the one that is here.
        is_other: bool,
    },
    UpdateApp,
    UpdateServer,
    /// `verified` if a device that this one knows has proved it.
    Removed {
        verified: bool,
    },
    VaultDeleted,
    TooLarge,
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
    devices: watch::Sender<Vec<DeviceInfo>>,
) -> Stopped {
    let surroundings = Surroundings::new();
    let mut sync = Synchronizer {
        vault,
        status,
        approvals,
        devices,
        wait: FIRST_WAIT,
        connected_at: None,
        older: None,
    };
    loop {
        select! {
            reason = sync.run_until_stopped(&mut changed) => return reason,
            // Connects anew, and does not wait for it any longer.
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

/// What the Sync Server lacks.
enum Outgoing {
    KeyChange(KeyChange),
    Push(Push),
}

struct Synchronizer<V> {
    vault: V,
    status: watch::Sender<SyncStatus>,
    approvals: mpsc::Sender<ApprovalRequest>,
    /// What the Sync Server knows of the devices, once it has told.
    devices: watch::Sender<Vec<DeviceInfo>>,
    /// How long to wait after the next failure.
    wait: Duration,
    /// When this connection had exchanged everything for the first time.
    connected_at: Option<Instant>,
    /// What the Sync Server has, if that is an older state than what is here.
    older: Option<OlderState>,
}

impl<V: SyncedVault> Synchronizer<V> {
    /// Connects again and again, but waits longer each time it does not help.
    async fn run_until_stopped(&mut self, changed: &mut watch::Receiver<()>) -> Stopped {
        loop {
            let Err(failure) = self.stay_connected(changed).await;
            let failure = match failure {
                Failure::Stopped(Stopped::Removed { .. }) => self.check_removal().await,
                failure => failure,
            };
            match failure {
                Failure::Stopped(reason) => return reason,
                Failure::Unreachable(reason) => self.set_offline(reason),
                Failure::NotSaved(error) => {
                    tracing::warn!("the vault is not synced: {error}");
                    self.status.send_replace(SyncStatus::NotSaved(error));
                }
            }
            let connected_at = self.connected_at.take();
            if connected_at.is_some_and(|at| at.elapsed() > STEADY) {
                self.wait = FIRST_WAIT;
            }
            // Otherwise all devices would come back at the same moment.
            let random = getrandom::u32().expect("the operating system has randomness");
            let share = f64::from(random) / f64::from(u32::MAX);
            sleep(self.wait.mul_f64(0.5 + share / 2.)).await;
            self.wait = (self.wait * 2).min(LONGEST_WAIT);
        }
    }

    async fn stay_connected(
        &mut self,
        changed: &mut watch::Receiver<()>,
    ) -> Result<Infallible, Failure> {
        let connection = self.run(connect).await??;
        let Err(failure) = self.exchange(&connection, changed).await;
        // A removed device may be what is in the way, and must not keep its access with that.
        let has_answered = !matches!(
            failure,
            Failure::Unreachable(reason) if reason != Unreachable::ServerProblem
        );
        if has_answered {
            // Whatever goes wrong with that as well, the first failure is the one that counts.
            let _ = self.follow_devices(&connection).await;
        }
        Err(failure)
    }

    async fn exchange(
        &mut self,
        connection: &Connection,
        changed: &mut watch::Receiver<()>,
    ) -> Result<Infallible, Failure> {
        // Before fetching, so that no state is missed in between.
        let mut events = match connection.events().await {
            Err(SyncError::Refused(ErrorCode::NotApproved)) => {
                self.create(connection).await?;
                connection.events().await?
            }
            events => events?,
        };
        self.fetch(connection).await?;
        self.finish(connection).await?;

        let mut push_at = None;
        loop {
            let push_time = push_at.unwrap_or_else(Instant::now);
            select! {
                event = events.next() => match event? {
                    Event::Vault { .. } => {
                        self.fetch(connection).await?;
                        // What only this device has goes out with what the user may
                        // be changing at this moment.
                        push_at.get_or_insert_with(|| Instant::now() + SEND_DELAY);
                    }
                    // Nobody has to listen.
                    Event::Approval { device } => {
                        let _ = self.approvals.send(ApprovalRequest { device }).await;
                    }
                    Event::Devices => self.follow_devices(connection).await?,
                },
                Ok(()) = changed.changed() => {
                    push_at = Some(Instant::now() + SEND_DELAY);
                    self.status.send_replace(SyncStatus::Syncing);
                }
                () = sleep_until(push_time), if push_at.is_some() => {
                    push_at = None;
                    self.finish(connection).await?;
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
        let Some(upload) = upload.await? else {
            return Err(Failure::Stopped(self.why_no_access(connection).await?));
        };
        self.status.send_replace(SyncStatus::Syncing);
        // The state can be older than this upload, if the answer to an earlier one
        // was lost. So it is fetched like any other.
        match connection.send(Method::POST, "/vault", Some(&upload)).await {
            Err(SyncError::Refused(ErrorCode::VaultExists)) => {
                Err(Failure::Stopped(self.why_no_access(connection).await?))
            }
            pushed => {
                let _: Pushed = pushed?;
                Ok(())
            }
        }
    }

    async fn why_no_access(&self, connection: &Connection) -> Result<Stopped, Failure> {
        let ask = || connection.send(Method::GET, "/device", None::<&()>);
        let mut device: OwnDevice = ask().await?;
        if device.vault.is_none() {
            sleep(REPLACEMENT_TIME).await;
            device = ask().await?;
        }
        let own = self.run(|vault| Ok(vault.id())).await?;
        Ok(match device.vault {
            None => Stopped::VaultDeleted,
            Some(vault) => Stopped::NeedsApproval {
                is_other: vault != own,
            },
        })
    }

    /// Merges the latest state of the Sync Server into the Vault, unless that is an
    /// older one.
    async fn fetch(&mut self, connection: &Connection) -> Result<(), Failure> {
        self.older = None;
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
            return Ok(());
        };
        self.status.send_replace(SyncStatus::Syncing);
        self.older = self.run(move |vault| vault.take_over(&stored)).await??;
        Ok(())
    }

    /// Sends what the Sync Server lacks. After that, both have the same.
    async fn push(&mut self, connection: &Connection) -> Result<(), Failure> {
        loop {
            let older = self.older.take();
            // Both at once: a device that the user reports as lost in between would go out
            // without the new key that this costs.
            let outgoing = self.run(move |vault| {
                if let Some(key_change) = vault.prepare_key_change(older)? {
                    return Ok(Some(Outgoing::KeyChange(key_change)));
                }
                let push = vault.prepare_push(older.map(|older| older.state))?;
                Ok(push.map(Outgoing::Push))
            });
            let Some(outgoing) = outgoing.await? else {
                break;
            };
            // With one state after another, a removed device could keep this from getting
            // through.
            self.follow_devices(connection).await?;
            self.status.send_replace(SyncStatus::Syncing);
            let pushed = match outgoing {
                Outgoing::KeyChange(key_change) => {
                    let sent = connection.send(Method::POST, "/vault/key", Some(&key_change));
                    let generation = key_change.generation;
                    let changed = |KeyChanged { state, .. }| (state, Some(generation));
                    sent.await.map(changed)
                }
                Outgoing::Push(push) => {
                    let sent = connection.send(Method::PUT, "/vault", Some(&push));
                    sent.await.map(|Pushed { state }| (state, None))
                }
            };
            match pushed {
                Ok((state, new_key)) => {
                    let settle = move |vault: &mut Vault| match new_key {
                        Some(generation) => vault.key_changed(generation, state),
                        None => vault.pushed(state),
                    };
                    self.run(settle).await?;
                    break;
                }
                // Another device was faster.
                Err(SyncError::Refused(ErrorCode::Stale)) => self.fetch(connection).await?,
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    /// Leaves nothing to do on the Sync Server. Whoever quits the app waits for that, so a
    /// removed device has lost its access by then.
    async fn finish(&mut self, connection: &Connection) -> Result<(), Failure> {
        self.push(connection).await?;
        self.follow_devices(connection).await?;
        self.connected_at.get_or_insert_with(Instant::now);
        let at = SystemTime::now();
        self.status.send_replace(SyncStatus::UpToDate { at });
        Ok(())
    }

    /// Takes the access from every device that counts as removed in the Vault. Usually that
    /// was just now, but something may have come in between, or the server has got an old
    /// backup.
    async fn follow_devices(&self, connection: &Connection) -> Result<(), Failure> {
        let known = fetch_devices(connection).await?;
        self.devices.send_replace(known.clone());
        let notices = self.run(move |vault| {
            let own = own_id(vault)?;
            let removed = |id| {
                let mut devices = vault.contents().devices.iter();
                devices.any(|device| device.id == id && device.removed.is_some())
            };
            let left = known.iter().filter(|device| {
                // It learns from the server that it has been removed itself.
                device.id != own && device.state != DeviceState::Removed && removed(device.id)
            });
            left.map(|device| Ok((device.id, removal_notice(vault, device.id)?)))
                .collect::<Result<Vec<_>, _>>()
        });
        for (removed, notice) in notices.await? {
            remove_device(connection, removed, &notice).await?;
            self.devices.send_modify(|devices| {
                for device in devices.iter_mut().filter(|device| device.id == removed) {
                    device.state = DeviceState::Removed;
                }
            });
        }
        Ok(())
    }

    /// The Sync Server says that this device was removed. Whether another device has really
    /// done that decides about the Vault here.
    async fn check_removal(&self) -> Failure {
        let check = async || -> Result<bool, Failure> {
            let connection = self.run(connect).await??;
            let own: OwnDevice = connection.send(Method::GET, "/device", None::<&()>).await?;
            let accepts = move |vault: &mut Vault| {
                let notice = own.notice.as_ref();
                Ok(notice.is_some_and(|notice| vault.accepts_removal(notice)))
            };
            self.run(accepts).await
        };
        match check().await {
            Ok(verified) => Failure::Stopped(Stopped::Removed { verified }),
            Err(failure) => failure,
        }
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
pub fn connect(vault: &mut Vault) -> Result<Result<Connection, SyncError>, VaultError> {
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
            SyncError::Refused(ErrorCode::SignedOut) => Stopped::SignedOut,
            SyncError::Refused(ErrorCode::UnknownDevice) => Stopped::UnknownDevice,
            SyncError::Refused(ErrorCode::Removed) => Stopped::Removed { verified: false },
            SyncError::Refused(ErrorCode::NoVault) => Stopped::VaultDeleted,
            SyncError::Refused(ErrorCode::TooLarge) => Stopped::TooLarge,
            // Such as a network that shows a page of its own until one signs in. A device
            // that has just lost its access learns why when it connects again.
            _ => return Self::Unreachable(Unreachable::ServerProblem),
        })
    }
}

impl From<SealedError> for Failure {
    fn from(error: SealedError) -> Self {
        match error {
            SealedError::OtherKey => Self::Stopped(Stopped::NeedsApproval { is_other: false }),
            SealedError::NewerVersion => Self::Stopped(Stopped::UpdateApp),
            SealedError::Damaged => Self::Unreachable(Unreachable::ServerProblem),
        }
    }
}
