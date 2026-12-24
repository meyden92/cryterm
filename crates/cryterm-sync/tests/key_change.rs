//! A new key for the Vault, over a real Sync Server. All tests need the Postgres from
//! `compose.yaml`; `just test-e2e` runs them.

use std::sync::{Arc, Mutex};

use cryterm_sync::{
    Connection, Method, Stopped, SyncError, SyncStatus, SyncedVault, recover, synchronize,
};
use cryterm_sync_protocol::{DeviceId, DeviceInfo, DeviceState, ErrorCode, StoredVault};
use cryterm_sync_testing::{NewTestDevice, TestDevice, TestProvider, TestServer, host};
use cryterm_vault::{Protection, RecoveryCode, RemovalKind, SealedError, Vault, VaultError};
use tokio::{
    sync::{mpsc, watch},
    task::JoinSet,
};

const PROVED: Stopped = Stopped::Removed { verified: true };
const NEEDS_APPROVAL: Stopped = Stopped::NeedsApproval { is_other: false };

async fn server() -> (TestProvider, TestServer) {
    let provider = TestProvider::start().await;
    provider.sign_in_as("alice");
    let server = TestServer::start_with(&provider).await;
    (provider, server)
}

/// The first device with its Recovery Code.
async fn first(server: &TestServer) -> (TestDevice, RecoveryCode) {
    let code = RecoveryCode::random();
    let new = NewTestDevice::sign_in(server).await;
    let mut device = new.has_own_vault(&code);
    device.start();
    device.wait_until_up_to_date().await;
    (device, code)
}

fn report_lost(device: &TestDevice, lost: DeviceId) {
    device.change(|contents| contents.mark_removed(lost, RemovalKind::Lost));
}

fn connection(device: &TestDevice) -> Connection {
    let connection = device.with_vault(|vault| {
        let Protection::SignIn { server, .. } = vault.protection() else {
            panic!("the vault is synced");
        };
        let token = vault.contents().sync.as_ref().unwrap().token.clone();
        Connection::new(server, token)
    });
    connection.unwrap()
}

async fn on_server(device: &TestDevice) -> StoredVault {
    let connection = connection(device);
    let stored = connection.send(Method::GET, "/vault", None::<&()>).await;
    stored.unwrap()
}

/// Whether somebody without any device gets at the Vault with this code.
async fn is_valid(code: &RecoveryCode, server: &TestServer) -> bool {
    let new = NewTestDevice::sign_in(server).await;
    match recover(&new.connection(), code).await {
        Ok(key) => {
            new.has_joined(key).await;
            true
        }
        Err(SyncError::Refused(ErrorCode::WrongProof)) => false,
        Err(error) => panic!("{error}"),
    }
}

fn is_lost(device: &TestDevice, lost: DeviceId) -> bool {
    let contents = device.contents();
    let mut devices = contents.devices.iter();
    devices.any(|it| it.id == lost && it.removed.is_some_and(|it| it.kind == RemovalKind::Lost))
}

fn names(device: &TestDevice) -> Vec<String> {
    let hosts = device.contents().hosts.into_iter();
    let mut names: Vec<_> = hosts.map(|host| host.name).collect();
    names.sort();
    names
}

fn add_host(device: &TestDevice, name: &str) {
    device.change(|contents| contents.hosts.push(host(name)));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn whoever_has_a_lost_device_can_read_nothing_new() {
    let (_provider, server) = server().await;
    let (mut first, old_code) = first(&server).await;
    let away = TestDevice::another(&first).await;
    let mut thief = TestDevice::another(&first).await;
    first.wait_until_equal(&away).await;
    first.wait_until_equal(&thief).await;
    away.go_offline();
    add_host(&away, "boathouse");

    report_lost(&first, thief.id());
    assert_eq!(thief.stopped().await, PROVED);
    let is_removed = |devices: &Vec<DeviceInfo>| {
        let mut devices = devices.iter();
        devices.any(|it| it.id == thief.id() && it.state == DeviceState::Removed)
    };
    first.wait_for_devices(is_removed).await;
    let new_code = first.new_recovery_code().await;
    add_host(&first, "gatehouse");
    away.go_online();
    first.wait_until_equal(&away).await;
    assert_eq!(names(&first), ["boathouse", "gatehouse"]);
    assert!(is_lost(&away, thief.id()));
    // Only where the user has asked for it.
    assert!(away.contents().unconfirmed_recovery_code.is_none());

    // Such as from a backup of the server.
    let mut stored = on_server(&first).await;
    thief.with_vault(|vault| {
        assert_eq!(vault.open_shared(&stored), Err(SealedError::OtherKey));
        stored.generation = vault.generation().unwrap();
        assert_eq!(vault.open_shared(&stored), Err(SealedError::Damaged));
    });
    assert!(!is_valid(&old_code, &server).await);
    assert!(is_valid(&new_code, &server).await);
}

/// The user reports a device as lost right after the sync has used the Vault this often.
#[derive(Clone)]
struct ReportsLost<V> {
    vault: V,
    after: Arc<Mutex<Option<(usize, DeviceId)>>>,
    changed: watch::Sender<()>,
}

impl<V: SyncedVault> SyncedVault for ReportsLost<V> {
    async fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Vault) -> Result<T, VaultError> + Send + 'static,
    ) -> Result<T, VaultError> {
        let Self { after, changed, .. } = self.clone();
        let job = move |vault: &mut Vault| {
            let result = job(vault);
            let mut after = after.lock().unwrap();
            *after = match after.take() {
                Some((1, lost)) => {
                    vault.change(|contents| contents.mark_removed(lost, RemovalKind::Lost))?;
                    changed.send_replace(());
                    None
                }
                later => later.map(|(uses, lost)| (uses - 1, lost)),
            };
            result
        };
        self.vault.run(job).await
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_loss_that_is_reported_while_sending_costs_a_new_key_too() {
    let (_provider, server) = server().await;
    let (mut first, _) = first(&server).await;
    // To connect, look for news, prepare what is sent, compare the devices, and note that it
    // has arrived.
    for uses in 1..=5 {
        first.start();
        let mut lost = TestDevice::another(&first).await;
        first.wait_until_equal(&lost).await;
        lost.quit().await;
        first.crash().await;
        let number = |device: &TestDevice| device.with_vault(|it| it.generation().unwrap().number);
        let former = number(&first);
        first.change(|contents| {
            contents.unconfirmed_recovery_code = None;
            contents.hosts.push(host("gatehouse"));
        });

        let changed = watch::Sender::new(());
        let vault = ReportsLost {
            vault: first.access(),
            after: Arc::new(Mutex::new(Some((uses, lost.id())))),
            changed: changed.clone(),
        };
        let mut synchronizing = JoinSet::new();
        synchronizing.spawn(synchronize(
            vault,
            changed.subscribe(),
            watch::Sender::new(SyncStatus::Syncing),
            mpsc::channel(1).0,
            watch::Sender::new(Vec::new()),
        ));
        first.new_recovery_code().await;
        assert!(number(&first) > former);
        synchronizing.shutdown().await;
    }
}

/// Wherever it stops, the Vault opens, and in the end there is one key with a known code.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn an_interrupted_change_is_brought_to_its_end() {
    let (_provider, server) = server().await;
    let (mut first, mut code) = first(&server).await;
    let second = TestDevice::another(&first).await;
    first.wait_until_equal(&second).await;

    // Before the server has heard of it, and once the server has accepted it. Without a
    // crash, the device just connects again.
    for (is_accepted, crashes) in [(false, true), (true, true), (true, false)] {
        first.change(|contents| contents.unconfirmed_recovery_code = None);
        first.wait_until_equal(&second).await;
        let generation = first.with_vault(|vault| vault.generation());
        if is_accepted {
            server.swallow_next_answer();
        } else {
            first.go_offline();
        }
        first.request_new_key();
        let has_failed = |status: &SyncStatus| matches!(status, SyncStatus::Offline { .. });
        first.status.wait_for(has_failed).await.unwrap();
        if crashes {
            first.crash().await;
            assert_eq!(first.with_vault(|vault| vault.generation()), generation);
            assert!(first.contents().unconfirmed_recovery_code.is_none());
            first.start();
        }
        if !is_accepted {
            first.go_online();
        }
        let new_code = first.new_recovery_code().await;
        first.wait_until_equal(&second).await;
        let number = first.with_vault(|vault| vault.generation().unwrap().number);
        assert!(number > generation.unwrap().number);
        let on_server = on_server(&second).await.generation;
        assert_eq!(
            first.with_vault(|vault| vault.generation()),
            Some(on_server)
        );
        assert!(!is_valid(&code, &server).await);
        assert!(is_valid(&new_code, &server).await);
        code = new_code;
    }
    // Also on this device alone.
    first.quit().await;
    Vault::unlock_with_recovery_code(first.dir(), &code).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn two_devices_report_different_ones_at_once() {
    let (_provider, server) = server().await;
    let (first, _) = first(&server).await;
    let second = TestDevice::another(&first).await;
    let mut one = TestDevice::another(&first).await;
    let mut two = TestDevice::another(&first).await;
    // The last one first, so that all others know it.
    for other in [&two, &one, &second] {
        first.wait_until_equal(other).await;
    }

    second.go_offline();
    report_lost(&second, two.id());
    report_lost(&first, one.id());
    second.go_online();
    assert_eq!(one.stopped().await, PROVED);
    assert_eq!(two.stopped().await, PROVED);
    first.wait_until_equal(&second).await;
    // Whoever has changed the key last shows the code.
    let codes = [&first, &second].map(|device| device.contents().unconfirmed_recovery_code);
    let ([Some(code), None] | [None, Some(code)]) = codes else {
        panic!("one of them has a code to show");
    };
    for device in [&first, &second] {
        assert!(is_lost(device, one.id()) && is_lost(device, two.id()));
    }
    // The key of the first change was made for one of them.
    let stored = on_server(&first).await;
    for removed in [&one, &two] {
        let opened = removed.with_vault(|vault| vault.take_over(&stored).unwrap());
        assert_eq!(opened, Err(SealedError::OtherKey));
    }
    assert!(is_valid(&code, &server).await);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn an_old_backup_of_the_server_does_not_bring_the_old_code_back() {
    let (_provider, mut server) = server().await;
    let (first, old_code) = first(&server).await;
    let second = TestDevice::another(&first).await;
    let mut thief = TestDevice::another(&first).await;
    first.wait_until_equal(&second).await;
    first.wait_until_equal(&thief).await;
    let backup = server.snapshot().await;
    second.go_offline();
    report_lost(&first, thief.id());
    let code = first.new_recovery_code().await;
    assert_eq!(thief.stopped().await, PROVED);
    let generation = first.with_vault(|vault| vault.generation());

    first.go_offline();
    server.roll_back_to(&backup).await;
    // It goes on with the backup, because it knows nothing of the new key.
    second.go_online();
    add_host(&second, "boathouse");
    second.wait_until_equal(&second).await;
    assert_ne!(on_server(&second).await.generation, generation.unwrap());
    first.go_online();
    add_host(&first, "gatehouse");
    first.wait_until_equal(&second).await;
    assert_eq!(names(&first), ["boathouse", "gatehouse"]);
    assert_eq!(on_server(&first).await.generation, generation.unwrap());
    assert!(!is_valid(&old_code, &server).await);
    assert!(is_valid(&code, &server).await);
    thief.start();
    assert_eq!(thief.stopped().await, PROVED);
}

/// The Sync Server could have made up the other device.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_key_from_an_unknown_device_needs_a_new_approval() {
    let (_provider, server) = server().await;
    let (first, _) = first(&server).await;
    let mut away = TestDevice::another(&first).await;
    first.wait_until_equal(&away).await;
    away.go_offline();
    add_host(&away, "boathouse");
    let new = TestDevice::another(&first).await;
    add_host(&new, "gatehouse");
    new.request_new_key();
    let code = new.new_recovery_code().await;

    away.go_online();
    assert_eq!(away.stopped().await, NEEDS_APPROVAL);
    assert_eq!(names(&away), ["boathouse"]);
    let key = recover(&connection(&away), &code).await.unwrap();
    let join = |vault: &mut Vault| {
        let join = vault.contents().join_again(&vault.protection());
        vault.join_sync(join.unwrap(), key)
    };
    away.access().run(join).await.unwrap();
    away.start();
    away.wait_until_equal(&new).await;
    away.wait_until_equal(&first).await;
    assert_eq!(names(&away), ["boathouse", "gatehouse"]);
    assert!(away.contents().conflicts.is_empty());
}
