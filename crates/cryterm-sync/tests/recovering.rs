//! Getting at the Vault without another device, and beginning anew, over a real Sync
//! Server. All tests need the Postgres from `compose.yaml`; `just test-e2e` runs them.

use std::time::Duration;

use cryterm_sync::{Stopped, SyncError, recover, start_over};
use cryterm_sync_protocol::ErrorCode;
use cryterm_sync_testing::{NewTestDevice, TestDevice, TestProvider, TestServer, host};
use cryterm_vault::RecoveryCode;
use tokio::time::sleep;

const OTHER_VAULT: Stopped = Stopped::NeedsApproval { is_other: true };
const SAME_VAULT: Stopped = Stopped::NeedsApproval { is_other: false };

async fn server() -> (TestProvider, TestServer) {
    let provider = TestProvider::start().await;
    provider.sign_in_as("alice");
    let server = TestServer::start_with(&provider).await;
    (provider, server)
}

/// The first device, with a Host of this name.
async fn first(server: &TestServer, code: &RecoveryCode, name: &str) -> TestDevice {
    let new = NewTestDevice::sign_in(server).await;
    let mut device = new.has_own_vault(code);
    add_host(&device, name);
    device.start();
    device.wait_until_up_to_date().await;
    device
}

fn add_host(device: &TestDevice, name: &str) {
    device.change(|contents| contents.hosts.push(host(name)));
}

fn names(device: &TestDevice) -> Vec<String> {
    let hosts = device.contents().hosts.into_iter();
    let mut names: Vec<_> = hosts.map(|host| host.name).collect();
    names.sort();
    names
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn the_recovery_code_brings_the_vault_to_a_new_device() {
    let (_provider, server) = server().await;
    let code = RecoveryCode::random();
    let first = first(&server, &code, "gatehouse").await;
    let new = NewTestDevice::sign_in(&server).await;
    let connection = new.connection();

    let wrong = recover(&connection, &RecoveryCode::random()).await;
    let refused = SyncError::Refused(ErrorCode::WrongProof);
    assert_eq!(wrong.err(), Some(refused));
    assert!(!new.has_access().await);
    let key = recover(&connection, &code).await.unwrap();
    let second = new.has_joined(key).await;
    first.wait_until_equal(&second).await;
    assert_eq!(names(&second), ["gatehouse"]);

    // It stays valid.
    let new = NewTestDevice::sign_in(&server).await;
    assert!(recover(&new.connection(), &code).await.is_ok());
}

/// Nobody has the first device or its Recovery Code any more.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_new_device_can_begin_anew() {
    let (_provider, server) = server().await;
    let mut lost = first(&server, &RecoveryCode::random(), "gatehouse").await;
    let new = NewTestDevice::sign_in(&server).await;
    let connection = new.connection();

    server.let_sign_ins_age().await;
    let too_old = SyncError::Refused(ErrorCode::SignInTooOld);
    assert_eq!(start_over(&connection).await, Err(too_old));
    let new = NewTestDevice::sign_in(&server).await;
    let connection = new.connection();
    start_over(&connection).await.unwrap();
    // The answer may have been lost.
    start_over(&connection).await.unwrap();
    assert_eq!(lost.stopped().await, Stopped::VaultDeleted);

    let mut device = new.has_own_vault(&RecoveryCode::random());
    add_host(&device, "boathouse");
    // It asks before the new Vault is there.
    lost.start();
    sleep(Duration::from_secs(1)).await;
    device.start();
    device.wait_until_up_to_date().await;
    // It keeps what it has, and says what has happened.
    assert_eq!(lost.stopped().await, OTHER_VAULT);
    assert_eq!(names(&lost), ["gatehouse"]);
}

/// The vault was deleted there on purpose. Whoever comes second has to join the first.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn only_one_device_puts_the_vault_there_again() {
    let (_provider, server) = server().await;
    let mut first = first(&server, &RecoveryCode::random(), "gatehouse").await;
    let mut second = TestDevice::another(&first).await;
    first.wait_until_equal(&second).await;
    let connect = |device: &TestDevice| {
        let join = device.with_vault(|vault| vault.contents().join_again(&vault.protection()));
        let join = join.unwrap();
        let connection = cryterm_sync::Connection::new(join.server.clone(), join.token.clone());
        (connection.unwrap(), join)
    };
    start_over(&connect(&first).0).await.unwrap();
    for device in [&mut first, &mut second] {
        assert_eq!(device.stopped().await, Stopped::VaultDeleted);
        assert_eq!(names(device), ["gatehouse"]);
        let (_, join) = connect(device);
        device
            .with_vault(|vault| vault.enable_sync(join, &RecoveryCode::random()))
            .unwrap();
    }
    first.start();
    first.wait_until_up_to_date().await;
    second.start();
    assert_eq!(second.stopped().await, SAME_VAULT);
    assert_eq!(names(&second), ["gatehouse"]);
}

/// Such as after an old backup of the server.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_forgotten_device_comes_back_without_a_loss() {
    let (_provider, server) = server().await;
    let code = RecoveryCode::random();
    let first = first(&server, &code, "gatehouse").await;
    let mut second = TestDevice::another(&first).await;
    let former = second.with_vault(|vault| vault.protection());
    second.is_forgotten().await;
    server.cut_connections();
    assert_eq!(second.stopped().await, Stopped::UnknownDevice);
    first.change(|contents| contents.hosts[0].name = "ferry".to_owned());
    second.change(|contents| contents.hosts[0].port = 2022);
    add_host(&second, "boathouse");

    second.register_again().await;
    second.start();
    assert_eq!(second.stopped().await, SAME_VAULT);
    let join = second.with_vault(|vault| vault.contents().join_again(&vault.protection()));
    let join = join.unwrap();
    let connection = cryterm_sync::Connection::new(join.server.clone(), join.token.clone());
    let key = recover(&connection.unwrap(), &code).await.unwrap();
    second
        .with_vault(|vault| vault.join_sync(join, key))
        .unwrap();
    second.start();
    second.wait_until_up_to_date().await;
    first.wait_until_equal(&second).await;

    assert_eq!(names(&second), ["boathouse", "ferry"]);
    let contents = second.contents();
    let ferry = contents.hosts.iter().find(|host| host.name == "ferry");
    assert_eq!(ferry.unwrap().port, 2022);
    assert!(contents.conflicts.is_empty());
    let cryterm_vault::Protection::SignIn { device, .. } = former else {
        panic!("the vault is synced");
    };
    let mut devices = contents.devices.iter();
    let former = devices.find(|known| known.id == device).unwrap();
    assert!(former.removed.is_some());
    assert_eq!(contents.devices.len(), 3);
}
