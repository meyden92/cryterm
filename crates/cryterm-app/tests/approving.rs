//! Device Approvals in the app window, on the new device and on the one that has the
//! Vault. All tests need the Postgres from `compose.yaml`; `just test-e2e` runs them.

mod support;

use std::path::Path;

use cryterm_app::SessionState;
use cryterm_sync::EndOfApproval;
use cryterm_sync_testing::{TestApproval, TestDevice};
use cryterm_vault::{AutoLock, Contents, Password, Vault, VaultError};
use gpui_kit::TestAppContext;
use support::{
    key_store::TestKeyStore,
    login_host::LoginHost,
    session::{PASSWORD, Window, data_dir_with_hosts},
    sync::TestSync,
    target, vault_host,
};

const NOTICE: &str = "new-device-notice";
const LOCKED: &str = "The approval has ended, because the vault was locked.";

fn add_host(device: &TestDevice, name: &str) {
    let host = target(name, 22).named(name).host;
    device.change(|contents| contents.hosts.push(host));
}

fn host_names(contents: &Contents) -> Vec<String> {
    let mut names: Vec<_> = contents.hosts.iter().map(|it| it.name.clone()).collect();
    names.sort();
    names
}

fn shown_names(window: &mut Window) -> Vec<String> {
    window.vault(|vault, _| host_names(vault.contents().unwrap()))
}

/// Opens the settings, where everything is in reach without scrolling.
fn open_settings(window: &mut Window) {
    window.click_area("Settings");
    window.resize(1280., 2000.);
}

/// Signs in at the server until it is clear that the Vault is there already.
fn sign_in(window: &mut Window, sync: &TestSync) {
    window.input(&sync.url());
    window.press("enter");
    sync.sign_in(window);
    window.wait_until("it asks for another device", |window| {
        window.is_there("join-sync")
    });
}

fn wait_until_up_to_date(window: &mut Window) {
    window.wait_until("the vault is up to date", |window| {
        window.label("sync-status").as_deref() == Some("Up to date")
    });
}

/// The number that the window shows, and what the other device asks its user.
fn questions<Q, T>(window: &mut Window, other: &mut TestApproval<Q, T>) -> (String, Q) {
    let mut question = None;
    window.wait_until("both show a number", |window| {
        question = question.take().or_else(|| other.question_now());
        question.is_some() && window.is_there("comparison-number")
    });
    (
        window.label("comparison-number").unwrap(),
        question.unwrap(),
    )
}

/// The app on a device that has the Vault of the other one.
async fn approver<'a>(
    device: &TestDevice,
    store: &TestKeyStore,
    cx: &'a mut TestAppContext,
) -> Window<'a> {
    let mut window = Window::start_with_key_store(device.dir(), store, cx).await;
    window.wait_until("the vault is open", |window| !window.is_locked());
    window
}

fn wait_for_notice(window: &mut Window) {
    window.wait_until("it tells about the new device", |window| {
        window.is_there(NOTICE)
    });
}

fn password_opens(dir: &Path) -> bool {
    match Vault::unlock(dir, &Password::new(PASSWORD).unwrap()) {
        Ok(_) => true,
        Err(VaultError::WrongKind) => false,
        Err(error) => panic!("{error}"),
    }
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn a_vault_becomes_one_with_that_of_the_other_devices(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let mut first = sync.first_device();
    add_host(&first, "atlas");
    let dir = data_dir_with_hosts(vec![target("borealis", 2022).named("borealis")]);
    // The user has chosen to keep it open.
    let store = TestKeyStore::default();
    let password = Password::new(PASSWORD).unwrap();
    let mut vault = Vault::unlock(dir.path(), &password).unwrap();
    vault
        .change(|contents| contents.settings.auto_lock = AutoLock::Never)
        .unwrap();
    let id = vault.id();
    store.put(id, vault.key());
    drop(vault);
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    window.wait_until("the vault is open", |window| !window.is_locked());
    open_settings(&mut window);
    window.click("sync-address");
    window.press("secondary-a");
    sign_in(&mut window, &sync);

    // Nothing has changed after any of these.
    window.click("ask-another-device");
    window.click("cancel-joining");
    window.click("ask-another-device");
    let request = sync.run(first.request());
    let mut other = sync.run(async { first.approve(request) });
    let (number, question) = questions(&mut window, &mut other);
    assert_eq!(number, question.number.to_string());
    window.click("numbers-differ");
    window.wait_until("it has ended", |window| window.problem().is_some());
    assert_eq!(sync.run(other.result()), Err(EndOfApproval::DeclinedThere));
    window.click("ask-another-device");
    let request = sync.run(first.request());
    let mut other = sync.run(async { first.approve(request) });
    questions(&mut window, &mut other);
    window.press_lock();
    window.assert_only_the_lock_screen_is_there();
    assert_eq!(sync.run(other.result()), Err(EndOfApproval::DeclinedThere));
    assert!(password_opens(dir.path()));
    window.unlock();
    assert_eq!(window.problem().as_deref(), Some(LOCKED));
    assert_eq!(shown_names(&mut window), ["borealis"]);

    window.click("ask-another-device");
    let request = sync.run(first.request());
    let mut other = sync.run(async { first.approve(request) });
    questions(&mut window, &mut other);
    window.click("numbers-match");
    other.answer(true);
    wait_until_up_to_date(&mut window);
    assert_eq!(sync.run(other.result()), Ok(()));
    let both = ["atlas", "borealis"];
    assert_eq!(shown_names(&mut window), both);
    window.wait_until("the other device has it as well", |_| {
        host_names(&first.contents()) == both
    });
    let new_id = first.with_vault(|vault| vault.id());
    window.wait_until("the store has the other key", |_| {
        store.key(id).is_none() && store.key(new_id).is_some()
    });
    window.close();
    assert!(!password_opens(dir.path()));
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn a_new_installation_gets_the_vault(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let mut first = sync.first_device();
    add_host(&first, "atlas");
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path().join("CryTerm");
    let mut window = Window::start(&dir, cx).await;
    window.click("set-up-sync");
    sign_in(&mut window, &sync);
    window.click("ask-another-device");
    let request = sync.run(first.request());
    let mut other = sync.run(async { first.approve(request) });
    questions(&mut window, &mut other);
    other.answer(true);
    assert!(!dir.exists());
    window.click("numbers-match");
    window.wait_until("the app is there", |window| {
        !window.is_there("vault-form-title")
    });
    assert_eq!(window.shown_tab(), "Vault");
    open_settings(&mut window);
    wait_until_up_to_date(&mut window);
    assert_eq!(shown_names(&mut window), ["atlas"]);
}

/// What it has changed meanwhile is still there.
#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn a_device_without_access_gets_it_back(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let mut first = sync.first_device();
    add_host(&first, "atlas");
    let (device, store) = sync.another_device(&first);
    let mut window = approver(&device, &store, cx).await;
    open_settings(&mut window);
    wait_until_up_to_date(&mut window);
    sync.take_access(&device);
    window.wait_until("it needs an approval", |window| {
        window.is_there("join-sync")
    });
    let host = target("borealis", 2022).named("borealis").host;
    window.vault(|vault, cx| {
        let add = |contents: &mut Contents| contents.hosts.push(host);
        vault.change(add, cx).detach();
    });

    window.click("ask-another-device");
    let request = sync.run(first.request());
    let mut other = sync.run(async { first.approve(request) });
    questions(&mut window, &mut other);
    assert!(!window.is_there("another-vault"));
    window.click("numbers-match");
    other.answer(true);
    wait_until_up_to_date(&mut window);
    let both = ["atlas", "borealis"];
    assert_eq!(shown_names(&mut window), both);
    window.wait_until("the other device has it as well", |_| {
        host_names(&first.contents()) == both
    });
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn says_if_the_other_device_has_another_vault(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let first = sync.first_device();
    add_host(&first, "atlas");
    let (device, store) = sync.another_device(&first);
    let mut window = approver(&device, &store, cx).await;
    open_settings(&mut window);
    wait_until_up_to_date(&mut window);

    let mut other_first = sync.begin_anew();
    window.wait_until("it needs an approval", |window| {
        window.is_there("join-sync")
    });
    window.click("ask-another-device");
    let request = sync.run(other_first.request());
    let mut other = sync.run(async { other_first.approve(request) });
    questions(&mut window, &mut other);
    assert!(window.is_there("another-vault"));
    window.click("numbers-match");
    other.answer(true);
    wait_until_up_to_date(&mut window);
    assert_eq!(shown_names(&mut window), ["atlas"]);
    window.wait_until("the other device has it as well", |_| {
        host_names(&other_first.contents()) == ["atlas"]
    });
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn approves_a_new_device_without_taking_the_keyboard(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let mut first = sync.first_device();
    let host = LoginHost::new("approving", "correct horse");
    let host = (host.target("approving"), host);
    let add = first.with_vault(|vault| -> Box<dyn FnOnce(&mut Contents)> {
        Box::new(vault_host::add(vec![host.0.clone()], |it| vault.seal(it)))
    });
    first.change(add);
    let (device, store) = sync.another_device(&first);
    let mut window = approver(&device, &store, cx).await;
    window.wait_until("the host has arrived", |window| {
        shown_names(window) == ["approving"]
    });
    window.sessions(|sessions, window, cx| sessions.connect(&host.0, window, cx));
    window.look_at_shown();
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.click("accept-host-key");
    window.wait_for_state(SessionState::AwaitingLogin);
    window.input("correct horse");
    window.press("enter");
    window.wait_for_state(SessionState::Connected);

    // The notice waits until the user is done.
    let new = sync.new_device();
    let mut joining = sync.run(async { new.join() });
    window.input("sudo ");
    wait_for_notice(&mut window);
    window.input("reboot");
    window.press("enter");
    window.wait_until("everything has arrived", |_| {
        host.1.typed() == "sudo reboot\r"
    });
    assert_eq!(window.form_dialog(), None);
    window.click("dismiss-new-device-notice");
    assert!(!window.is_there(NOTICE));

    // Another device answers.
    joining.result.abort();
    joining = sync.run(async { new.join() });
    wait_for_notice(&mut window);
    let request = sync.run(first.request());
    let other = sync.run(async { first.approve(request) });
    window.wait_until("nobody has to answer any more", |window| {
        !window.is_there(NOTICE)
    });
    other.result.abort();
    assert_eq!(
        sync.run(joining.result()).err(),
        Some(EndOfApproval::DeclinedThere)
    );

    let mut joining = sync.run(async { new.join() });
    wait_for_notice(&mut window);
    window.click("compare-with-new-device");
    assert!(!window.is_there(NOTICE));
    let title = "Approve a new device";
    assert_eq!(window.form_dialog().as_deref(), Some(title));
    let (number, question) = questions(&mut window, &mut joining);
    assert_eq!(number, question.number.to_string());
    let text = window.label("new-device").unwrap();
    assert!(text.starts_with("“test device” wants your vault"), "{text}");
    window.click("numbers-match");
    window.wait_until("it is approved", |window| {
        window.is_there("device-approved")
    });
    window.click("close-approval");
    assert_eq!(window.form_dialog(), None);
    joining.answer(true);
    let key = sync.run(joining.result()).unwrap();
    let new = sync.run(new.has_joined(key));
    assert_eq!(host_names(&new.contents()), ["approving"]);
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn approves_nothing_once_the_vault_has_locked(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let first = sync.first_device();
    let (device, store) = sync.another_device(&first);
    let mut window = approver(&device, &store, cx).await;
    let new = sync.new_device();
    let declined = Some(EndOfApproval::DeclinedThere);

    // Only a click on the button says yes.
    let answers: [fn(&mut Window); 4] = [
        |window| window.click("numbers-differ"),
        |window| window.press("escape"),
        |window| window.press("enter"),
        |window| window.press_lock(),
    ];
    for answer in answers {
        let mut joining = sync.run(async { new.join() });
        wait_for_notice(&mut window);
        window.click("compare-with-new-device");
        questions(&mut window, &mut joining);
        answer(&mut window);
        window.wait_until("the other one knows", |_| joining.result.is_finished());
        assert_eq!(sync.run(joining.result()).err(), declined);
        assert!(!sync.run(new.has_access()));
        if window.is_there("close-approval") {
            window.click("close-approval");
        }
        assert_eq!(window.form_dialog(), None);
    }
    assert!(window.is_locked());
    assert!(window.is_there("ended-approval-notice"));
    window.click("dismiss-ended-approval-notice");
    window.assert_only_the_lock_screen_is_there();
}
