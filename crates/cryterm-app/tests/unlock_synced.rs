//! Opening a synced Vault, which has no Master Password. The tests that need the
//! Postgres from `compose.yaml` run with `just test-e2e`.

mod support;

use std::time::{Duration, SystemTime};

use cryterm_app::{SessionState, host_element_id};
use cryterm_vault::{Contents, RecoveryCode, Vault};
use gpui_kit::{TestAppContext, test::TestWindowExt};
use support::{
    login_host::LoginHost,
    network::silent_host,
    quick_unlock::TestQuickUnlock,
    session::{PASSWORD, Window},
    sync::{TestSync, data_dir_with_synced_vault},
    vault_host,
};
use tempfile::TempDir;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const BY_CODE: &str = "The recovery code still opens the vault.";
const OTHER_SECRET: &str = "You are signed in, but the sync server has sent something that does \
                            not open this vault.";
const BY_BOTH: &str = "Quick Unlock and the recovery code still open the vault.";

#[track_caller]
fn wait_until_open(window: &mut Window) {
    window.wait_until("the vault is open", |window| !window.is_locked());
}

/// Tries to sign in and returns why that has not opened the Vault.
#[track_caller]
fn fail_to_sign_in(window: &mut Window, sign_in: impl FnOnce(&mut Window)) -> String {
    window.click("sign-in-to-unlock");
    sign_in(window);
    window.wait_until("it says why", |window| window.problem().is_some());
    window.assert_only_the_lock_screen_is_there();
    window.problem().unwrap()
}

fn enter_code(window: &mut Window, code: &str) {
    window.input(code);
    window.press("enter");
}

fn as_text(code: &RecoveryCode) -> String {
    code.groups().join(" ")
}

/// A synced Vault for which Quick Unlock is on, whose server does not exist.
fn switched_on(server: &str) -> (TempDir, TestQuickUnlock, RecoveryCode) {
    let (dir, code) = data_dir_with_synced_vault(server);
    let quick_unlock = TestQuickUnlock::default();
    let mut vault = Vault::unlock_with_recovery_code(dir.path(), &code).unwrap();
    // Only counts for a Master Password.
    let long_ago = SystemTime::now() - 15 * DAY;
    vault
        .change(|contents| contents.settings.password_entered_at = long_ago)
        .unwrap();
    quick_unlock.switch_on(&vault);
    (dir, quick_unlock, code)
}

#[gpui_kit::test]
async fn opens_with_the_recovery_code_without_a_server(cx: &mut TestAppContext) {
    // Nobody listens there any more.
    let (_, port) = silent_host();
    let (dir, code) = data_dir_with_synced_vault(&format!("http://127.0.0.1:{port}"));
    let mut window = Window::start(dir.path(), cx).await;
    for of_a_password in ["unlock", "forgot-password", "quick-unlock"] {
        assert!(!window.is_there(of_a_password), "{of_a_password}");
    }
    let problem = fail_to_sign_in(&mut window, |_| {});
    let no_connection = "There is no connection to the sync server.";
    assert_eq!(problem, format!("{no_connection} {BY_CODE}"));

    window.click("use-recovery-code");
    enter_code(&mut window, "AAAA");
    let incomplete = "This is not a complete recovery code.";
    assert_eq!(window.problem().as_deref(), Some(incomplete));
    window.click("back-to-unlocking");
    window.click("use-recovery-code");
    enter_code(&mut window, &as_text(&RecoveryCode::random()));
    window.wait_until("it is no longer busy", |window| window.problem().is_some());
    let wrong = "This is not the recovery code of this vault.";
    assert_eq!(window.problem().as_deref(), Some(wrong));
    window.click("back-to-unlocking");
    assert_eq!(window.problem(), None);

    // It stays valid, and nobody has to choose a password.
    for _ in 0..2 {
        window.click("use-recovery-code");
        enter_code(&mut window, &as_text(&code));
        wait_until_open(&mut window);
        assert!(!window.is_there("vault-form-title"));
        window.press_lock();
    }
}

#[gpui_kit::test]
async fn opens_with_quick_unlock_without_a_server_and_after_14_days(cx: &mut TestAppContext) {
    let (_, port) = silent_host();
    let (dir, quick_unlock, code) = switched_on(&format!("http://127.0.0.1:{port}"));
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    window.wait_until("it asks", |_| quick_unlock.is_asking());
    let question = "Confirm with your fingerprint, or sign in.";
    assert_eq!(window.label("vault-progress").as_deref(), Some(question));
    quick_unlock.confirm();
    wait_until_open(&mut window);

    // Whoever comes back from the browser is not asked for a finger.
    window.press_lock();
    let problem = fail_to_sign_in(&mut window, |_| {});
    assert!(problem.ends_with(BY_BOTH), "{problem}");
    window.deactivate();
    window.activate();
    window.settle();
    assert_eq!(quick_unlock.questions(), 1);

    // Why signing in has failed no longer matters then.
    let other = Vault::unlock_with_recovery_code(dir.path(), &code).unwrap();
    window.click("quick-unlock");
    window.wait_until("it asks", |_| quick_unlock.is_asking());
    quick_unlock.confirm();
    let in_use = "The vault is already open in another CryTerm. Quit that one first.";
    window.wait_until("it says why", |window| {
        window.problem().as_deref() == Some(in_use)
    });
    drop(other);
}

#[gpui_kit::test]
async fn opens_with_a_finger_while_signing_in(cx: &mut TestAppContext) {
    let (listener, port) = silent_host();
    let (dir, quick_unlock, _) = switched_on(&format!("http://127.0.0.1:{port}"));
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    window.wait_until("it asks", |_| quick_unlock.is_asking());
    window.click("sign-in-to-unlock");
    let connecting = "Connecting to the sync server…";
    assert_eq!(window.label("vault-progress").as_deref(), Some(connecting));
    window.click("cancel-sign-in");
    window.click("sign-in-to-unlock");
    quick_unlock.confirm();
    wait_until_open(&mut window);
    drop(listener);
    window.settle();
    assert!(!window.is_locked());
    assert_eq!(window.opened_url(), None);
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn signs_in_after_locking_and_after_a_restart(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let host = LoginHost::new("unlock-synced", PASSWORD);
    let atlas = host.target("atlas");
    let first = sync.first_device();
    let add = first.with_vault(|vault| -> Box<dyn FnOnce(&mut Contents)> {
        Box::new(vault_host::add(vec![atlas.clone()], |it| vault.seal(it)))
    });
    first.change(add);
    let (device, store) = sync.another_device(&first);
    let mut window = Window::start_with_key_store(device.dir(), &store, cx).await;
    wait_until_open(&mut window);
    window.wait_until("the host has arrived", |window| {
        window.vault(|vault, _| !vault.contents().unwrap().hosts.is_empty())
    });
    window.draw();
    window.update(|window, cx| window.click(host_element_id(atlas.id), cx));
    window.sessions(|sessions, window, cx| sessions.open_another(&atlas, window, cx));
    window.look_at_shown();
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.click("accept-host-key");
    window.wait_until("it asks for the password", |window| {
        window.state() == SessionState::AwaitingLogin
    });
    window.input(PASSWORD);
    window.press("enter");
    window.wait_for_state(SessionState::Connected);
    let tabs = window.tabs();
    window.connect_screen_reader();

    window.press_lock();
    window.click("sign-in-to-unlock");
    window.wait_until("the browser is open", |window| {
        window.opened_url().is_some()
    });
    window.assert_only_the_lock_screen_is_there();
    assert!(!window.accessibility_tree().contains("atlas"));
    for key in ["a", "b", "enter"] {
        window.press(key);
    }
    sync.sign_in(&mut window);
    wait_until_open(&mut window);
    assert_eq!(window.tabs(), tabs);
    assert_eq!(window.state(), SessionState::Connected);
    window.input("typed later");
    window.wait_until("the host gets it", |_| {
        host.typed().len() >= "typed later".len()
    });
    assert_eq!(host.typed(), "typed later");
    window.click_tab(0);
    assert!(window.is_there("edit-host"));
    window.close();

    // Locking has taken the key out of the store, and opening puts it back.
    store.set_missing(true);
    let mut window = Window::start_with_key_store(device.dir(), &store, cx).await;
    window.click("sign-in-to-unlock");
    sync.sign_in(&mut window);
    wait_until_open(&mut window);
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn stays_locked_unless_the_same_user_has_just_signed_in(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let (device, _) = sync.another_device(&sync.first_device());
    let mut window = Window::start(device.dir(), cx).await;
    let mut fail = |reason: &str| {
        let problem = fail_to_sign_in(&mut window, |window| sync.sign_in(window));
        assert_eq!(problem, format!("{reason} {BY_CODE}"));
    };
    sync.sign_in_as("bob");
    fail("You have signed in as somebody else. This vault belongs to another user.");
    sync.sign_in_as("alice");
    sync.take_old_sign_ins(true);
    fail("Signing in was cancelled or has not worked. Try it again.");
    sync.take_old_sign_ins(false);
    sync.give_another_unlock_secret(&device);
    fail(OTHER_SECRET);
    sync.remove(&device);
    fail("This device was removed, so signing in does not open the vault here any more.");
    window.close();

    let (dir, _) = data_dir_with_synced_vault(&sync.url());
    cx.update(|cx| cx.clear_key_bindings());
    let mut window = Window::start(dir.path(), cx).await;
    let problem = fail_to_sign_in(&mut window, |window| sync.sign_in(window));
    let unknown = "The sync server does not know this device any more.";
    assert_eq!(problem, format!("{unknown} {BY_CODE}"));
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn switches_quick_unlock_on_by_signing_in(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let quick_unlock = TestQuickUnlock::default();
    let (device, store) = sync.another_device(&sync.first_device());
    cx.update(|cx| {
        cx.set_global(cryterm_app::StoredKeys::new(Box::new(store)));
    });
    let mut window = Window::start_with_quick_unlock(device.dir(), &quick_unlock, cx).await;
    wait_until_open(&mut window);
    window.click_area("Settings");
    window.wait_until("it is offered", |window| {
        window.is_there("switch-on-quick-unlock")
    });
    assert!(!window.is_there("quick-unlock-password"));
    window.click("switch-on-quick-unlock");
    window.click("cancel-switching-on");
    sync.sign_in_as("bob");
    window.click("switch-on-quick-unlock");
    sync.sign_in(&mut window);
    window.wait_until("it says why not", |window| {
        window.is_there("quick-unlock-problem")
    });
    sync.sign_in_as("alice");
    window.click("switch-on-quick-unlock");
    sync.sign_in(&mut window);
    window.wait_until("it is on", |window| {
        window.is_there("switch-off-quick-unlock")
    });
    assert_eq!(window.label("quick-unlock-problem"), None);

    window.press_lock();
    window.click("quick-unlock");
    window.wait_until("it asks", |_| quick_unlock.is_asking());
    quick_unlock.confirm();
    wait_until_open(&mut window);

    window.click("switch-off-quick-unlock");
    window.wait_until("it is off", |window| {
        window.is_there("switch-on-quick-unlock")
    });
    sync.give_another_unlock_secret(&device);
    window.click("switch-on-quick-unlock");
    sync.sign_in(&mut window);
    window.wait_until("it says why not", |window| {
        window.label("quick-unlock-problem").as_deref() == Some(OTHER_SECRET)
    });
    assert!(!window.is_there("switch-off-quick-unlock"));
}
