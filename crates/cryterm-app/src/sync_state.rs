use cryterm_sync::{
    APPROVAL_LIFETIME, ApprovalRequest, Stopped, SyncError, SyncStatus, is_open, list_devices,
    remove_unknown_device, synchronize,
};
use cryterm_sync_protocol::{DeviceId, DeviceInfo};
use cryterm_vault::{Contents, RemovalKind, Vault};
use gpui_kit::{Context, Entity, EventEmitter, Subscription, Task};
use tokio::sync::{mpsc, watch};

use crate::{VaultEvent, VaultState, runtime};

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
    _subscriptions: [Subscription; 2],
}

struct Running {
    status: SyncStatus,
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
        self.stopped().is_none() && self.status() == Some(&SyncStatus::Syncing)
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
    }

    /// The same without a lost device.
    pub(crate) fn new_recovery_code(&mut self, cx: &mut Context<Self>) {
        self.vault.update(cx, |vault, cx| {
            vault.edit(Vault::request_new_key, cx).detach()
        });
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

    /// Goes on after the user has done something about the reason why it has stopped.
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
            cx.notify();
        }
    }

    fn run(&self, cx: &mut Context<Self>) -> Running {
        let access = self.vault.update(cx, |vault, cx| vault.access(cx));
        let status = SyncStatus::Syncing;
        let (sender, mut statuses) = watch::channel(status);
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
