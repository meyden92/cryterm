//! Logging in with a password and answering what a Host asks.

mod support;

use std::time::Duration;

use cryterm_app::{SessionState, host_element_id, logging};
use cryterm_ssh::EndReason;
use cryterm_vault::{Contents, HostId, HostLogin, Identity, IdentityId, Login};
use gpui_kit::{Role, TestAppContext, test::TestWindowExt};
use support::{
    log::Log,
    login_host::{CODE_PROMPT, INSTRUCTIONS, LoginHost, NAME_PROMPT, NEW_PASSWORD_PROMPT},
    session::{Window, data_dir_with_hosts},
    vault_host::VaultHost,
};
use tracing_subscriber::util::SubscriberInitExt;

/// Has spaces at both ends and characters that are longer in UTF-8.
const PASSWORD: &str = " größer als 7 € ";

const NONE_SAVED: &str = "The host wants a password, and none is saved.";
const REJECTED: &str = "The host has rejected the password. Try again.";

/// Connects to the Host in a new tab and trusts it if this is the first time.
fn connect(window: &mut Window, host: &VaultHost) {
    window.sessions(|sessions, window, cx| sessions.open_another(host, window, cx));
    window.look_at_shown();
    window.wait_until("the host answers", |window| {
        window.state() != SessionState::Connecting
    });
    if window.state() == SessionState::AwaitingHostKey {
        window.click("accept-host-key");
        window.wait_until("the host goes on", |window| {
            window.state() != SessionState::Connecting
        });
    }
}

/// Types a password into the open dialog and sends it.
fn log_in(window: &mut Window, password: &str) {
    window.input(password);
    window.press("enter");
}

fn change(window: &mut Window, change: impl FnOnce(&mut Contents) + Send + 'static) {
    window.vault(|vault, cx| vault.change(change, cx).detach());
    window.advance_clock(Duration::ZERO);
}

fn contents<R>(window: &mut Window, read: impl FnOnce(&Contents) -> R) -> R {
    window.vault(|vault, _| read(vault.contents().expect("the vault is open")))
}

/// Whether there is a password in any login of the Vault.
fn has_password(window: &mut Window) -> bool {
    contents(window, |contents| {
        let own = contents.hosts.iter().filter_map(|host| match &host.login {
            HostLogin::Own(login) => Some(login),
            HostLogin::Identity(_) => None,
        });
        let shared = contents.identities.iter().map(|identity| &identity.login);
        own.chain(shared).any(|login| login.password.is_some())
    })
}

/// An Identity without a key and a password.
fn identity(name: &str) -> Identity {
    Identity {
        id: IdentityId::random(),
        name: name.to_owned(),
        login: Login {
            user: "alice".to_owned(),
            key: None,
            password: None,
        },
        deleted_at: None,
    }
}

fn select_host(window: &mut Window, host: &VaultHost) {
    window.draw();
    window.update(|window, cx| window.click(host_element_id(host.id), cx));
    window.advance_clock(Duration::ZERO);
}

/// From the form over a restart to the Host.
#[gpui_kit::test]
async fn logs_in_with_a_saved_password_without_a_question(cx: &mut TestAppContext) {
    let host = LoginHost::new("logins-saved", PASSWORD);
    let atlas = host.target("atlas");
    let dir = data_dir_with_hosts(vec![atlas.clone()]);
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    select_host(&mut window, &atlas);
    window.click("edit-host");
    window.focus("password");
    window.input(PASSWORD);
    window.press("enter");
    assert!(!window.is_there("host-form-title"));

    window.close();
    for entry in std::fs::read_dir(dir.path()).unwrap() {
        let path = entry.unwrap().path();
        let file = std::fs::read(&path).unwrap_or_default();
        let text = String::from_utf8_lossy(&file);
        assert!(!text.contains(PASSWORD.trim()), "{path:?}");
    }
    cx.update(|cx| cx.clear_key_bindings());
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    connect(&mut window, &atlas);
    assert_eq!(window.state(), SessionState::Connected);
    assert_eq!(host.received(), [format!("alice:{PASSWORD}")]);
}

#[gpui_kit::test]
async fn asks_until_the_password_is_right_and_saves_only_that_one(cx: &mut TestAppContext) {
    let log = Log::default();
    let writer = log.clone();
    let subscriber = logging::subscriber("trace,russh=trace", move || writer.clone(), false);
    let _logging = subscriber.set_default();

    let host = LoginHost::new("logins-asks", PASSWORD);
    let atlas = host.target("atlas");
    let mut window = Window::open_with(vec![atlas.clone()], cx).await;
    connect(&mut window, &atlas);
    assert_eq!(window.state(), SessionState::AwaitingLogin);
    let title = Some("Password for alice@atlas".to_owned());
    assert_eq!(window.form_dialog(), title);
    assert_eq!(window.label("password-reason").unwrap(), NONE_SAVED);
    window.click("save-password");
    window.focus("login-password");
    log_in(&mut window, "wrong-secret");
    window.wait_for_state(SessionState::AwaitingLogin);
    assert_eq!(window.form_dialog(), title);
    assert_eq!(window.label("password-reason").unwrap(), REJECTED);

    // The wish to save the wrong one does not count for the next.
    log_in(&mut window, PASSWORD);
    window.wait_for_state(SessionState::Connected);
    window.advance_clock(Duration::ZERO);
    assert!(!has_password(&mut window));

    connect(&mut window, &atlas);
    window.click("save-password");
    window.focus("login-password");
    log_in(&mut window, PASSWORD);
    window.wait_for_state(SessionState::Connected);
    window.advance_clock(Duration::ZERO);
    assert!(has_password(&mut window));
    connect(&mut window, &atlas);
    assert_eq!(window.state(), SessionState::Connected);
    let right = format!("alice:{PASSWORD}");
    let expected = ["alice:wrong-secret", &right, &right, &right];
    assert_eq!(host.received(), expected);

    let log = log.text();
    assert!(!log.is_empty());
    for secret in ["wrong-secret", PASSWORD.trim(), "alice"] {
        assert!(!log.contains(secret), "{secret:?} is in the log:\n{log}");
    }
}

#[gpui_kit::test]
async fn saves_a_password_where_the_login_is(cx: &mut TestAppContext) {
    let host = LoginHost::new("logins-identity", PASSWORD);
    let admin = identity("admin");
    let id = admin.id;
    let hosts = ["atlas", "harbor"].map(|name| {
        let mut target = host.target(name);
        target.login = HostLogin::Identity(id);
        target
    });
    let mut window = Window::open_with(hosts.to_vec(), cx).await;
    change(&mut window, |contents| contents.identities.push(admin));
    connect(&mut window, &hosts[0]);
    let boxes = window.elements(Role::CheckBox);
    let label = "Save password in identity “admin”";
    assert_eq!(boxes[0].label(), Some(label));
    let hint = "2 hosts use this identity.";
    assert_eq!(window.label("identity-hosts").unwrap(), hint);
    window.click("save-password");
    window.focus("login-password");
    log_in(&mut window, PASSWORD);
    window.wait_for_state(SessionState::Connected);
    window.advance_clock(Duration::ZERO);
    let is_saved = contents(&mut window, |contents| {
        contents.identities[0].login.password.is_some()
    });
    assert!(is_saved);
    // So the other Host has it as well.
    connect(&mut window, &hosts[1]);
    assert_eq!(window.state(), SessionState::Connected);
}

/// Something that happens to the Identity or the Host during the question.
type Meanwhile = fn(&mut Contents);

#[gpui_kit::test]
async fn saves_no_password_for_a_login_that_has_changed(cx: &mut TestAppContext) {
    let host = LoginHost::new("logins-changed", PASSWORD);
    let (admin, guest) = (identity("admin"), identity("guest"));
    let mut atlas = host.target("atlas");
    atlas.login = HostLogin::Identity(admin.id);
    let mut window = Window::open_with(vec![atlas.clone()], cx).await;
    let changes: [Meanwhile; 6] = [
        |contents| contents.identities[0].login.user = "root".to_owned(),
        |contents| contents.identities[0].deleted_at = Some(std::time::SystemTime::now()),
        |contents| contents.hosts[0].login = HostLogin::Identity(contents.identities[1].id),
        |contents| {
            contents.hosts[0].login = HostLogin::Own(contents.identities[0].login.clone());
        },
        |contents| contents.hosts[0].address = "192.0.2.7".to_owned(),
        |contents| contents.hosts[0].jump_host = Some(HostId::random()),
    ];
    for meanwhile in changes {
        let (host, identities) = (atlas.host.clone(), vec![admin.clone(), guest.clone()]);
        change(&mut window, |contents| {
            contents.hosts[0] = host;
            contents.identities = identities;
        });
        connect(&mut window, &atlas);
        window.click("save-password");
        window.focus("login-password");
        change(&mut window, meanwhile);
        log_in(&mut window, PASSWORD);
        window.wait_for_state(SessionState::Connected);
        window.advance_clock(Duration::ZERO);
        assert!(!has_password(&mut window));
        assert!(!window.is_there("unsaved-notice"));
    }
}

#[cfg(unix)]
#[gpui_kit::test]
async fn goes_on_if_it_cannot_save_the_password(cx: &mut TestAppContext) {
    use std::{fs, os::unix::fs::PermissionsExt};
    let host = LoginHost::new("logins-unsaved", PASSWORD);
    let atlas = host.target("atlas");
    let dir = data_dir_with_hosts(vec![atlas.clone()]);
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    connect(&mut window, &atlas);
    window.click("save-password");
    window.focus("login-password");
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o500)).unwrap();
    log_in(&mut window, PASSWORD);
    window.wait_for_state(SessionState::Connected);
    window.wait_until("the window tells it", |window| {
        window.is_there("unsaved-notice")
    });
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(window.state(), SessionState::Connected);
}

#[gpui_kit::test]
async fn answers_what_the_host_asks(cx: &mut TestAppContext) {
    let host = LoginHost::with_code("logins-code", PASSWORD, "271828");
    let atlas = host.target("atlas");
    let mut window = Window::open_with(vec![atlas.clone()], cx).await;
    connect(&mut window, &atlas);
    window.click("save-password");
    window.focus("login-password");
    log_in(&mut window, PASSWORD);
    window.wait_for_state(SessionState::AwaitingLogin);
    for is_right in [false, true] {
        assert_eq!(window.form_dialog().unwrap(), "“atlas” asks");
        assert_eq!(window.label("host-text").unwrap(), INSTRUCTIONS);
        assert_eq!(window.label("question-0").unwrap(), CODE_PROMPT);
        assert_eq!(window.label("question-1").unwrap(), NAME_PROMPT);
        assert!(!window.is_there("save-password"));
        assert!(!has_password(&mut window));
        window.input(if is_right { "271828" } else { "314159" });
        window.press("tab");
        window.input("Alice");
        window.press("enter");
        window.wait_until("the host decides", |window| {
            window.state() != SessionState::Connecting
        });
    }
    assert_eq!(window.state(), SessionState::Connected);
    let password = format!("alice:{PASSWORD}");
    let expected = [&*password, "314159", "Alice", "271828", "Alice"];
    assert_eq!(host.received(), expected);
    // The password, not the code.
    window.advance_clock(Duration::ZERO);
    assert!(has_password(&mut window));
    connect(&mut window, &atlas);
    assert_eq!(window.form_dialog().unwrap(), "“atlas” asks");
    assert_eq!(host.received()[5], password);
}

#[gpui_kit::test]
async fn does_not_save_a_password_that_has_expired(cx: &mut TestAppContext) {
    let host = LoginHost::with_expired_password("logins-expired", PASSWORD, "a new one");
    let atlas = host.target("atlas");
    let mut window = Window::open_with(vec![atlas.clone()], cx).await;
    connect(&mut window, &atlas);
    window.click("save-password");
    window.focus("login-password");
    log_in(&mut window, PASSWORD);
    window.wait_for_state(SessionState::AwaitingLogin);
    assert_eq!(window.label("question-0").unwrap(), NEW_PASSWORD_PROMPT);
    log_in(&mut window, "a new one");
    window.wait_for_state(SessionState::Connected);
    window.advance_clock(Duration::ZERO);
    assert!(!has_password(&mut window));
}

#[gpui_kit::test]
async fn gives_each_answer_to_the_session_of_its_tab(cx: &mut TestAppContext) {
    let hosts = [("one", "secret one"), ("two", "secret two")];
    let hosts = hosts.map(|(name, password)| LoginHost::new(&format!("logins-{name}"), password));
    let targets = [hosts[0].target("atlas"), hosts[1].target("harbor")];
    let mut window = Window::open_with(targets.to_vec(), cx).await;
    connect(&mut window, &targets[0]);
    window.input("typed too early");
    connect(&mut window, &targets[1]);
    let title = |name: &str| Some(format!("Password for alice@{name}"));
    assert_eq!(window.form_dialog(), title("harbor"));
    let mark = Some("Needs an answer".to_owned());
    assert_eq!(window.tabs()[1], ("atlas".to_owned(), mark.clone()));

    // What was typed is gone, but the question is still there.
    window.click_tab(1);
    window.look_at_shown();
    assert_eq!(window.form_dialog(), title("atlas"));
    assert_eq!(window.tabs()[2], ("harbor".to_owned(), mark));
    log_in(&mut window, "secret one");
    window.wait_for_state(SessionState::Connected);
    window.click_tab(2);
    window.look_at_shown();
    assert_eq!(window.state(), SessionState::AwaitingLogin);
    log_in(&mut window, "secret two");
    window.wait_for_state(SessionState::Connected);
    assert_eq!(hosts[0].received(), ["alice:secret one"]);
    assert_eq!(hosts[1].received(), ["alice:secret two"]);
}

#[gpui_kit::test]
async fn opens_no_dialog_for_a_tab_in_the_background(cx: &mut TestAppContext) {
    let host = LoginHost::new("logins-background", PASSWORD);
    let atlas = host.target("atlas");
    let mut window = Window::open_with(vec![atlas.clone()], cx).await;
    // From now on, it knows the Host.
    connect(&mut window, &atlas);
    log_in(&mut window, PASSWORD);
    window.wait_for_state(SessionState::Connected);
    window.sessions(|sessions, window, cx| sessions.open_another(&atlas, window, cx));
    window.look_at_shown();
    window.click_tab(0);
    window.wait_for_state(SessionState::AwaitingLogin);
    assert_eq!(window.form_dialog(), None);
    let mark = Some("Needs an answer".to_owned());
    assert_eq!(window.tabs()[2].1, mark);
    window.click_tab(2);
    assert!(window.form_dialog().is_some());
}

#[gpui_kit::test]
async fn ends_the_question_with_its_session(cx: &mut TestAppContext) {
    let host = LoginHost::new("logins-ends", PASSWORD);
    let atlas = host.target("atlas");
    let mut window = Window::open_with(vec![atlas.clone()], cx).await;
    connect(&mut window, &atlas);
    window.press("escape");
    window.wait_for_end(EndReason::ClosedByUser);
    assert_eq!(window.form_dialog(), None);

    window.click("reconnect");
    window.wait_for_state(SessionState::AwaitingLogin);
    window.input("not finished");
    host.hang_up();
    window.wait_until("the session has ended", |window| {
        matches!(window.state(), SessionState::Ended(_))
    });
    assert_eq!(window.form_dialog(), None);
    assert!(window.is_there("session-notice"));

    window.click("reconnect");
    window.wait_for_state(SessionState::AwaitingLogin);
    window.press_lock();
    window.assert_only_the_lock_screen_is_there();
    window.wait_for_end(EndReason::ClosedByUser);
    window.unlock();
    assert_eq!(window.form_dialog(), None);
    assert_eq!(host.received(), [""; 0]);
}

#[gpui_kit::test]
async fn never_shows_a_saved_password(cx: &mut TestAppContext) {
    let host = LoginHost::new("logins-form", "unused");
    let atlas = host.target("atlas");
    let mut window = Window::open_with(vec![atlas.clone()], cx).await;
    window.connect_screen_reader();
    select_host(&mut window, &atlas);
    window.click("edit-host");
    window.focus("password");
    window.input(PASSWORD);
    assert!(!window.accessibility_tree().contains(PASSWORD.trim()));
    window.click("save-host");
    window.click("edit-host");
    assert_eq!(window.label("saved-password").unwrap(), "Saved");
    assert!(!window.is_there("password"));
    assert!(!window.accessibility_tree().contains(PASSWORD.trim()));

    // Copying asks first.
    window.click("copy-password");
    assert_eq!(window.dialogs(), ["Copy the saved password?"]);
    window.press("enter");
    assert_eq!(window.clipboard.text(), None);
    window.click("copy-password");
    window.click("confirm-copy-password");
    assert_eq!(window.clipboard.text().unwrap(), PASSWORD);
    assert_eq!(window.copied(), None);
    window.advance_clock(Duration::from_secs(29));
    assert_eq!(window.clipboard.text().unwrap(), PASSWORD);
    window.advance_clock(Duration::from_secs(1));
    assert_eq!(window.clipboard.text(), None);

    // The field alone replaces nothing.
    window.click("replace-password");
    window.click("save-host");
    window.click("edit-host");
    window.click("replace-password");
    window.input("another one");
    window.click("save-host");
    window.click("edit-host");
    window.click("copy-password");
    window.click("confirm-copy-password");
    assert_eq!(window.clipboard.text().unwrap(), "another one");

    window.click("remove-password");
    window.click("cancel-host");
    assert!(has_password(&mut window));
    window.click("edit-host");
    window.click("remove-password");
    window.click("save-host");
    assert!(!has_password(&mut window));
}
