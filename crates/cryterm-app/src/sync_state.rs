use cryterm_sync::{
    APPROVAL_LIFETIME, ApprovalRequest, Connection, Stopped, SyncError, SyncStatus, is_open,
    list_devices, remove_unknown_device, sign_off, start_over, synchronize,
};
use cryterm_sync_protocol::{DeviceId, DeviceInfo};
use cryterm_vault::{Contents, Password, RemovalKind, Vault, VaultError};
use gpui_kit::{Context, Entity, EventEmitter, Subscription, Task};
use tokio::{
    select,
    sync::{mpsc, oneshot, watch},
};

use crate::{VaultEvent, VaultState, background::SYNC_QUIT_LIMIT, runtime};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncEvent {
    StatusChanged,
    /// The sync does not go on without the user.
    Stopped(Stopped),
}

/// Keeps the Vault in sync while it is open, if the user has turned that on.
pub struct SyncState {
    vault: Entity<VaultState>,
    /// Tells about what the user changes.
    changed: watch::Sender<()>,
    /// While the synced Vault is open.
    running: Option<Running>,
    /// While this device leaves the sync.
    leaving: Option<Task<()>>,
    /// Whether the Sync Server still knows this device after the user has turned the sync off.
    is_still_known: bool,
    _subscriptions: [Subscription; 2],
}

struct Running {
    status: SyncStatus,
    /// The same, for those who wait for it.
    statuses: watch::Receiver<SyncStatus>,
    stopped: Option<Stopped>,
    /// Of new devices that wait, one after the other.
    requests: Vec<Request>,
    /// What the Sync Server knows of the devices, once it has told.
    devices: Vec<DeviceInfo>,
    _tasks: [Task<()>; 3],
    _asking_for_devices: Task<()>,
}

struct Request {
    request: ApprovalRequest,
    /// Whether that nobody has answered it yet is certain.
    is_open: bool,
    _check: Task<()>,
}

impl SyncState {
    pub fn new(vault: Entity<VaultState>, cx: &mut Context<Self>) -> Self {
        Self {
            _subscriptions: [
                cx.observe(&vault, |sync, _, cx| sync.follow_vault(cx)),
                cx.subscribe(&vault, |sync, _, event, _| {
                    if *event == VaultEvent::Changed {
                        sync.changed.send_replace(());
                    }
                }),
            ],
            vault,
            changed: watch::Sender::new(()),
            running: None,
            leaving: None,
            is_still_known: false,
        }
    }

    /// `None` unless a synced Vault is open.
    pub fn status(&self) -> Option<&SyncStatus> {
        self.running.as_ref().map(|running| &running.status)
    }

    /// Why the sync does not go on, if it does not.
    pub fn stopped(&self) -> Option<Stopped> {
        self.running.as_ref()?.stopped
    }

    /// Whether it exchanges something with the Sync Server right now.
    pub(crate) fn is_syncing(&self) -> bool {
        let is_exchanging = self.stopped().is_none() && self.status() == Some(&SyncStatus::Syncing);
        is_exchanging || self.leaving.is_some()
    }

    /// Whether the Sync Server has everything of this device. Without the synced Vault, too.
    pub(crate) fn has_sent_all(&self) -> bool {
        self.running.as_ref().is_none_or(|running| {
            running.stopped.is_none() && matches!(running.status, SyncStatus::UpToDate { .. })
        })
    }

    /// Whether the other devices still list this one as before, although the user has turned
    /// the sync off here.
    pub(crate) fn is_still_known(&self) -> bool {
        self.is_still_known
    }

    /// What the Sync Server knows of the devices of the Vault. `None` as long as it does not
    /// answer.
    pub(crate) fn devices(&self) -> Option<&[DeviceInfo]> {
        let running = self.running.as_ref()?;
        let is_connected = running.stopped.is_none()
            && matches!(
                running.status,
                SyncStatus::Syncing | SyncStatus::UpToDate { .. }
            );
        (is_connected && !running.devices.is_empty()).then_some(&running.devices)
    }

    /// Asks when the devices were last there, of which the Sync Server tells nothing by
    /// itself.
    pub(crate) fn refresh_devices(&mut self, cx: &mut Context<Self>) {
        let access = self.vault.update(cx, |vault, cx| vault.access(cx));
        if let Some(running) = &mut self.running {
            let listed = runtime::spawn(list_devices(access));
            running._asking_for_devices = cx.spawn(async move |sync, cx| {
                // Whatever is wrong, the sync finds out as well.
                if let Some(Ok(devices)) = listed.await {
                    // Fails when the state is gone.
                    let _ = sync.update(cx, |sync, cx| sync.show_devices(devices, cx));
                }
            });
        }
    }

    fn show_devices(&mut self, devices: Vec<DeviceInfo>, cx: &mut Context<Self>) {
        if let Some(running) = &mut self.running {
            running.devices = devices;
            cx.notify();
        }
    }

    /// Takes the Vault from another device. If that is in the Vault, the sync tells the
    /// server as soon as it can, and an error is one of the Vault, which the window shows.
    pub(crate) fn remove(
        &mut self,
        device: DeviceId,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), SyncError>> {
        let contents = self.vault.read(cx).contents();
        if contents.is_some_and(|it| it.devices.iter().any(|known| known.id == device)) {
            let mark = move |contents: &mut Contents| {
                contents.mark_removed(device, RemovalKind::Removed);
            };
            self.vault
                .update(cx, |vault, cx| vault.change(mark, cx).detach());
            self.try_again(cx);
            return Task::ready(Ok(()));
        }
        let access = self.vault.update(cx, |vault, cx| vault.access(cx));
        let removed = runtime::spawn(remove_unknown_device(access, device));
        cx.spawn(async move |sync, cx| {
            // Nothing if the Vault has locked meanwhile.
            removed.await.unwrap_or(Ok(()))?;
            // The server tells it only to the other devices. Fails when the state is
            // gone.
            let _ = sync.update(cx, Self::refresh_devices);
            Ok(())
        })
    }

    /// Takes the Vault from a device that somebody else may have, and gives it a new key and
    /// Recovery Code. The sync does that as soon as it can, and the window shows the code.
    pub(crate) fn report_lost(&mut self, device: DeviceId, cx: &mut Context<Self>) {
        let mark = move |contents: &mut Contents| contents.mark_removed(device, RemovalKind::Lost);
        self.vault
            .update(cx, |vault, cx| vault.change(mark, cx).detach());
        self.try_again(cx);
    }

    /// The same without a lost device.
    pub(crate) fn new_recovery_code(&mut self, cx: &mut Context<Self>) {
        self.vault.update(cx, |vault, cx| {
            vault.edit(Vault::request_new_key, cx).detach()
        });
    }

    /// Turns the sync off on this device, which keeps the Vault. What has just changed goes
    /// out before, if that is possible right now. `Missing` unless the synced Vault is open.
    pub(crate) fn turn_off(
        &mut self,
        password: Password,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let statuses = self
            .running
            .as_ref()
            .map(|running| running.statuses.clone());
        cx.spawn(async move |sync, cx| {
            if let Some(mut statuses) = statuses {
                select! {
                    // Fails when the sync has stopped.
                    _ = statuses.wait_for(|status| *status != SyncStatus::Syncing) => {}
                    () = cx.background_executor().timer(SYNC_QUIT_LIMIT) => {}
                }
            }
            // Goes on from here even if the Vault locks.
            let left = sync.update(cx, |sync, cx| sync.leave(password, cx));
            // Nobody has to know after the state is gone.
            let left = left.map_err(|_| VaultError::Missing)?;
            left.await.unwrap_or(Err(VaultError::Missing))
        })
    }

    /// The Vault goes first: if anything goes wrong in between, this device still has it, and
    /// is only listed on the Sync Server.
    fn leave(
        &mut self,
        password: Password,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Result<(), VaultError>> {
        let (done, is_done) = oneshot::channel();
        let Some(device) = self.vault.read(cx).join_again() else {
            let _ = done.send(Err(VaultError::Missing));
            return is_done;
        };
        let turned_off = self
            .vault
            .update(cx, |vault, cx| vault.disable_sync(password, cx));
        self.leaving = Some(cx.spawn(async move |sync, cx| {
            let result = turned_off.await;
            // Nobody has to wait for it.
            let _ = done.send(result);
            let is_known = result.is_ok() && {
                let signed_off = runtime::spawn(async move {
                    sign_off(&Connection::new(device.server, device.token)?).await
                });
                signed_off.await.is_err()
            };
            // Fails when the state is gone.
            let _ = sync.update(cx, |sync, cx| {
                sync.leaving = None;
                sync.is_still_known = is_known;
                cx.notify();
            });
        }));
        is_done
    }

    /// Deletes the Vault on the Sync Server. All devices keep theirs, and their sync stops.
    pub(crate) fn delete_from_server(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), SyncError>> {
        // Without it, the Vault has just locked, and nobody waits any more.
        let Some(device) = self.vault.read(cx).join_again() else {
            return Task::ready(Ok(()));
        };
        let deleted = runtime::spawn(async move {
            start_over(&Connection::new(device.server, device.token)?).await
        });
        cx.spawn(async move |sync, cx| {
            deleted.await?;
            // It would find out by itself, but look offline for some seconds before. Fails when
            // the state is gone.
            let _ = sync.update(cx, |sync, cx| {
                let reason = Stopped::VaultDeleted;
                let stop = |running: &mut Running| {
                    running.stopped = Some(reason);
                    running._tasks = [Task::ready(()), Task::ready(()), Task::ready(())];
                };
                sync.tell(stop, SyncEvent::Stopped(reason), cx);
            });
            Ok(())
        })
    }

    /// A new device that waits for its Device Approval, unless another one has answered.
    pub(crate) fn request(&self) -> Option<ApprovalRequest> {
        let mut requests = self.running.as_ref()?.requests.iter();
        Some(requests.find(|request| request.is_open)?.request)
    }

    /// Does not ask the user about this new device any more, unless it begins anew.
    pub(crate) fn forget_request(&mut self, request: ApprovalRequest, cx: &mut Context<Self>) {
        if let Some(running) = &mut self.running {
            running.requests.retain(|known| known.request != request);
            cx.notify();
        }
    }

    /// Something has happened to this Device Approval.
    fn check_request(&mut self, request: ApprovalRequest, cx: &mut Context<Self>) {
        let access = self.vault.update(cx, |vault, cx| vault.access(cx));
        let is_open = runtime::spawn(is_open(access, request));
        let check = cx.spawn(async move |sync, cx| {
            if is_open.await {
                let show = |sync: &mut Self, cx: &mut Context<Self>| {
                    let mut requests = sync.running.iter_mut().flat_map(|it| &mut it.requests);
                    if let Some(known) = requests.find(|known| known.request == request) {
                        known.is_open = true;
                        cx.notify();
                    }
                };
                // Fails when the state is gone.
                let _ = sync.update(cx, show);
                cx.background_executor().timer(APPROVAL_LIFETIME).await;
            }
            // Drops the task that runs this.
            let _ = sync.update(cx, |sync, cx| sync.forget_request(request, cx));
        });
        let Some(running) = &mut self.running else {
            return;
        };
        let mut requests = running.requests.iter_mut();
        match requests.find(|known| known.request == request) {
            // It stays as it is until the answer is there.
            Some(known) => known._check = check,
            None => running.requests.push(Request {
                request,
                is_open: false,
                _check: check,
            }),
        }
    }

    /// Goes on after the user has done something about the reason why it has stopped, or has
    /// removed a device, which may be that reason.
    pub(crate) fn try_again(&mut self, cx: &mut Context<Self>) {
        if self.stopped().is_some() {
            self.running = Some(self.run(cx));
            cx.notify();
        }
    }

    fn follow_vault(&mut self, cx: &mut Context<Self>) {
        let vault = self.vault.read(cx);
        let is_synced = vault.contents().is_some() && vault.sync_server().is_some();
        if is_synced != self.running.is_some() {
            self.running = is_synced.then(|| self.run(cx));
            self.is_still_known &= !is_synced;
            cx.notify();
        }
    }

    fn run(&self, cx: &mut Context<Self>) -> Running {
        let access = self.vault.update(cx, |vault, cx| vault.access(cx));
        let status = SyncStatus::Syncing;
        let (sender, mut statuses) = watch::channel(status);
        let current = statuses.clone();
        let (approvals, mut requests) = mpsc::channel(1);
        let (devices, mut known) = watch::channel(Vec::new());
        let changed = self.changed.subscribe();
        let stopped = runtime::spawn(synchronize(access, changed, sender, approvals, devices));
        let follow_status = cx.spawn(async move |sync, cx| {
            // Until the sync has stopped.
            while statuses.changed().await.is_ok() {
                let status = *statuses.borrow_and_update();
                let event = SyncEvent::StatusChanged;
                // Fails when the state is gone.
                let _ = sync.update(cx, |sync, cx| {
                    if let SyncStatus::UpToDate { .. } = status {
                        // It has its access back, such as with an old backup of the server.
                        sync.vault
                            .update(cx, |vault, cx| vault.note_lock_out(false, cx));
                    }
                    sync.tell(|running| running.status = status, event, cx);
                });
            }
            let reason = stopped.await;
            let _ = sync.update(cx, |sync, cx| {
                let stop = |running: &mut Running| running.stopped = Some(reason);
                sync.tell(stop, SyncEvent::Stopped(reason), cx);
            });
        });
        let follow_requests = cx.spawn(async move |sync, cx| {
            while let Some(request) = requests.recv().await {
                let _ = sync.update(cx, |sync, cx| sync.check_request(request, cx));
            }
        });
        let follow_devices = cx.spawn(async move |sync, cx| {
            while known.changed().await.is_ok() {
                let devices = known.borrow_and_update().clone();
                let _ = sync.update(cx, |sync, cx| sync.show_devices(devices, cx));
            }
        });
        Running {
            status,
            statuses: current,
            stopped: None,
            requests: Vec::new(),
            devices: Vec::new(),
            _tasks: [follow_status, follow_requests, follow_devices],
            _asking_for_devices: Task::ready(()),
        }
    }

    fn tell(
        &mut self,
        change: impl FnOnce(&mut Running),
        event: SyncEvent,
        cx: &mut Context<Self>,
    ) {
        if let Some(running) = &mut self.running {
            change(running);
            cx.emit(event);
            cx.notify();
        }
    }
}

impl EventEmitter<SyncEvent> for SyncState {}
