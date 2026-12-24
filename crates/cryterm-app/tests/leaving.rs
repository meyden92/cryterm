//! Turning the sync off and deleting the Vault from the Sync Server, in the app window. All
//! tests need the Postgres from `compose.yaml`; `just test-e2e` runs them.

mod support;

use cryterm_app::StoredKeys;
use cryterm_sync::Stopped;
use cryterm_sync_protocol::{DeviceId, DeviceInfo, DeviceState};
use cryterm_sync_testing::TestDevice;
use cryterm_vault::{Contents, Password, RecoveryCode, RemovalKind, Vault};
use gpui_kit::TestAppContext;
use support::{
    quick_unlock::TestQuickUnlock,
    session::{PASSWORD, Window, confirm_recovery_code},
    sync::{
        TestSync, add_host, approver, host_names, open_settings, shown_names, wait_until_up_to_date,
    },
    target,
};

fn turn_off(window: &mut Window) {
    type_new_password(window);
    confirm_turning_off(window);
}

fn type_new_password(window: &mut Window) {
    window.click("turn-off-sync");
    window.input(PASSWORD);
    window.press("enter");
    window.input(PASSWORD);
}

fn confirm_turning_off(window: &mut Window) {
    window.press("enter");
    window.wait_until("there is a new recovery code", |window| {
        window.is_there("recovery-code")
    });
    confirm_recovery_code(window);
    window.wait_until("the sync is off", |window| window.is_there("turn-on-sync"));
}

fn delete_from_server(window: &mut Window) {
    window.click("delete-from-server");
    window.input("delete");
    window.click("delete-vault");
}

fn is_unknown(id: DeviceId) -> impl FnMut(&Vec<DeviceInfo>) -> bool {
    move |devices| devices.iter().all(|device| device.id != id)
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn a_device_leaves_and_the_others_go_on(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let mut first = sync.first_device();
    let third = sync.run(TestDevice::another(&first));
    let (device, store) = sync.another_device(&first);
    let id = first.with_vault(|vault| vault.id());
    let mut window = approver(&device, &store, cx).await;
    open_settings(&mut window);
    wait_until_up_to_date(&mut window);
    let key = store.key(id).unwrap();

    window.click("turn-off-sync");
    window.input("too short");
    window.press("enter");
    window.press("enter");
    assert!(window.problem().is_some());
    assert!(!window.is_there("not-all-sent"));
    window.click("cancel-leaving");
    assert_eq!(window.label("sync-status").as_deref(), Some("Up to date"));

    type_new_password(&mut window);
    let host = target("last_change", 22).named("atlas").host;
    window.vault(|vault, cx| {
        let add = |contents: &mut Contents| contents.hosts.push(host);
        vault.change(add, cx).detach();
    });
    window.wait_until("it is about to send", |window| {
        window.label("sync-status").as_deref() == Some("Syncing…")
    });
    confirm_turning_off(&mut window);
    assert!(window.is_there("password-proof"));
    sync.run(first.wait_for_devices(is_unknown(device.id())));
    window.wait_until("the credential store has the new key", |_| {
        store
            .key(id)
            .is_some_and(|it| it.as_bytes() != key.as_bytes())
    });

    add_host(&first, "borealis");
    sync.run(first.wait_until_equal(&third));
    assert_eq!(host_names(&third.contents()), ["atlas", "borealis"]);
    window.settle();
    assert!(!window.is_there("still-known"));
    window.press_lock();
    assert!(!window.is_there("sign-in-to-unlock"));
    window.unlock();
    assert_eq!(shown_names(&mut window), ["atlas"]);
    window.close();
    Vault::unlock(device.dir(), &Password::new(PASSWORD).unwrap()).unwrap();
}

/// The others may remove this device later, which must not cost it its Vault.
#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn a_device_can_leave_without_the_server(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let code = RecoveryCode::random();
    let mut first = sync.first_device_with(&code);
    add_host(&first, "atlas");
    let (mut device, store) = sync.another_device(&first);
    let quick_unlock = TestQuickUnlock::default();
    let vault = Vault::unlock_with_recovery_code(device.dir(), &code).unwrap();
    quick_unlock.switch_on(&vault);
    drop(vault);
    cx.update(|cx| cx.set_global(StoredKeys::new(Box::new(store))));
    let mut window = Window::start_with_quick_unlock(device.dir(), &quick_unlock, cx).await;
    window.wait_until("the vault is open", |window| !window.is_locked());
    open_settings(&mut window);
    wait_until_up_to_date(&mut window);
    sync.go_offline(&mut device);
    window.wait_until("it is offline", |window| window.problem().is_some());
    delete_from_server(&mut window);
    window.wait_until("it tells why not", |window| {
        window.is_there("leaving-problem")
    });
    window.click("turn-off-sync");
    assert!(window.is_there("not-all-sent"));
    window.click("cancel-leaving");

    turn_off(&mut window);
    window.wait_until("it tells what is left to do", |window| {
        window.is_there("still-known")
    });
    assert!(window.is_there("quick-unlock-notice"));
    sync.go_online(&mut device);
    let id = device.id();
    first.change(|contents| contents.mark_removed(id, RemovalKind::Removed));
    let is_removed = |devices: &Vec<DeviceInfo>| {
        let mut devices = devices.iter();
        devices.any(|it| it.id == id && it.state == DeviceState::Removed)
    };
    sync.run(first.wait_for_devices(is_removed));
    window.settle();
    window.press_lock();
    window.unlock();
    assert_eq!(shown_names(&mut window), ["atlas"]);
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn every_device_keeps_the_vault_that_is_deleted_there(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let mut first = sync.first_device();
    add_host(&first, "atlas");
    let (device, store) = sync.another_device(&first);
    let mut window = approver(&device, &store, cx).await;
    open_settings(&mut window);
    wait_until_up_to_date(&mut window);

    window.click("delete-from-server");
    window.click("cancel-leaving");
    delete_from_server(&mut window);
    window.wait_until("the vault is deleted there", |window| {
        !window.is_there("vault-progress")
    });
    // From here on, nothing looks as if the server could not be reached.
    window.wait_until("it can go there again", |window| {
        assert_eq!(window.problem(), None);
        window.is_there("upload-vault")
    });
    assert!(window.is_there("turn-off-sync"));
    assert!(!window.is_there("delete-from-server"));
    assert_eq!(sync.run(first.stopped()), Stopped::VaultDeleted);
    assert_eq!(host_names(&first.contents()), ["atlas"]);

    window.press_lock();
    window.click("sign-in-to-unlock");
    sync.sign_in(&mut window);
    window.wait_until("it opens all the same", |window| !window.is_locked());
    window.wait_until("it finds out again", |window| {
        window.is_there("upload-vault")
    });
    window.click("upload-vault");
    assert!(!window.is_there("turn-off-sync"));
    confirm_recovery_code(&mut window);
    wait_until_up_to_date(&mut window);
    assert_eq!(shown_names(&mut window), ["atlas"]);
}
