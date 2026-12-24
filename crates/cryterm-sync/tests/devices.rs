//! Which devices have the Vault, and taking it from one of them, over a real Sync Server.
//! All tests need the Postgres from `compose.yaml`; `just test-e2e` runs them.

use std::{sync::Arc, time::Duration};

use cryterm_sync::{
    Connection, Method, Stopped, SyncError, SyncStatus, SyncedVault, remove_unknown_device,
    sign_off, synchronize,
};
use cryterm_sync_protocol::{
    Blob, DeviceId, DeviceInfo, DeviceState, Push, Pushed, RemovalNotice, StoredVault,
};
use cryterm_sync_testing::{NewTestDevice, TestDevice, TestProvider, TestServer};
use cryterm_vault::{JoinSync, RemovalKind, Vault, VaultError};
use tokio::{
    sync::{mpsc, watch},
    task::JoinSet,
    time::timeout,
};

const PROVED: Stopped = Stopped::Removed { verified: true };
const CLAIMED: Stopped = Stopped::Removed { verified: false };

async fn server() -> (TestProvider, TestServer) {
    let provider = TestProvider::start().await;
    provider.sign_in_as("alice");
    let server = TestServer::start_with(&provider).await;
    (provider, server)
}

fn remove(device: &TestDevice, other: DeviceId) {
    device.change(|contents| contents.mark_removed(other, RemovalKind::Removed));
}

fn has_state(id: DeviceId, state: DeviceState) -> impl FnMut(&Vec<DeviceInfo>) -> bool {
    move |devices| devices.iter().any(|it| it.id == id && it.state == state)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_removed_device_loses_its_access_and_learns_who_did_it() {
    let (_provider, server) = server().await;
    let mut first = TestDevice::first(&server).await;
    let mut second = TestDevice::another(&first).await;
    let third = TestDevice::another(&first).await;
    let id = second.id();
    first.change(|contents| contents.rename_device(id, "old laptop".to_owned()));
    first.wait_until_equal(&second).await;
    let contents = second.contents();
    let mut devices = contents.devices.iter();
    assert_eq!(devices.find(|it| it.id == id).unwrap().name, "old laptop");

    remove(&first, id);
    assert_eq!(second.stopped().await, PROVED);
    first
        .wait_for_devices(has_state(id, DeviceState::Removed))
        .await;
    // It gets nothing any more.
    second.start();
    assert_eq!(second.stopped().await, PROVED);
    // Such as when the user turns off its sync instead of deleting its Vault.
    let join = second.with_vault(|vault| vault.contents().join_again(&vault.protection()));
    let JoinSync { server, token, .. } = join.unwrap();
    sign_off(&Connection::new(server, token).unwrap())
        .await
        .unwrap();
    first.wait_until_equal(&third).await;
    let is_removed = |device: &TestDevice| {
        let contents = device.contents();
        let mut devices = contents.devices.iter();
        devices.any(|it| it.id == id && it.removed.is_some())
    };
    assert!(is_removed(&third));
}

/// Whoever quits the app right after a removal only waits until then.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn is_not_up_to_date_before_the_removed_device_is_shut_out() {
    let (_provider, server) = server().await;
    let mut first = TestDevice::first(&server).await;
    let second = TestDevice::another(&first).await;
    first.wait_until_equal(&second).await;
    first.crash().await;
    remove(&first, second.id());
    first.start();
    first.wait_until_up_to_date().await;
    let is_shut_out = first.wait_for_devices(has_state(second.id(), DeviceState::Removed));
    let at_once = timeout(Duration::ZERO, is_shut_out).await;
    assert!(at_once.is_ok());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_removal_is_brought_to_its_end() {
    let (_provider, mut server) = server().await;
    let mut first = TestDevice::first(&server).await;
    let mut second = TestDevice::another(&first).await;
    first.wait_until_equal(&second).await;
    let backup = server.snapshot().await;

    remove(&first, second.id());
    // Before the server has heard of it.
    first.crash().await;
    first.start();
    assert_eq!(second.stopped().await, PROVED);

    // The backup knows nothing of the removal.
    server.roll_back_to(&backup).await;
    second.start();
    assert_eq!(second.stopped().await, PROVED);
}

/// Whoever has it can put something on the server that no other device can read.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_lost_device_cannot_keep_its_access_by_blocking_the_sync() {
    // The version comes first, in two bytes.
    for (position, stops) in [(1, true), (100, false)] {
        let (_provider, server) = server().await;
        let mut first = TestDevice::first(&server).await;
        let mut lost = TestDevice::another(&first).await;
        first.wait_until_equal(&lost).await;
        first.crash().await;
        server.flip_byte_of_vaults(position).await;
        first.start();
        if stops {
            assert_eq!(first.stopped().await, Stopped::UpdateApp);
        }
        first.change(|contents| contents.mark_removed(lost.id(), RemovalKind::Lost));
        if stops {
            first.start();
        }
        assert_eq!(lost.stopped().await, PROVED);
    }
}

/// Whoever has the lost device sends another state each time the other one has used its Vault,
/// so that whatever that sends comes too late.
#[derive(Clone)]
struct AlwaysLate<V> {
    vault: V,
    lost: Arc<Connection>,
}

impl<V: SyncedVault> SyncedVault for AlwaysLate<V> {
    async fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Vault) -> Result<T, VaultError> + Send + 'static,
    ) -> Result<T, VaultError> {
        let result = self.vault.run(job).await;
        let send_another = async {
            let stored: StoredVault = self.lost.send(Method::GET, "/vault", None::<&()>).await?;
            let push = Push {
                expected: stored.state,
                sealed: stored.sealed,
            };
            let pushed = self.lost.send(Method::PUT, "/vault", Some(&push));
            pushed.await.map(|_: Pushed| ())
        };
        // Until it has lost its access.
        let _: Result<(), SyncError> = send_another.await;
        result
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_lost_device_cannot_keep_its_access_by_being_faster_every_time() {
    let (_provider, server) = server().await;
    let mut first = TestDevice::first(&server).await;
    let mut lost = TestDevice::another(&first).await;
    first.wait_until_equal(&lost).await;
    first.crash().await;
    lost.crash().await;
    first.change(|contents| contents.mark_removed(lost.id(), RemovalKind::Lost));

    let join = lost.with_vault(|vault| vault.contents().join_again(&vault.protection()));
    let JoinSync { server, token, .. } = join.unwrap();
    let vault = AlwaysLate {
        vault: first.access(),
        lost: Arc::new(Connection::new(server, token).unwrap()),
    };
    let (status, mut watched) = watch::channel(SyncStatus::Syncing);
    let mut synchronizing = JoinSet::new();
    synchronizing.spawn(synchronize(
        vault,
        watch::Sender::new(()).subscribe(),
        status,
        mpsc::channel(1).0,
        watch::Sender::new(Vec::new()),
    ));
    let is_up_to_date = |status: &SyncStatus| matches!(status, SyncStatus::UpToDate { .. });
    let waiting = timeout(Duration::from_secs(20), watched.wait_for(is_up_to_date)).await;
    waiting.expect("the sync gets through").unwrap();
    lost.start();
    assert_eq!(lost.stopped().await, PROVED);
}

/// It would only have to say so to lock every device out of its Vault.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn the_server_alone_cannot_prove_a_removal() {
    let (_provider, server) = server().await;
    let mut first = TestDevice::first(&server).await;
    let mut lost = TestDevice::another(&first).await;
    first.wait_until_equal(&lost).await;
    lost.crash().await;
    let of_lost = lost.with_vault(|vault| vault.removal_notice(first.id()).unwrap());
    first.change(|contents| contents.mark_removed(lost.id(), RemovalKind::Lost));
    first
        .wait_for_devices(has_state(lost.id(), DeviceState::Removed))
        .await;
    let made_up = RemovalNotice {
        sender: first.id(),
        sealed: Blob(vec![7; 100]),
    };
    for notice in [None, Some(made_up), Some(of_lost)] {
        first.is_removed(notice).await;
        server.cut_connections();
        assert_eq!(first.stopped().await, CLAIMED);
        first.start();
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_device_that_is_not_in_the_vault_can_be_removed() {
    let (_provider, server) = server().await;
    let mut first = TestDevice::first(&server).await;
    let unknown = NewTestDevice::sign_in(&server).await;
    unknown
        .is_approved(first.with_vault(|vault| vault.id()))
        .await;
    server.cut_connections();
    let id = unknown.join.keys.id;
    first
        .wait_for_devices(has_state(id, DeviceState::Approved))
        .await;
    assert!(unknown.has_access().await);
    let removed = remove_unknown_device(first.access(), id).await;
    assert_eq!(removed, Some(Ok(())));
    server.cut_connections();
    first
        .wait_for_devices(has_state(id, DeviceState::Removed))
        .await;
}
