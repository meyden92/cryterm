//! Turning the sync on and keeping the Vault in sync, in the app window. The tests that
//! need the Postgres from `compose.yaml` run with `just test-e2e`.

mod support;

#[cfg(unix)]
use std::{
    fs::{self, Permissions},
    os::unix::fs::PermissionsExt,
};
use std::{path::Path, time::Duration};

use cryterm_app::SessionState;
use cryterm_vault::{Contents, Password, Vault, VaultError};
use gpui_kit::{TestAppContext, px, test::TestWindowExt};
use support::{
    network::{accept, silent_host},
    session::{PASSWORD, Window, confirm_recovery_code, data_dir_with_hosts, data_dir_with_vault},
    sync::{TestSync, wait_until_up_to_date},
    target, vault_host,
};

const WRITE_DOWN: &str = "Write down your recovery code";

/// Long enough for the sidebar to show what has changed.
const A_WHILE: Duration = Duration::from_secs(5);

#[track_caller]
fn assert_indicated(window: &mut Window, text: &str) {
    window.draw();
    window.update(|window, _| {
        let sidebar = window.within("navigation-bottom");
        assert!(sidebar.try_find_by_label(text).is_some());
    });
}

/// Opens the Vault in this folder in a new window, and the settings.
async fn settings<'a>(dir: &Path, cx: &'a mut TestAppContext) -> Window<'a> {
    let mut window = Window::start(dir, cx).await;
    window.unlock();
    window.click_area("Settings");
    // Everything there is in reach without scrolling.
    window.resize(1280., 2000.);
    window
}

/// Enters the address in the settings and signs in.
fn enter_address(window: &mut Window, address: &str) {
    window.click("sync-address");
    window.press("secondary-a");
    window.input(address);
    window.press("enter");
}

fn wait_for_code(window: &mut Window) {
    window.wait_until("the recovery code is there", |window| {
        window.label("vault-form-title").as_deref() == Some(WRITE_DOWN)
    });
}

fn password_opens(dir: &Path) -> bool {
    match Vault::unlock(dir, &Password::new(PASSWORD).unwrap()) {
        Ok(_) => true,
        // It has none any more.
        Err(VaultError::WrongKind) => false,
        Err(error) => panic!("{error}"),
    }
}

fn host_names(window: &mut Window) -> Vec<String> {
    window.vault(|vault, _| {
        let hosts = &vault.contents().unwrap().hosts;
        hosts.iter().map(|host| host.name.clone()).collect()
    })
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn turns_the_sync_on_for_the_vault(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let dir = data_dir_with_hosts(vec![target("synced_host", 22)]);
    let mut window = settings(dir.path(), cx).await;
    assert!(window.is_there("password-proof"));
    let hosts = host_names(&mut window);

    enter_address(&mut window, &sync.url());
    sync.sign_in(&mut window);
    wait_for_code(&mut window);
    let code = window.label("recovery-code");
    // Nothing has changed yet, and the code is still there afterwards.
    window.press_lock();
    assert!(password_opens(dir.path()));
    window.unlock();
    assert_eq!(window.label("recovery-code"), code);
    window.click("typed-group");
    confirm_recovery_code(&mut window);

    wait_until_up_to_date(&mut window);
    assert_eq!(window.label("sync-server"), Some(sync.url()));
    assert_eq!(host_names(&mut window), hosts);
    assert!(!window.is_there("password-proof"));
    window.close();
    assert!(!password_opens(dir.path()));
    cx.update(|cx| cx.clear_key_bindings());
    assert!(Window::start(dir.path(), cx).await.is_locked());
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn changes_nothing_if_the_user_cancels(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let dir = data_dir_with_vault();
    let mut window = settings(dir.path(), cx).await;

    enter_address(&mut window, &sync.url());
    window.wait_until("the browser is open", |window| {
        window.opened_url().is_some()
    });
    window.click("copy-sign-in-link");
    assert_eq!(window.copied(), window.opened_url());
    // The app stays usable meanwhile.
    window.click_area("Hosts");
    window.click_area("Settings");
    window.click("cancel-sync");
    assert!(window.is_there("turn-on-sync"));

    enter_address(&mut window, &sync.url());
    sync.sign_in(&mut window);
    wait_for_code(&mut window);
    window.click("cancel-sync");
    assert!(window.is_there("turn-on-sync"));
    assert!(!window.is_there("recovery-code"));
    window.press_lock();
    window.unlock();
    window.close();
    assert!(password_opens(dir.path()));
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn begins_without_a_master_password(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path().join("CryTerm");
    let mut window = Window::start(&dir, cx).await;
    window.click("set-up-sync");
    window.click("back-to-setup");
    assert_eq!(window.form_title(), "Create your vault");
    window.click("set-up-sync");

    window.input(&sync.url());
    window.press("enter");
    sync.sign_in(&mut window);
    wait_for_code(&mut window);
    assert!(!dir.exists());
    confirm_recovery_code(&mut window);
    window.wait_until("the app is there", |window| {
        !window.is_there("vault-form-title")
    });
    assert_eq!(window.shown_tab(), "Vault");
    window.click_area("Settings");
    wait_until_up_to_date(&mut window);
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn does_not_replace_a_vault_on_the_server(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let _first = sync.first_device();
    let dir = data_dir_with_vault();
    let mut window = settings(dir.path(), cx).await;
    enter_address(&mut window, &sync.url());
    sync.sign_in(&mut window);
    window.wait_until("it tells about the other vault", |window| {
        window.is_there("join-sync")
    });
    assert!(!window.is_there("recovery-code"));
    window.click("cancel-sync");
    assert!(window.is_there("turn-on-sync"));
    window.close();
    assert!(password_opens(dir.path()));
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn leaves_the_session_of_a_host_that_another_device_changes(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let (listener, port) = silent_host();
    let host = target("changed_elsewhere", port).named("atlas");
    let first = sync.first_device();
    let add = first.with_vault(|vault| -> Box<dyn FnOnce(&mut Contents)> {
        Box::new(vault_host::add(vec![host.clone()], |it| vault.seal(it)))
    });
    first.change(add);
    let (device, store) = sync.another_device(&first);
    let mut window = Window::start_with_key_store(device.dir(), &store, cx).await;
    window.wait_until("the vault is open", |window| !window.is_locked());
    window.wait_until("the host has arrived", |window| {
        host_names(window) == ["atlas"]
    });
    window.sessions(|sessions, window, cx| sessions.connect(&host, window, cx));
    window.look_at_shown();
    let tabs = window.tabs();
    let _connection = accept(&listener);

    let changes: [fn(&mut Contents); 2] = [
        |contents| {
            contents.hosts[0].name = "borealis".to_owned();
            contents.hosts[0].address = "192.0.2.10".to_owned();
        },
        |contents| contents.purge_host(contents.hosts[0].id),
    ];
    for (change, names) in changes.into_iter().zip([vec!["borealis"], vec![]]) {
        first.change(change);
        window.wait_until("the change has arrived", |window| {
            host_names(window) == names
        });
        assert_eq!(window.tabs(), tabs);
        assert_eq!(window.state(), SessionState::Connecting);
    }

    // And back again.
    window.vault(|vault, cx| {
        let add = |contents: &mut Contents| contents.hosts.push(host.host);
        vault.change(add, cx).detach();
    });
    window.wait_until("the other device has it", |_| {
        first
            .contents()
            .hosts
            .iter()
            .any(|host| host.name == "atlas")
    });
}

/// The sidebar shows only what lasts, and leads to what the user can do.
#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn shows_how_the_sync_is_going(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let first = sync.first_device();
    let (mut device, store) = sync.another_device(&first);
    let mut window = Window::start_with_key_store(device.dir(), &store, cx).await;
    window.wait_until("the vault is open", |window| !window.is_locked());
    window.click_area("Settings");
    wait_until_up_to_date(&mut window);
    window.advance_clock(A_WHILE);
    assert_indicated(&mut window, "Up to date");

    let is_offline = |window: &mut Window| {
        let problem = window.problem();
        problem.is_some_and(|text| text.starts_with("Offline. There is no connection"))
    };
    // Twice for a short time is not once for a long time.
    for _ in 0..2 {
        sync.go_offline(&mut device);
        window.wait_until("it is offline", is_offline);
        window.advance_clock(A_WHILE / 2);
        assert_indicated(&mut window, "Up to date");
        sync.go_online(&mut device);
        wait_until_up_to_date(&mut window);
    }
    window.advance_clock(A_WHILE);
    assert_indicated(&mut window, "Up to date");

    sync.go_offline(&mut device);
    window.wait_until("it is offline", is_offline);
    window.advance_clock(A_WHILE);
    assert_indicated(&mut window, "Offline for less than 1 min");
    sync.go_online(&mut device);
    wait_until_up_to_date(&mut window);
    window.advance_clock(A_WHILE);

    sync.sign_out(&device);
    window.wait_until("it has stopped", |window| window.is_there("sign-in-again"));
    window.advance_clock(A_WHILE);
    assert_indicated(&mut window, "Sync needs you");
    window.click_area("Hosts");
    window.resize(1280., 500.);
    window.click_area("Sync needs you");
    window.draw();
    window.update(|window, _| {
        assert!(window.find("sign-in-again").bounds().bottom() < px(500.));
    });
    window.resize(1280., 2000.);
    window.click("sign-in-again");
    window.click("cancel-signing-in-again");
    window.click("sign-in-again");
    sync.sign_in_as("bob");
    sync.sign_in(&mut window);
    window.wait_until("it says why not", |window| {
        window.is_there("sign-in-problem")
    });
    sync.sign_in_as("alice");
    window.click("sign-in-again");
    sync.sign_in(&mut window);
    wait_until_up_to_date(&mut window);
    window.press_lock();
    window.assert_only_the_lock_screen_is_there();
}

/// Such as when the drive is full.
#[cfg(unix)]
#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn goes_on_once_the_vault_can_be_written_again(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let first = sync.first_device();
    let (device, store) = sync.another_device(&first);
    let mut window = Window::start_with_key_store(device.dir(), &store, cx).await;
    window.wait_until("the vault is open", |window| !window.is_locked());
    window.click_area("Settings");
    wait_until_up_to_date(&mut window);
    window.advance_clock(A_WHILE);

    let set_mode = |mode| {
        let mode = Permissions::from_mode(mode);
        fs::set_permissions(device.dir(), mode).unwrap();
    };
    set_mode(0o500);
    let host = target("full_drive", 22).named("atlas").host;
    first.change(|contents| contents.hosts.push(host));
    window.wait_until("it is not saved", |window| {
        let problem = window.problem();
        problem.is_some_and(|text| text.starts_with("Not synced. "))
    });
    assert!(host_names(&mut window).is_empty());
    window.advance_clock(A_WHILE);
    assert_indicated(&mut window, "Not saved");
    set_mode(0o700);
    wait_until_up_to_date(&mut window);
    assert_eq!(host_names(&mut window), ["atlas"]);
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn waits_a_moment_for_the_sync_before_it_quits(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let first = sync.first_device();
    for answers in [true, false] {
        let (device, store) = sync.another_device(&first);
        cx.update(|cx| cx.clear_key_bindings());
        let mut window = Window::start_with_key_store(device.dir(), &store, &mut *cx).await;
        window.wait_until("the vault is open", |window| !window.is_locked());
        window.click_area("Settings");
        wait_until_up_to_date(&mut window);
        if !answers {
            device.stop_answers();
        }
        let name = format!("answers-{answers}");
        let host = target("quit", 22).named(&name).host;
        window.vault(|vault, cx| {
            let add = |contents: &mut Contents| contents.hosts.push(host);
            vault.change(add, cx).detach();
        });
        window.wait_until("it sends", |window| {
            window.label("sync-status").as_deref() == Some("Syncing…")
        });
        window.press_quit();
        assert!(window.is_open());
        if answers {
            window.wait_until("it has quit", |window| !window.is_open());
        } else {
            window.advance_clock(Duration::from_secs(2));
            assert!(!window.is_open());
        }
        let has_it = || first.contents().hosts.iter().any(|host| host.name == name);
        if answers {
            // The server has it, but the other device still has to get it from there.
            window.wait_until("the other device has it", |_| has_it());
        } else {
            assert!(!has_it());
        }
    }
}

#[gpui_kit::test]
async fn tells_what_is_wrong_with_the_address(cx: &mut TestAppContext) {
    let dir = data_dir_with_vault();
    let mut window = settings(dir.path(), cx).await;
    // Nobody listens there any more.
    let (_, port) = silent_host();
    let unreachable = format!("http://127.0.0.1:{port}");
    for (address, problem) in [
        ("", "This is not the address of a server."),
        (
            "http://sync.example.org",
            "CryTerm only connects over https://, unless the server is on this device.",
        ),
        (
            unreachable.as_str(),
            "There is no connection to the sync server.",
        ),
    ] {
        enter_address(&mut window, address);
        window.wait_until("it tells what is wrong", |window| {
            window.problem().as_deref() == Some(problem)
        });
        assert!(window.is_there("turn-on-sync"));
    }
    assert_eq!(window.opened_url(), None);
}
