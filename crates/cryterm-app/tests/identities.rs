//! Making, changing, deleting and using Identities.

mod support;

use std::time::{Duration, SystemTime};

use cryterm_app::{SessionState, host_element_id};
use cryterm_ssh::EndReason;
use cryterm_vault::{Contents, Host, HostLogin, Identity, IdentityId, KeyId, Login, Password};
use gpui_kit::{Role, TestAppContext, test::TestWindowExt};
use support::{
    network::{accept, silent_host},
    session::{PASSWORD, Window, confirm_recovery_code, data_dir_with_hosts},
    vault_host::{VaultHost, VaultKey},
};

/// Something that the user does.
type Step = fn(&mut Window);

/// Every test uses a name of its own.
fn key(test: &str) -> VaultKey {
    VaultKey::generate(&format!("identities-{test}"))
}

/// A Host that nobody connects to.
fn host(name: &str, key: &VaultKey) -> VaultHost {
    VaultHost::new("192.0.2.10", 22, "alice", key.clone()).named(name)
}

fn identity(name: &str, user: &str, key: KeyId) -> Identity {
    Identity {
        id: IdentityId::random(),
        name: name.to_owned(),
        login: Login {
            user: user.to_owned(),
            key: Some(key),
            password: None,
        },
        deleted_at: None,
    }
}

fn change(window: &mut Window, change: impl FnOnce(&mut Contents) + Send + 'static) {
    window.vault(|vault, cx| vault.change(change, cx).detach());
    window.advance_clock(Duration::ZERO);
}

fn contents<R>(window: &mut Window, read: impl FnOnce(&Contents) -> R) -> R {
    window.vault(|vault, _| read(vault.contents().expect("the vault is open")))
}

fn stored_host(window: &mut Window, name: &str) -> Host {
    contents(window, |contents| {
        let mut hosts = contents.hosts.iter();
        hosts.find(|host| host.name == name).unwrap().clone()
    })
}

fn stored_identities(window: &mut Window) -> Vec<Identity> {
    contents(window, |contents| contents.identities.clone())
}

/// Every row of a list in the Area "Keys" with its cells, and whether it is
/// selected.
fn rows(window: &mut Window, list: &'static str) -> Vec<(Vec<String>, bool)> {
    let cells = window.elements(Role::Label);
    let rows = window.elements(Role::ListBoxOption).into_iter();
    rows.filter(|row| row.path().contains(&list.into()))
        .map(|row| {
            let cells = cells
                .iter()
                .filter(|cell| cell.path().starts_with(row.path()));
            let cells = cells.map(|cell| cell.label().unwrap().to_owned()).collect();
            (cells, row.selected() == Some(true))
        })
        .collect()
}

/// The names in both lists, the selected one with a star.
fn names(window: &mut Window) -> Vec<String> {
    let identities = rows(window, "identities").into_iter();
    let all = identities.chain(rows(window, "keys"));
    all.map(|(cells, is_selected)| format!("{}{}", cells[0], if is_selected { "*" } else { "" }))
        .collect()
}

fn select_host(window: &mut Window, name: &str) {
    let id = stored_host(window, name).id;
    window.draw();
    window.update(|window, cx| window.click(host_element_id(id), cx));
    window.advance_clock(Duration::ZERO);
}

/// Replaces what is in the field.
fn fill(window: &mut Window, field: &'static str, text: &str) {
    window.focus(field);
    let is_mac = cfg!(target_os = "macos");
    window.press(if is_mac { "cmd-a" } else { "ctrl-a" });
    window.press("backspace");
    window.input(text);
}

/// Presses a button with the keyboard.
fn press(window: &mut Window, button: &'static str) {
    window.focus(button);
    window.press("enter");
}

/// Opens a menu with the keyboard and chooses the entry at this position.
fn choose(window: &mut Window, menu: &'static str, position: usize) {
    press(window, menu);
    for _ in 0..=position {
        window.press("down");
    }
    window.press("enter");
}

fn use_identity(window: &mut Window) {
    window.focus("own-login");
    window.press("right");
}

fn use_own_login(window: &mut Window) {
    window.focus("use-identity");
    window.press("left");
}

fn show_hosts(window: &mut Window) {
    window.toggle_palette();
    window.choose("hosts");
}

fn is_disabled(window: &mut Window, button: &'static str) -> bool {
    window.draw();
    window.update(|window, _| window.find(button).disabled() == Some(true))
}

/// All of it by keyboard alone.
#[gpui_kit::test]
async fn keeps_new_changed_and_deleted_identities_after_a_restart(cx: &mut TestAppContext) {
    let key = key("restart").named("work laptop");
    let dir = data_dir_with_hosts(vec![host("atlas", &key)]);
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    window.click_area("Keys");
    assert!(window.is_there("no-identities"));
    press(&mut window, "new-identity");
    assert_eq!(window.label("identity-form-title").unwrap(), "New identity");
    window.press("enter");
    let name = Some("The name is missing.".to_owned());
    assert_eq!(window.label("name-problem"), name);
    let user = Some("The user is missing.".to_owned());
    assert_eq!(window.label("user-problem"), user);
    window.input(" admin ");
    fill(&mut window, "identity-user", " root ");
    choose(&mut window, "choose-key", 1);
    window.focus("identity-user");
    window.press("enter");
    assert!(!window.is_there("identity-form-title"));
    assert_eq!(names(&mut window), ["admin*", "work laptop"]);
    let created = stored_identities(&mut window);
    let expected = Identity {
        id: created[0].id,
        ..identity("admin", "root", key.id)
    };
    assert_eq!(created, [expected]);

    window.close();
    cx.update(|cx| cx.clear_key_bindings());
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    assert_eq!(stored_identities(&mut window), created);
    window.click_area("Keys");
    let row = ["admin", "root", "work laptop", "0"].map(str::to_owned);
    assert_eq!(rows(&mut window, "identities")[0].0, row);
    // The row above the selected key.
    window.focus("new-identity");
    window.press("tab");
    window.press("down");
    window.press("up");
    press(&mut window, "edit-identity");
    fill(&mut window, "identity-name", "boss");
    window.press("enter");
    let changed = stored_identities(&mut window);
    assert_eq!((changed[0].id, &*changed[0].name), (created[0].id, "boss"));
    press(&mut window, "delete-identity");
    assert_eq!(window.dialogs(), ["Delete “boss”?"]);
    assert_eq!(window.label("identity-users"), None);
    press(&mut window, "confirm-delete-identity");
    assert!(window.is_there("no-identities") && window.is_there("no-key-selected"));

    window.close();
    cx.update(|cx| cx.clear_key_bindings());
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    let deleted = stored_identities(&mut window);
    assert!(deleted[0].deleted_at.is_some());
    window.click_area("Keys");
    assert!(window.is_there("no-identities"));
}

/// The user deletes the chosen key for good while the form is open.
#[gpui_kit::test]
async fn saves_no_key_that_is_gone_by_then(cx: &mut TestAppContext) {
    let gone = key("gone").named("vanishes");
    let mut window = Window::open_with(vec![host("atlas", &gone)], cx).await;
    window.click_area("Keys");
    for button in ["new-identity", "edit-identity"] {
        press(&mut window, button);
        if button == "new-identity" {
            window.input("admin");
            fill(&mut window, "identity-user", "root");
        }
        choose(&mut window, "choose-key", 1);
        assert_eq!(window.label("choose-key").unwrap(), "Key: vanishes");
        let id = gone.id;
        let keys = contents(&mut window, |contents| contents.keys.clone());
        change(&mut window, move |contents| contents.purge_key(id));
        press(&mut window, "save-identity");
        assert!(!window.is_there("identity-form-title"));
        assert_eq!(stored_identities(&mut window)[0].login.key, None);
        change(&mut window, move |contents| contents.keys = keys);
    }
}

/// Among them the password, which the form does not show.
#[gpui_kit::test]
async fn changes_only_what_was_changed_in_the_form(cx: &mut TestAppContext) {
    let (first, second) = (key("first").named("first"), key("second").named("second"));
    let hosts = vec![host("atlas", &first), host("harbor", &second)];
    let mut window = Window::open_with(hosts, cx).await;
    // Any sealed secret does for the password.
    let sealed = contents(&mut window, |contents| contents.keys[1].private_key.clone());
    let mut admin = identity("admin", "root", first.id);
    admin.login.password = Some(sealed);
    let mut expected = admin.clone();
    change(&mut window, |contents| contents.identities.push(admin));
    window.click_area("Keys");
    window.focus("new-identity");
    window.press("tab");
    window.press("up");
    window.press("down");
    window.press("up");
    press(&mut window, "edit-identity");
    choose(&mut window, "choose-key", 2);
    // It gets another name elsewhere meanwhile.
    change(&mut window, |contents| {
        contents.identities[0].name = "boss".to_owned();
    });
    press(&mut window, "save-identity");
    expected.name = "boss".to_owned();
    expected.login.key = Some(second.id);
    assert_eq!(stored_identities(&mut window), [expected]);
}

#[gpui_kit::test]
async fn gives_a_host_either_an_identity_or_a_login_of_its_own(cx: &mut TestAppContext) {
    let key = key("either").named("work laptop");
    let admin = identity("admin", "root", key.id);
    let id = admin.id;
    let atlas = host("atlas", &key);
    let own = atlas.login.clone();
    let mut window = Window::open_with(vec![atlas], cx).await;
    change(&mut window, |contents| contents.identities.push(admin));

    select_host(&mut window, "atlas");
    press(&mut window, "edit-host");
    use_identity(&mut window);
    assert!(!window.is_there("host-user"));
    press(&mut window, "save-host");
    let missing = Some("Choose an identity.".to_owned());
    assert_eq!(window.label("identity-problem"), missing);
    choose(&mut window, "choose-identity", 0);
    assert_eq!(window.label("choose-identity").unwrap(), "Identity: admin");
    // Going back and forth loses nothing.
    use_own_login(&mut window);
    fill(&mut window, "host-user", "bob");
    use_identity(&mut window);
    assert_eq!(window.label("choose-identity").unwrap(), "Identity: admin");
    assert_eq!(stored_host(&mut window, "atlas").login, own);
    press(&mut window, "save-host");
    assert_eq!(
        stored_host(&mut window, "atlas").login,
        HostLogin::Identity(id)
    );
    let details = "Address: 192.0.2.10\nPort: 22\nIdentity: admin\nUser: root\nKey: work laptop";
    assert_eq!(window.label("host-details").unwrap(), details);

    // Another change leaves the Identity alone.
    press(&mut window, "edit-host");
    fill(&mut window, "host-port", "2222");
    window.press("enter");
    let stored = stored_host(&mut window, "atlas");
    assert_eq!((stored.port, stored.login), (2222, HostLogin::Identity(id)));

    // The two lead to each other.
    press(&mut window, "show-identity");
    assert_eq!(window.shown_area(), "Keys");
    assert_eq!(names(&mut window), ["admin*", "work laptop"]);
    let details = "User: root\nKey: work laptop\nHosts: atlas";
    assert_eq!(window.label("identity-details").unwrap(), details);

    show_hosts(&mut window);
    press(&mut window, "edit-host");
    use_own_login(&mut window);
    fill(&mut window, "host-user", "carol");
    window.press("enter");
    let login = Login {
        user: "carol".to_owned(),
        key: None,
        password: None,
    };
    assert_eq!(
        stored_host(&mut window, "atlas").login,
        HostLogin::Own(login)
    );
}

/// Whatever the Area has shown last, the way leads to the Identities.
#[gpui_kit::test]
async fn leads_to_the_identities_from_the_view_of_the_host_keys(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click_area("Keys");
    window.click("show-known-keys");
    show_hosts(&mut window);
    press(&mut window, "new-host");
    window.input("atlas");
    fill(&mut window, "host-address", "192.0.2.7");
    use_identity(&mut window);
    choose(&mut window, "choose-identity", 0);
    assert_eq!(window.label("identity-form-title").unwrap(), "New identity");
    window.input("admin");
    fill(&mut window, "identity-user", "root");
    window.press("enter");
    assert_eq!(names(&mut window), ["admin*"]);

    window.click("show-known-keys");
    show_hosts(&mut window);
    choose(&mut window, "choose-identity", 0);
    press(&mut window, "save-host");
    press(&mut window, "show-identity");
    assert_eq!(names(&mut window), ["admin*"]);
}

#[gpui_kit::test]
async fn makes_an_identity_for_a_host_that_is_being_made(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    press(&mut window, "new-host");
    window.input("atlas");
    fill(&mut window, "host-address", "192.0.2.7");
    use_identity(&mut window);
    choose(&mut window, "choose-identity", 0);
    assert_eq!(window.shown_area(), "Keys");
    window.input("admin");
    fill(&mut window, "identity-user", "root");
    window.press("enter");
    show_hosts(&mut window);
    choose(&mut window, "choose-identity", 0);
    press(&mut window, "save-host");
    let identities = stored_identities(&mut window);
    let login = stored_host(&mut window, "atlas").login;
    assert_eq!(login, HostLogin::Identity(identities[0].id));
}

#[gpui_kit::test]
async fn names_the_hosts_before_it_deletes_their_identity(cx: &mut TestAppContext) {
    let key = key("deletes");
    let admin = identity("admin", "root", key.id);
    let id = admin.id;
    let hosts = ["atlas", "harbor", "former"].map(|name| {
        let mut host = host(name, &key);
        host.login = HostLogin::Identity(id);
        host
    });
    let mut hosts = hosts.to_vec();
    hosts[2].deleted_at = Some(SystemTime::now());
    hosts.push(host("other", &key));
    let mut window = Window::open_with(hosts, cx).await;
    change(&mut window, |contents| contents.identities.push(admin));
    select_host(&mut window, "atlas");
    press(&mut window, "show-identity");
    assert_eq!(rows(&mut window, "identities")[0].0[3], "2");

    press(&mut window, "delete-identity");
    let users = "Hosts: atlas, harbor";
    assert_eq!(window.label("identity-users").unwrap(), users);
    // The keyboard starts at the button that changes nothing.
    window.press("enter");
    assert_eq!(stored_identities(&mut window)[0].deleted_at, None);
    press(&mut window, "delete-identity");
    press(&mut window, "confirm-delete-identity");
    assert!(window.is_there("no-identities"));

    show_hosts(&mut window);
    assert!(is_disabled(&mut window, "connect"));
    let reason = "The identity of this host is in the trash.";
    assert_eq!(window.label("connect-obstacle").unwrap(), reason);
    let details = window.label("host-details").unwrap();
    let named = "Identity: admin (in the trash)";
    assert!(details.contains(named), "{details}");
    assert!(!window.is_there("show-identity"));

    window.click_area("Keys");
    // The hint has gone with the Area, so the second deletion is taken back.
    change(&mut window, |contents| {
        contents.identities[0].deleted_at = None;
    });
    press(&mut window, "delete-identity");
    press(&mut window, "confirm-delete-identity");
    press(&mut window, "undo-delete");
    assert_eq!(stored_identities(&mut window)[0].deleted_at, None);
    show_hosts(&mut window);
    assert!(!is_disabled(&mut window, "connect"));
    let details = window.label("host-details").unwrap();
    assert!(details.contains("Identity: admin\nUser: root"), "{details}");
}

#[gpui_kit::test]
async fn asks_before_it_discards_changes(cx: &mut TestAppContext) {
    let key = key("discards").named("work laptop");
    let identities = [("admin", "root"), ("guest", "bob")];
    let identities = identities.map(|(name, user)| identity(name, user, key.id));
    let ids = identities.each_ref().map(|identity| identity.id);
    let mut window = Window::open_with(vec![host("atlas", &key)], cx).await;
    change(&mut window, |contents| {
        contents.identities.extend(identities);
    });
    window.click_area("Keys");
    let select = |window: &mut Window, id: IdentityId| {
        window.draw();
        window.update(|window, cx| window.click(identity_element_id(id), cx));
        window.advance_clock(Duration::ZERO);
    };
    select(&mut window, ids[0]);
    window.click("edit-identity");
    // Without changes there is nothing to ask.
    select(&mut window, ids[1]);
    assert!(window.dialogs().is_empty());
    assert_eq!(window.label("side-panel-identity").unwrap(), "guest");

    window.click("edit-identity");
    fill(&mut window, "identity-user", "carol");
    let leave: [Step; 2] = [
        |window| {
            window.focus("new-identity");
            window.press("tab");
            window.press("up");
        },
        |window| window.click("new-identity"),
    ];
    for leave in leave {
        leave(&mut window);
        assert_eq!(window.dialogs(), ["Discard your changes?"]);
        window.press("enter");
        assert_eq!(
            window.label("identity-form-title").unwrap(),
            "Edit identity"
        );
    }
    // So does quitting.
    window.press_close_button();
    assert_eq!(window.dialogs().len(), 1);
    window.press("escape");
    leave[0](&mut window);
    window.click("answer-yes");
    assert_eq!(names(&mut window), ["admin*", "guest", "work laptop"]);
    assert_eq!(stored_identities(&mut window)[1].login.user, "bob");

    // Locking asks nobody.
    window.click("edit-identity");
    fill(&mut window, "identity-user", "carol");
    window.press_lock();
    window.assert_only_the_lock_screen_is_there();
    window.unlock();
    assert!(!window.is_there("identity-form-title"));
}

/// The element that stands for the Identity in the list.
fn identity_element_id(id: IdentityId) -> gpui_kit::SharedString {
    format!("{id:?}").into()
}

#[gpui_kit::test]
async fn uses_a_changed_identity_only_the_next_time(cx: &mut TestAppContext) {
    let (listener, port) = silent_host();
    let key = key("next-time");
    let admin = identity("admin", "root", key.id);
    let hosts = ["atlas", "harbor"].map(|name| {
        let mut host = VaultHost::new("127.0.0.1", port, "", key.clone()).named(name);
        host.login = HostLogin::Identity(admin.id);
        host
    });
    let mut window = Window::open_with(hosts.to_vec(), cx).await;
    change(&mut window, |contents| contents.identities.push(admin));
    select_host(&mut window, "atlas");
    window.click("connect");
    window.look_at_shown();
    let connection = accept(&listener);
    assert_eq!(window.label("session-title").unwrap(), "root@127.0.0.1");
    change(&mut window, |contents| {
        contents.identities[0].login.user = "boss".to_owned();
    });
    assert_eq!(window.state(), SessionState::Connecting);
    assert_eq!(window.label("session-title").unwrap(), "root@127.0.0.1");
    let details = window.label("host-details").unwrap();
    assert!(details.contains("User: root"), "{details}");

    drop(connection);
    window.wait_for_end(EndReason::Unreachable);
    window.click("reconnect");
    let _connection = accept(&listener);
    assert_eq!(window.label("session-title").unwrap(), "boss@127.0.0.1");
    window.click_tab(0);
    select_host(&mut window, "harbor");
    let details = window.label("host-details").unwrap();
    assert!(details.contains("User: boss"), "{details}");
}

/// The master password changes just before, and with it what the password of the
/// Host is sealed with.
#[gpui_kit::test]
async fn does_not_connect_without_a_password_that_it_cannot_read(cx: &mut TestAppContext) {
    let (listener, port) = silent_host();
    let atlas = VaultHost::new("127.0.0.1", port, "alice", key("unreadable")).named("atlas");
    let mut window = Window::open_with(vec![atlas.clone()], cx).await;
    // Any sealed secret does for the password.
    change(&mut window, |contents| {
        let sealed = contents.keys[0].private_key.clone();
        if let HostLogin::Own(login) = &mut contents.hosts[0].login {
            login.password = Some(sealed);
        }
    });
    window.vault(|vault, cx| {
        let password = |text| Password::new(text).unwrap();
        let new = password("another invented password");
        vault.change_password(password(PASSWORD), new, cx).detach();
    });
    window.sessions(|sessions, window, cx| sessions.connect(&atlas, window, cx));
    window.look_at_shown();
    window.wait_for_state(SessionState::UnreadablePassword);

    confirm_recovery_code(&mut window);
    let notice = "The password of this host cannot be read from the vault.";
    assert_eq!(window.label("session-notice").unwrap(), notice);
    window.click("reconnect");
    accept(&listener);
}
