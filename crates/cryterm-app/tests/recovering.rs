//! Getting at the Vault on the Sync Server without another device, in the app window. All
//! tests need the Postgres from `compose.yaml`; `just test-e2e` runs them.

mod support;

use cryterm_sync::Stopped;
use cryterm_sync_testing::{TestDevice, host};
use cryterm_vault::{Contents, RecoveryCode};
use gpui_kit::TestAppContext;
use support::{
    session::{Window, confirm_recovery_code, data_dir_with_hosts},
    sync::{
        TestSync, add_host, approver, host_names, open_settings, shown_names, sign_in,
        wait_until_up_to_date,
    },
    target,
};

/// The device had the Vault that is not on the server any more.
fn finds_another_vault(sync: &TestSync, device: &mut TestDevice) {
    let reason = Stopped::NeedsApproval { is_other: true };
    assert_eq!(sync.run(device.stopped()), reason);
}

/// Goes past the Vault on the server until there is a new Recovery Code.
fn start_over(window: &mut Window) {
    window.click("have-neither");
    window.input("delete");
    window.click("delete-vault");
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn the_recovery_code_gets_the_vault(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let code = RecoveryCode::random();
    let first = sync.first_device_with(&code);
    add_host(&first, "atlas");
    let dir = data_dir_with_hosts(vec![target("recovering", 2022).named("borealis")]);
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    open_settings(&mut window);
    window.click("sync-address");
    window.press("secondary-a");
    sign_in(&mut window, &sync);

    window.click("use-recovery-code");
    window.press_lock();
    window.unlock();
    assert_eq!(window.problem(), None);
    window.click("use-recovery-code");
    window.input("0000");
    window.press("enter");
    let incomplete = "This is not a complete recovery code.";
    assert_eq!(window.problem().as_deref(), Some(incomplete));
    window.press("secondary-a");
    window.input(&RecoveryCode::random().groups().join(" "));
    window.press("enter");
    window.wait_until("it is the wrong one", |window| {
        window.problem().as_deref() == Some("This is not the recovery code of this vault.")
    });
    assert_eq!(shown_names(&mut window), ["borealis"]);
    window.input(&code.groups().join(" "));
    window.press("enter");
    wait_until_up_to_date(&mut window);

    let both = ["atlas", "borealis"];
    assert_eq!(shown_names(&mut window), both);
    window.wait_until("the other device has it as well", |_| {
        host_names(&first.contents()) == both
    });
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn a_new_installation_can_begin_with_an_empty_vault(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let mut lost = sync.first_device();
    add_host(&lost, "atlas");
    sync.run(lost.wait_until_up_to_date());
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path().join("CryTerm");
    let mut window = Window::start(&dir, cx).await;
    window.click("set-up-sync");
    sign_in(&mut window, &sync);

    window.click("have-neither");
    // Only the whole word deletes anything.
    window.input("delet");
    window.press("enter");
    assert!(window.is_there("delete-vault"));
    window.input("e");
    window.press("enter");
    assert!(window.is_there("recovery-code"));
    window.click("cancel-joining");
    assert!(window.is_there("join-sync"));
    assert!(!dir.exists());

    sync.let_sign_ins_age();
    start_over(&mut window);
    confirm_recovery_code(&mut window);
    sync.sign_in(&mut window);
    window.wait_until("the app is there", |window| {
        !window.is_there("vault-form-title")
    });
    open_settings(&mut window);
    wait_until_up_to_date(&mut window);
    assert!(shown_names(&mut window).is_empty());
    finds_another_vault(&sync, &mut lost);
    assert_eq!(host_names(&lost.contents()), ["atlas"]);
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn the_vault_here_can_replace_the_one_on_the_server(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let first = sync.first_device();
    add_host(&first, "atlas");
    let (device, store) = sync.another_device(&first);
    let mut window = approver(&device, &store, cx).await;
    open_settings(&mut window);
    wait_until_up_to_date(&mut window);

    let mut other_first = sync.begin_anew();
    add_host(&other_first, "borealis");
    window.wait_until("it needs an approval", |window| {
        window.is_there("join-sync")
    });
    let reason = window.label("join-sync").unwrap();
    assert!(reason.contains("another vault"), "{reason}");
    assert_eq!(shown_names(&mut window), ["atlas"]);
    start_over(&mut window);
    confirm_recovery_code(&mut window);
    wait_until_up_to_date(&mut window);

    assert_eq!(shown_names(&mut window), ["atlas"]);
    finds_another_vault(&sync, &mut other_first);
    assert_eq!(host_names(&other_first.contents()), ["borealis"]);
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn a_device_that_the_server_has_lost_comes_back(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let code = RecoveryCode::random();
    let first = sync.first_device_with(&code);
    add_host(&first, "atlas");
    let (device, store) = sync.another_device(&first);
    let mut window = approver(&device, &store, cx).await;
    open_settings(&mut window);
    wait_until_up_to_date(&mut window);

    sync.forget(&device);
    window.wait_until("it knows why", |window| {
        let problem = window.problem();
        problem.is_some_and(|text| text.contains("does not know this device"))
    });
    window.vault(|vault, cx| {
        let add = |contents: &mut Contents| contents.hosts.push(host("borealis"));
        vault.change(add, cx).detach();
    });
    let calls = store.calls();
    window.click("sign-in-again");
    sync.sign_in(&mut window);
    window.wait_until("it needs access", |window| window.is_there("join-sync"));
    window.click("use-recovery-code");
    window.input(&code.groups().join(" "));
    window.press("enter");
    wait_until_up_to_date(&mut window);

    let both = ["atlas", "borealis"];
    assert_eq!(shown_names(&mut window), both);
    window.wait_until("the other device has it as well", |_| {
        host_names(&first.contents()) == both
    });
    let contents = window.vault(|vault, _| vault.contents().unwrap().clone());
    let removed = contents.devices.iter().filter(|it| it.removed.is_some());
    assert_eq!(removed.count(), 1);
    // The key is the same, so the credential store keeps what opens the Vault.
    assert!(store.key(first.with_vault(|vault| vault.id())).is_some());
    assert_eq!(store.calls(), calls);
}

/// The server has lost everything, or somebody was interrupted while starting over.
#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn the_vault_goes_to_a_server_that_has_none_any_more(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let first = sync.first_device();
    add_host(&first, "atlas");
    let (device, store) = sync.another_device(&first);
    let mut window = approver(&device, &store, cx).await;
    open_settings(&mut window);
    wait_until_up_to_date(&mut window);

    sync.lose_vaults();
    sync.forget(&device);
    window.wait_until("it knows why", |window| window.is_there("sign-in-again"));
    window.click("sign-in-again");
    sync.sign_in(&mut window);
    window.wait_until("it can go there again", |window| {
        window.is_there("upload-vault")
    });
    assert!(!window.is_there("have-neither"));
    window.click("upload-vault");
    confirm_recovery_code(&mut window);
    wait_until_up_to_date(&mut window);
    assert_eq!(shown_names(&mut window), ["atlas"]);
}
