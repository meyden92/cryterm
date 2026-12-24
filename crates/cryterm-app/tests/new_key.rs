//! A new key for the synced Vault in the app window, after a device was lost or with a new
//! Recovery Code. All tests need the Postgres from `compose.yaml`; `just test-e2e` runs them.

mod support;

use std::time::SystemTime;

use cryterm_app::StoredKeys;
use cryterm_sync::{Stopped, recover};
use cryterm_sync_testing::TestDevice;
use cryterm_vault::{
    Conflict, ConflictId, Contents, EntryValue, HostLogin, HostValue, Identity, IdentityId, Login,
    RecoveryCode, SecretText, Vault,
};
use gpui_kit::TestAppContext;
use support::{
    quick_unlock::TestQuickUnlock,
    session::{Window, confirm_recovery_code},
    sync::{TestSync, approver, choose, open_settings, wait_for_rows, wait_until_up_to_date},
    target, vault_host,
};

const PROVED: Stopped = Stopped::Removed { verified: true };

fn wait_for_code(window: &mut Window) {
    window.wait_until("there is a new recovery code", |window| {
        window.is_there("recovery-code")
    });
}

fn is_valid(sync: &TestSync, code: &str) -> bool {
    let code = RecoveryCode::parse(code).unwrap();
    let new = sync.new_device();
    sync.run(recover(&new.connection(), &code)).is_ok()
}

fn key(device: &TestDevice) -> [u8; 32] {
    device.with_vault(|vault| *vault.key().as_bytes())
}

fn switch_on_quick_unlock(device: &TestDevice, code: &RecoveryCode) -> TestQuickUnlock {
    let quick_unlock = TestQuickUnlock::default();
    quick_unlock.switch_on(&Vault::unlock_with_recovery_code(device.dir(), code).unwrap());
    quick_unlock
}

/// One Host with a key and a password of its own, and one with those of an Identity.
fn fill(device: &TestDevice) {
    let (hosts, identity, other) = device.with_vault(|vault| {
        let seal = |text: &str| vault.seal(&SecretText::new(text.to_owned()));
        let (mut atlas, mut borealis) = (target("lost_atlas", 22), target("lost_borealis", 23));
        atlas.name = "atlas".to_owned();
        borealis.name = "borealis".to_owned();
        atlas.key.name = "anchor".to_owned();
        borealis.key.name = "buoy".to_owned();
        let login = |host: &vault_host::VaultHost, password| Login {
            user: "bosun".to_owned(),
            key: Some(host.key.id),
            password: Some(seal(password)),
        };
        let identity = Identity {
            id: IdentityId::random(),
            name: "harbor".to_owned(),
            login: login(&borealis, "invented identity password"),
            deleted_at: None,
        };
        atlas.login = HostLogin::Own(login(&atlas, "invented host password"));
        borealis.login = HostLogin::Identity(identity.id);
        let other = HostLogin::Own(login(&atlas, "another invented password"));
        (vec![atlas, borealis], identity, other)
    });
    let add = device.with_vault(|vault| -> Box<dyn FnOnce(&mut Contents)> {
        Box::new(vault_host::add(hosts, |text| vault.seal(text)))
    });
    device.change(add);
    device.change(|contents| {
        // Another device had another password for the first one.
        contents.conflicts.push(Conflict {
            id: ConflictId::random(),
            at: SystemTime::now(),
            device: None,
            other: EntryValue::Host(contents.hosts[0].id, HostValue::Login(other)),
        });
        contents.identities.push(identity);
    });
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn a_lost_device_costs_a_new_key_and_shows_what_to_replace(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let old_code = RecoveryCode::random();
    let mut first = sync.first_device_with(&old_code);
    fill(&first);
    first.change(|contents| contents.devices[0].name = "desk".to_owned());
    let (device, store) = sync.another_device(&first);
    let (id, old_key) = (first.with_vault(|vault| vault.id()), key(&first));
    let mut window = approver(&device, &store, cx).await;
    open_settings(&mut window);
    let own = "test device, This device";
    wait_for_rows(&mut window, [own, "desk, Just now"]);

    // One that was sold can turn out to be stolen.
    choose(&mut window, first.id(), 1);
    window.click("confirm-removal");
    wait_for_rows(&mut window, [own, "desk, Removed"]);
    choose(&mut window, first.id(), 0);
    assert_eq!(window.dialogs(), ["Report “desk” as lost?"]);
    window.click("confirm-loss");
    wait_for_code(&mut window);
    let code = confirm_recovery_code(&mut window);
    wait_for_rows(&mut window, [own, "desk, Lost"]);
    let secrets = [
        "SSH key: anchor: atlas",
        "SSH key: buoy: borealis",
        "Password: Host atlas",
        "Password: Identity harbor: borealis",
        "Password: Host atlas, the other value of a conflict",
    ];
    assert_eq!(window.label("lost-secrets"), Some(secrets.join("\n")));
    window.click("close-lost-secrets");
    assert!(!window.is_there("lost-secrets"));
    choose(&mut window, first.id(), 0);
    assert!(window.is_there("lost-secrets"));

    assert_eq!(sync.run(first.stopped()), PROVED);
    assert!(is_valid(&sync, &code));
    assert!(!is_valid(&sync, &old_code.groups().join(" ")));
    window.wait_until("the credential store has the new key", |_| {
        store.key(id).is_some_and(|key| *key.as_bytes() != old_key)
    });
    window.close();
    let mut window = approver(&device, &store, cx).await;
    assert!(!window.is_there("recovery-code"));
}

/// The user has only asked for it here, and has not seen the code of another device.
#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn a_new_recovery_code_waits_until_the_server_has_it(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let old_code = RecoveryCode::random();
    let first = sync.first_device_with(&old_code);
    let (mut device, store) = sync.another_device(&first);
    let quick_unlock = switch_on_quick_unlock(&device, &old_code);
    cx.update(|cx| cx.set_global(StoredKeys::new(Box::new(store.clone()))));
    let mut window = Window::start_with_quick_unlock(device.dir(), &quick_unlock, cx).await;
    window.wait_until("the vault is open", |window| !window.is_locked());
    open_settings(&mut window);
    wait_until_up_to_date(&mut window);

    sync.go_offline(&mut device);
    window.click("new-recovery-code");
    window.click("get-recovery-code");
    window.wait_until("it waits", |window| window.is_there("vault-progress"));
    assert!(!window.is_there("recovery-code"));
    assert!(!window.is_there("quick-unlock-notice"));
    sync.go_online(&mut device);
    wait_for_code(&mut window);
    window.close();

    // It comes again until the user has written it down.
    let mut window = Window::start_with_quick_unlock(device.dir(), &quick_unlock, cx).await;
    wait_for_code(&mut window);
    let code = confirm_recovery_code(&mut window);
    assert!(is_valid(&sync, &code));
    window.press_lock();
    window.settle();
    assert!(!window.is_there("quick-unlock"));
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn a_key_from_another_device_needs_nothing_of_the_user(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let code = RecoveryCode::random();
    let first = sync.first_device_with(&code);
    let (device, store) = sync.another_device(&first);
    let quick_unlock = switch_on_quick_unlock(&device, &code);
    let id = first.with_vault(|vault| vault.id());
    cx.update(|cx| cx.set_global(StoredKeys::new(Box::new(store.clone()))));
    let mut window = Window::start_with_quick_unlock(device.dir(), &quick_unlock, cx).await;
    window.wait_until("the vault is open", |window| !window.is_locked());
    open_settings(&mut window);
    wait_until_up_to_date(&mut window);

    first.request_new_key();
    window.wait_until("the credential store has the new key", |_| {
        store
            .key(id)
            .is_some_and(|it| *it.as_bytes() == key(&first))
    });
    assert!(!window.is_there("recovery-code"));
    window.wait_until("quick unlock is offered again", |window| {
        window.is_there("quick-unlock-notice")
    });

    // A code that another device has made useless goes away by itself.
    window.click("new-recovery-code");
    window.click("get-recovery-code");
    wait_for_code(&mut window);
    first.request_new_key();
    window.wait_until("the app is back", |window| {
        !window.is_there("recovery-code")
    });
    assert_eq!(window.shown_area(), "Settings");
}
