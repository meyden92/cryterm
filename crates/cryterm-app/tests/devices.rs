//! The devices of a synced Vault in the app window. All tests need the Postgres from
//! `compose.yaml`; `just test-e2e` runs them.

mod support;

use cryterm_app::SessionState;
use cryterm_sync::Stopped;
use cryterm_sync_protocol::{DeviceId, DeviceState};
use cryterm_sync_testing::TestDevice;
use cryterm_vault::{Contents, RecoveryCode, RemovalKind, Vault, VaultStatus, status};
use gpui_kit::TestAppContext;
use support::{
    forwards::{RUNNING, answers, forward, free_port, local, toggle, wait_for},
    login_host::LoginHost,
    quick_unlock::TestQuickUnlock,
    session::{PASSWORD, Window, confirm_recovery_code},
    sync::{
        TestSync, approver, choose, open_settings, shown_names, wait_for_rows,
        wait_until_up_to_date,
    },
    vault_host,
};

const PROVED: Stopped = Stopped::Removed { verified: true };

fn rename(device: &TestDevice, id: DeviceId, name: &str) {
    device.change(|contents| contents.rename_device(id, name.to_owned()));
}

fn name(device: &TestDevice, id: DeviceId) -> String {
    let contents = device.contents();
    let mut devices = contents.devices.iter();
    devices.find(|it| it.id == id).unwrap().name.clone()
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn lists_and_renames_the_devices(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let first = sync.first_device();
    let (device, store) = sync.another_device(&first);
    let (gone, _) = sync.another_device(&first);
    rename(&first, first.id(), "desk");
    rename(&first, device.id(), "laptop");
    rename(&first, gone.id(), "old laptop");
    sync.run(gone.is_forgotten());
    let mut window = approver(&device, &store, cx).await;
    open_settings(&mut window);
    let rows = [
        "laptop, This device",
        "desk, Just now",
        "old laptop, No longer syncing",
    ];
    wait_for_rows(&mut window, rows);

    choose(&mut window, first.id(), 0);
    window.press("secondary-a");
    window.input("attic");
    window.press("escape");
    wait_for_rows(&mut window, rows);
    choose(&mut window, first.id(), 0);
    window.press("secondary-a");
    window.input("studio");
    window.press("enter");
    window.wait_until("the other device has the name", |_| {
        name(&first, first.id()) == "studio"
    });
    window.activate();
    choose(&mut window, device.id(), 0);
    window.press("secondary-a");
    window.input("notebook");
    // A click somewhere else keeps it as well.
    window.click_tile("devices", 1);
    window.wait_until("the other device has the name", |_| {
        name(&first, device.id()) == "notebook"
    });
    // This device cannot remove itself: the menu only renames it.
    choose(&mut window, device.id(), 1);
    assert!(window.dialogs().is_empty());
    window.press("escape");

    // An unchanged name does not undo what another device makes of it.
    choose(&mut window, first.id(), 0);
    rename(&first, first.id(), "den");
    let own = "notebook, This device";
    window.wait_until("the name is there", |window| {
        window.tile_labels("devices")[1].starts_with("den, ")
    });
    window.press("enter");

    device.go_offline();
    wait_for_rows(&mut window, [own, "den", "old laptop"]);
    choose(&mut window, first.id(), 1);
    window.click("confirm-removal");
    wait_for_rows(&mut window, [own, "old laptop", "den, Removing…"]);
    device.go_online();
    window.wait_until("the device is shut out", |window| {
        window.tile_labels("devices")[2] == "den, Removed"
    });
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn removes_a_device_and_one_that_the_vault_does_not_know(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let mut first = sync.first_device();
    let (device, store) = sync.another_device(&first);
    rename(&first, first.id(), "desk");
    let unknown = sync.new_device();
    sync.run(unknown.is_approved(first.with_vault(|vault| vault.id())));
    let mut window = approver(&device, &store, cx).await;
    open_settings(&mut window);
    let own = "test device, This device";
    wait_for_rows(
        &mut window,
        [own, "desk, Just now", "Unknown device, Just now"],
    );

    choose(&mut window, unknown.join.keys.id, 0);
    assert_eq!(window.dialogs(), ["Remove “Unknown device”?"]);
    window.click("answer-no");
    choose(&mut window, unknown.join.keys.id, 0);
    window.click("confirm-removal");
    wait_for_rows(&mut window, [own, "desk, Just now"]);

    choose(&mut window, first.id(), 1);
    window.click("confirm-removal");
    wait_for_rows(&mut window, [own, "desk, Removed"]);
    assert_eq!(sync.run(first.stopped()), PROVED);
}

fn unlock_with(window: &mut Window, code: &RecoveryCode) {
    window.click("use-recovery-code");
    window.input(&code.groups().join(" "));
    window.press("enter");
    window.wait_until("the vault is open", |window| !window.is_locked());
}

/// Whoever has a stolen one could have removed it, so nothing is deleted.
#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn only_the_recovery_code_opens_the_vault_of_a_removed_device(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let code = RecoveryCode::random();
    let mut first = sync.first_device_with(&code);
    let host = LoginHost::new("devices", "correct horse");
    let target = host.target("devices");
    let add = first.with_vault(|vault| -> Box<dyn FnOnce(&mut Contents)> {
        Box::new(vault_host::add(vec![target.clone()], |it| vault.seal(it)))
    });
    first.change(add);
    let (device, store) = sync.another_device(&first);
    let vault = first.with_vault(|vault| vault.id());
    let mut window = approver(&device, &store, cx).await;
    window.sessions(|sessions, window, cx| sessions.connect(&target, window, cx));
    window.look_at_shown();
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.click("accept-host-key");
    window.wait_for_state(SessionState::AwaitingLogin);
    window.input("correct horse");
    window.press("enter");
    window.wait_for_state(SessionState::Connected);
    let port = free_port();
    let db = forward("db", target.id, local(port, "db"));
    window.change_elsewhere(|contents| contents.port_forwards.push(db));
    window.click_tab(0);
    window.click_area("Forwarding");
    toggle(&mut window, "db");
    wait_for(&mut window, "db", "Waiting for your answer");
    window.input("correct horse");
    window.press("enter");
    wait_for(&mut window, "db", RUNNING);

    // Whoever has the device now may not be the one who has entered the code.
    device.go_offline();
    window.press_lock();
    unlock_with(&mut window, &code);
    first.change(|contents| contents.mark_removed(device.id(), RemovalKind::Removed));
    sync.run(first.wait_for_devices(|devices| {
        let mut devices = devices.iter();
        devices.any(|it| it.id == device.id() && it.state == DeviceState::Removed)
    }));
    device.go_online();
    window.wait_until("the lock screen tells why", |window| {
        window.is_there("was-removed")
    });
    window.assert_only_the_lock_screen_is_there();
    window.sessions(|sessions, _, _| assert!(sessions.tabs().is_empty()));
    window.wait_until("the port is closed", |_| !answers(port));
    window.wait_until("the key is gone", |_| store.key(vault).is_none());
    window.click("sign-in-to-unlock");
    sync.sign_in(&mut window);
    window.wait_until("signing in does not help", |window| {
        window.problem().is_some()
    });
    window.assert_only_the_lock_screen_is_there();

    let stays_open = |window: &mut Window| {
        unlock_with(window, &code);
        open_settings(window);
        window.wait_until("the sync has stopped", |window| {
            window.is_there("delete-removed")
        });
        window.settle();
        assert!(!window.is_locked());
    };
    stays_open(&mut window);
    window.wait_until("the key is there", |_| store.key(vault).is_some());
    window.close();
    let mut window = Window::start_with_key_store(device.dir(), &store, cx).await;
    window.wait_until("the key does not help", |_| store.key(vault).is_none());
    window.assert_only_the_lock_screen_is_there();
    stays_open(&mut window);
    window.click("turn-off-sync");
    window.input(PASSWORD);
    window.press("enter");
    window.input(PASSWORD);
    window.press("enter");
    window.wait_until("there is a new recovery code", |window| {
        window.is_there("recovery-code")
    });
    confirm_recovery_code(&mut window);
    window.wait_until("the sync is off", |window| window.is_there("turn-on-sync"));
    assert!(!window.is_there("still-known"));
    window.press_lock();
    window.unlock();
    assert_eq!(shown_names(&mut window), ["devices"]);
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn a_removed_device_that_has_its_access_back_opens_as_before(cx: &mut TestAppContext) {
    let mut sync = TestSync::start();
    let code = RecoveryCode::random();
    let mut first = sync.first_device_with(&code);
    let (device, store) = sync.another_device(&first);
    let vault = first.with_vault(|vault| vault.id());
    let before = sync.snapshot();
    let mut window = approver(&device, &store, cx).await;
    first.change(|contents| contents.mark_removed(device.id(), RemovalKind::Removed));
    window.wait_until("the vault is locked", |window| {
        window.is_there("was-removed")
    });
    // It would remove the device again.
    sync.run(first.crash());

    sync.roll_back_to(&before);
    unlock_with(&mut window, &code);
    open_settings(&mut window);
    wait_until_up_to_date(&mut window);
    window.wait_until("the key is there", |_| store.key(vault).is_some());
    window.settle();
    window.close();
    approver(&device, &store, cx).await;
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn a_finger_no_longer_opens_the_vault_of_a_removed_device(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let first = sync.first_device();
    let (device, store) = sync.another_device(&first);
    let key = store.key(first.with_vault(|vault| vault.id())).unwrap();
    let quick_unlock = TestQuickUnlock::default();
    quick_unlock.switch_on(&Vault::unlock_with_key(device.dir(), &key).unwrap());
    let mut window = Window::start_with_quick_unlock(device.dir(), &quick_unlock, cx).await;
    window.wait_until("it asks for the finger", |_| quick_unlock.is_asking());
    quick_unlock.confirm();
    window.wait_until("the vault is open", |window| !window.is_locked());

    first.change(|contents| contents.mark_removed(device.id(), RemovalKind::Removed));
    window.wait_until("the lock screen tells why", |window| {
        window.is_there("was-removed")
    });
    assert!(!window.is_there("quick-unlock"));
    window.close();
    let mut window = Window::start_with_quick_unlock(device.dir(), &quick_unlock, cx).await;
    window.settle();
    assert!(window.is_there("sign-in-to-unlock"));
    assert!(!window.is_there("quick-unlock"));
}

/// The sync has stopped before the user finds out who is in the way.
#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn a_removed_device_loses_its_access_although_the_sync_has_stopped(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let mut first = sync.first_device();
    let (device, store) = sync.another_device(&first);
    let (mut third, _) = sync.another_device(&first);
    let mut window = approver(&device, &store, cx).await;
    open_settings(&mut window);
    wait_until_up_to_date(&mut window);
    window.wait_until("it knows all devices", |window| {
        window.tile_labels("devices").len() == 3
    });

    let wait_until_stopped = |window: &mut Window| {
        window.wait_until("the sync has stopped", |window| {
            let problem = window.label("vault-problem");
            problem.is_some_and(|it| it.ends_with("Update CryTerm."))
        });
    };
    let starts_again = |device: &mut TestDevice| {
        sync.run(async {
            device.start();
            device.stopped().await
        })
    };
    sync.run(async {
        first.crash().await;
        third.crash().await;
    });
    sync.block_with_newer_vault();
    wait_until_stopped(&mut window);

    choose(&mut window, first.id(), 1);
    window.click("confirm-removal");
    wait_until_stopped(&mut window);
    assert_eq!(starts_again(&mut first), PROVED);
    choose(&mut window, third.id(), 2);
    window.click("confirm-loss");
    wait_until_stopped(&mut window);
    assert_eq!(starts_again(&mut third), PROVED);

    window.click("delete-from-server");
    window.input("delete");
    window.click("delete-vault");
    window.wait_until("the own vault can take its place", |window| {
        window.is_there("upload-vault")
    });
}

/// It would only have to say so to lock every device out of its Vault.
#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn the_claim_of_the_server_deletes_nothing(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let first = sync.first_device();
    let (device, store) = sync.another_device(&first);
    let mut window = approver(&device, &store, cx).await;
    open_settings(&mut window);
    wait_until_up_to_date(&mut window);

    sync.remove(&device);
    window.wait_until("it tells", |window| window.is_there("delete-removed"));
    assert!(matches!(
        status(device.dir()),
        Ok(VaultStatus::Present { .. })
    ));
    window.click("delete-removed");
    window.click("cancel-deletion");
    window.click("delete-removed");
    window.input("delete");
    window.click("delete-vault");
    window.wait_until("the setup begins", |window| window.is_there("setup"));
    assert!(!window.is_there("was-removed"));
    assert!(matches!(status(device.dir()), Ok(VaultStatus::Missing)));
}
