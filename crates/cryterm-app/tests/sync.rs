//! Turning the sync on and keeping the Vault in sync, in the app window. The tests that
//! need the Postgres from `compose.yaml` run with `just test-e2e`.

mod support;

use std::path::Path;

use cryterm_app::SessionState;
use cryterm_vault::{Contents, Password, Vault, VaultError};
use gpui_kit::TestAppContext;
use support::{
    network::{accept, silent_host},
    session::{PASSWORD, Window, confirm_recovery_code, data_dir_with_hosts, data_dir_with_vault},
    sync::TestSync,
    target, vault_host,
};

const WRITE_DOWN: &str = "Write down your recovery code";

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

fn wait_until_up_to_date(window: &mut Window) {
    window.wait_until("the vault is up to date", |window| {
        window.label("sync-status").as_deref() == Some("Up to date")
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
