//! What two devices have changed differently, and what the user makes of it.

mod support;

use std::{net::TcpListener, time::SystemTime};

use cryterm_app::SessionState;
use cryterm_vault::{
    Conflict, ConflictId, Contents, Device, DeviceKeys, EntryValue, Host, HostId, HostLogin,
    HostValue, Identity, IdentityId, IdentityValue, KeyId, KeyValue, Login, Password,
    PortForwardValue, SealedSecret, SecretText, Theme, Vault,
};
use gpui_kit::{Role, TestAppContext, test::TestWindowExt};
use support::{
    forwards::{
        self, RUNNING, answers, forward, free_port, local, select as select_forward, state, toggle,
        wait_for,
    },
    login_host::LoginHost,
    network::{accept, silent_host},
    session::{PASSWORD, Window, confirm_recovery_code, data_dir_with_hosts},
    target,
    vault_host::{VaultHost, VaultKey},
};
use tempfile::TempDir;

type Act = fn(&mut Window);

const QUESTION: &str = "Connect with the current values?";

/// Every test uses a name of its own.
fn host(test: &str) -> VaultHost {
    let key = VaultKey::generate(&format!("conflicts-{test}")).named("work laptop");
    VaultHost::new("192.0.2.10", 2222, "alice", key).named("atlas")
}

/// The device "studio" has set something else a moment ago.
fn dispute(contents: &mut Contents, other: EntryValue) {
    if contents.devices.is_empty() {
        let keys = DeviceKeys::random();
        contents.devices.push(Device {
            id: keys.id,
            name: "studio".to_owned(),
            public_key: keys.private_key.public_key(),
            added_at: SystemTime::UNIX_EPOCH,
            pushes: 0,
            removed: None,
        });
    }
    contents.conflicts.push(Conflict {
        id: ConflictId::random(),
        at: SystemTime::now(),
        device: Some(contents.devices[0].id),
        other,
    });
}

/// The same for a detail of the first Host.
fn dispute_host(window: &mut Window, other: HostValue) {
    window.change_elsewhere(|contents| {
        dispute(contents, EntryValue::Host(contents.hosts[0].id, other));
    });
}

fn login(user: &str) -> Login {
    Login {
        user: user.to_owned(),
        key: None,
        password: None,
    }
}

fn own_login(host: &mut Host) -> &mut Login {
    match &mut host.login {
        HostLogin::Own(login) => login,
        HostLogin::Identity(_) => panic!("has no login of its own"),
    }
}

fn contents<R>(window: &mut Window, read: impl FnOnce(&Contents) -> R) -> R {
    window.vault(|vault, _| read(vault.contents().unwrap()))
}

fn first_host(window: &mut Window) -> Host {
    contents(window, |contents| contents.hosts[0].clone())
}

/// Selects the entry at this position in the Area that is shown.
fn select(window: &mut Window, position: usize) {
    let row = window.elements(Role::ListBoxOption).remove(position);
    let id = row.path().last().unwrap().clone();
    window.update(|window, cx| window.click(id, cx));
}

/// What the rows of the Conflicts say.
fn conflicts(window: &mut Window) -> Vec<String> {
    let rows = window.elements(Role::ListItem).into_iter();
    let rows = rows.filter(|row| row.path().contains(&"conflicts".into()));
    rows.map(|row| row.label().unwrap().to_owned()).collect()
}

fn click_in_first(window: &mut Window, button: &'static str) {
    let rows = window.elements(Role::ListItem).into_iter();
    let mut rows = rows.filter(|row| row.path().contains(&"conflicts".into()));
    let row = rows.next().unwrap().path().last().unwrap().clone();
    window.update(|window, cx| window.within(row).click(button, cx));
    window.settle();
}

/// Replaces what is in the field.
fn fill(window: &mut Window, field: &'static str, text: &str) {
    window.click(field);
    window.press("secondary-a");
    window.input(text);
}

#[gpui_kit::test]
async fn shows_both_values_and_ends_with_either(cx: &mut TestAppContext) {
    let mut window = Window::open_with(vec![host("either")], cx).await;
    select(&mut window, 0);
    assert!(!window.is_there("conflicts") && !window.is_there("conflict"));
    dispute_host(&mut window, HostValue::Address("192.0.2.11".to_owned()));
    dispute_host(&mut window, HostValue::Notes("one\ntwo".to_owned()));
    for view in ["show-cards", "show-list"] {
        window.click(view);
        assert_eq!(window.label("conflict").as_deref(), Some("Conflict"));
        let entry = window.elements(Role::ListBoxOption).remove(0);
        assert_eq!(entry.label(), Some("atlas, has a conflict"));
    }
    let address = "Address, Now: 192.0.2.10, Other: 192.0.2.11, studio, Just now";
    let notes = "Notes, Now: None, Other: one two, studio, Just now";
    assert_eq!(conflicts(&mut window), [address, notes]);

    click_in_first(&mut window, "use-other");
    assert_eq!(first_host(&mut window).address, "192.0.2.11");
    assert_eq!(conflicts(&mut window), [notes]);
    click_in_first(&mut window, "keep-current");
    assert_eq!(first_host(&mut window).notes, "");
    assert!(!window.is_there("conflicts") && !window.is_there("conflict"));
    let entry = window.elements(Role::ListBoxOption).remove(0);
    assert_eq!(entry.label(), Some("atlas"));
    assert!(contents(&mut window, |contents| contents
        .conflicts
        .is_empty()));
}

#[gpui_kit::test]
async fn works_with_the_keyboard_alone(cx: &mut TestAppContext) {
    let mut window = Window::open_with(vec![host("keyboard")], cx).await;
    select(&mut window, 0);
    dispute_host(&mut window, HostValue::Port(22));
    window.focus("keep-current");
    window.press("tab");
    window.press("enter");
    window.settle();
    assert_eq!(first_host(&mut window).port, 22);
    // The buttons are gone, and Tab goes on where they were.
    window.press("tab");
    window.draw();
    let has_focus = window.update(|window, _| window.find("connect").focused());
    assert_eq!(has_focus, Some(true));
}

#[gpui_kit::test]
async fn asks_whether_a_deletion_elsewhere_counts(cx: &mut TestAppContext) {
    let mut window = Window::open_with(vec![host("deletion")], cx).await;
    select(&mut window, 0);
    let deleted = || HostValue::DeletedAt(Some(SystemTime::now()));
    dispute_host(&mut window, deleted());
    assert_eq!(conflicts(&mut window), ["Deleted on studio, Just now"]);
    click_in_first(&mut window, "keep-current");
    assert_eq!(first_host(&mut window).deleted_at, None);
    dispute_host(&mut window, deleted());
    let buttons = window.elements(Role::Button);
    let mut names = buttons.iter().filter_map(|button| button.label());
    assert!(names.any(|name| name == "Move to trash: Deleted on studio"));
    click_in_first(&mut window, "use-other");
    assert!(first_host(&mut window).deleted_at.is_some());
    assert!(window.elements(Role::ListBoxOption).is_empty());
}

#[gpui_kit::test]
async fn names_who_connects_through_a_host_deleted_elsewhere(cx: &mut TestAppContext) {
    let hosts = vec![host("behind"), host("deleted").named("bastion")];
    let mut window = Window::open_with(hosts, cx).await;
    window.change_elsewhere(|contents| {
        let bastion = contents.hosts[1].id;
        contents.hosts[0].jump_host = Some(bastion);
        let deleted = HostValue::DeletedAt(Some(SystemTime::now()));
        dispute(contents, EntryValue::Host(bastion, deleted));
    });
    select(&mut window, 1);
    let row = "Deleted on studio, Just now, atlas connects through bastion. It cannot connect \
               until bastion is restored or you choose another way.";
    assert_eq!(conflicts(&mut window), [row]);
}

/// Opens a window whose Vault has been changed like this before.
async fn open_prepared<'a>(
    host: VaultHost,
    prepare: impl FnOnce(&mut Vault),
    cx: &'a mut TestAppContext,
) -> (Window<'a>, TempDir) {
    let dir = data_dir_with_hosts(vec![host]);
    let password = Password::new(PASSWORD).unwrap();
    prepare(&mut Vault::unlock(dir.path(), &password).unwrap());
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    (window, dir)
}

fn seal(vault: &Vault, password: &str) -> Option<SealedSecret> {
    Some(vault.seal(&SecretText::new(password.to_owned())))
}

const OWN_PASSWORD: &str = "invented-own-password";
const OTHER_PASSWORD: &str = "invented-other-password";

#[gpui_kit::test]
async fn never_shows_a_password(cx: &mut TestAppContext) {
    let prepare = |vault: &mut Vault| {
        let (own, other) = (seal(vault, OWN_PASSWORD), seal(vault, OTHER_PASSWORD));
        let change = |contents: &mut Contents| {
            let host = &mut contents.hosts[0];
            own_login(host).password = own;
            let id = host.id;
            let mut login = own_login(host).clone();
            login.password = other;
            let other = HostValue::Login(HostLogin::Own(login));
            dispute(contents, EntryValue::Host(id, other));
        };
        vault.change(change).unwrap();
    };
    let (mut window, _dir) = open_prepared(host("password"), prepare, cx).await;
    window.connect_screen_reader();
    select(&mut window, 0);
    let row = "Password, Now: The one that is saved, Other: Another one, studio, Just now";
    assert_eq!(conflicts(&mut window), [row]);
    window.click("connect");
    assert_eq!(window.dialogs(), [QUESTION]);
    let tree = window.accessibility_tree();
    assert!(tree.contains("Another one"));
    assert!(!tree.contains(OWN_PASSWORD) && !tree.contains(OTHER_PASSWORD));
}

#[gpui_kit::test]
async fn does_not_use_what_is_gone_for_good(cx: &mut TestAppContext) {
    let mut window = Window::open_with(vec![host("gone")], cx).await;
    select(&mut window, 0);
    let other = Login {
        key: Some(KeyId::random()),
        ..login("bob")
    };
    dispute_host(&mut window, HostValue::Login(HostLogin::Own(other)));
    let reason = "Its key was deleted for good.";
    let text = &conflicts(&mut window)[0];
    assert!(
        text.contains("bob, deleted key") && text.contains(reason),
        "{text}"
    );
    window.click("use-other");
    window.settle();
    assert_eq!(conflicts(&mut window).len(), 1);
    assert_eq!(own_login(&mut first_host(&mut window)).user, "alice");
}

/// A Host at a port on which nothing has come in yet.
fn listening(test: &str) -> (TcpListener, VaultHost) {
    let (listener, port) = silent_host();
    listener.set_nonblocking(true).unwrap();
    let host = target(&format!("conflicts-{test}"), port).named("atlas");
    (listener, host)
}

fn connect(window: &mut Window) {
    let host = first_host(window);
    window.sessions(|sessions, window, cx| sessions.connect(&host, window, cx));
    window.look_at_shown();
}

/// Lets a connection come in if there is one.
#[track_caller]
fn assert_nobody_connects(window: &mut Window, listener: &TcpListener) {
    window.settle();
    assert!(listener.accept().is_err());
}

#[gpui_kit::test]
async fn connects_only_after_an_answer(cx: &mut TestAppContext) {
    let (current, atlas) = listening("ask");
    let (other, port) = silent_host();
    other.set_nonblocking(true).unwrap();
    let current_port = atlas.port;
    let mut window = Window::open_with(vec![atlas], cx).await;
    dispute_host(&mut window, HostValue::Port(port));
    // Of no interest here.
    dispute_host(&mut window, HostValue::Name("harbor".to_owned()));

    connect(&mut window);
    assert_eq!(window.dialogs(), [QUESTION]);
    let details = format!("Port: {current_port}, or {port} from studio");
    assert_eq!(window.label("disputed-way"), Some(details));
    // The first button is "Cancel".
    window.press("enter");
    assert!(window.dialogs().is_empty());
    assert_nobody_connects(&mut window, &current);
    assert_nobody_connects(&mut window, &other);
    assert_eq!(window.titles(), ["Vault"]);

    connect(&mut window);
    window.click("answer-yes");
    let _first = accept(&current);
    window.look_at_shown();
    assert_nobody_connects(&mut window, &other);
    let count = |contents: &Contents| contents.conflicts.len();
    assert_eq!(contents(&mut window, count), 2);

    // The Session that goes on is only shown.
    window.click_tab(0);
    connect(&mut window);
    assert!(window.dialogs().is_empty());
    assert_eq!(window.shown_tab(), "atlas");

    window.click("cancel-connecting");
    window.wait_until("it has ended", |window| window.is_there("reconnect"));
    window.click("reconnect");
    assert_eq!(window.dialogs(), [QUESTION]);
    assert_nobody_connects(&mut window, &current);
    window.click("use-others");
    let _second = accept(&other);
    assert_eq!(window.titles(), ["Vault", "atlas"]);
    assert_eq!(first_host(&mut window).port, port);
    assert_eq!(contents(&mut window, count), 1);
    assert_eq!(window.terminal_focused(), Some(true));
}

/// These say nothing about the way to the Host.
#[gpui_kit::test]
async fn connects_in_spite_of_conflicts_about_the_terminal(cx: &mut TestAppContext) {
    let (listener, atlas) = listening("terminal");
    let mut window = Window::open_with(vec![atlas], cx).await;
    dispute_host(&mut window, HostValue::Theme(Some(Theme::Nord)));
    dispute_host(&mut window, HostValue::IsProduction(true));
    select(&mut window, 0);
    let rows = conflicts(&mut window);
    for (row, text) in rows.iter().zip(["Theme", "Production host"]) {
        assert!(row.contains(text), "{row}");
    }
    assert_eq!(rows.len(), 2);
    connect(&mut window);
    assert!(window.dialogs().is_empty());
    let _connection = accept(&listener);
}

/// Its tab stays, and so does what the user decides there.
#[gpui_kit::test]
async fn reconnects_to_a_host_in_the_trash_with_the_chosen_value(cx: &mut TestAppContext) {
    let (current, atlas) = listening("trashed");
    let (other, port) = silent_host();
    let mut window = Window::open_with(vec![atlas], cx).await;
    connect(&mut window);
    drop(accept(&current));
    window.look_at_shown();
    window.wait_until("it has ended", |window| window.is_there("reconnect"));
    window.change_elsewhere(|contents| contents.hosts[0].deleted_at = Some(SystemTime::now()));
    dispute_host(&mut window, HostValue::Port(port));
    window.click("reconnect");
    window.click("use-others");
    accept(&other);
}

/// All ways lead through the same question.
#[gpui_kit::test]
async fn asks_on_every_way_to_connect(cx: &mut TestAppContext) {
    let (listener, atlas) = listening("ways");
    let mut window = Window::open_with(vec![atlas], cx).await;
    dispute_host(&mut window, HostValue::Address("192.0.2.11".to_owned()));
    let ways: [fn(&mut Window); 4] = [
        |window| {
            select(window, 0);
            window.click("connect");
        },
        |window| {
            select(window, 0);
            window.press("enter");
        },
        |window| {
            window.toggle_palette();
            window.choose("atlas");
        },
        |window| {
            let host = first_host(window);
            window.sessions(|sessions, window, cx| sessions.open_another(&host, window, cx));
        },
    ];
    for way in ways {
        way(&mut window);
        assert_eq!(window.dialogs(), [QUESTION]);
        window.press("escape");
    }
    assert_nobody_connects(&mut window, &listener);
}

#[gpui_kit::test]
async fn asks_about_everything_on_the_way(cx: &mut TestAppContext) {
    let (_listener, atlas) = listening("way");
    let gate = host("gate").named("gate");
    let id = atlas.id;
    let mut window = Window::open_with(vec![atlas, gate.clone()], cx).await;
    let crew = IdentityId::random();
    window.change_elsewhere(move |contents| {
        contents.identities.push(Identity {
            id: crew,
            name: "crew".to_owned(),
            login: login("bob"),
            deleted_at: None,
        });
        contents.hosts[0].jump_host = Some(contents.hosts[1].id);
        contents.hosts[1].login = HostLogin::Identity(crew);
        // Two devices together can make a circle.
        contents.hosts[1].jump_host = Some(id);
        let gate = contents.hosts[1].id;
        dispute(contents, EntryValue::Host(id, HostValue::JumpHost(None)));
        let notes = HostValue::Notes("other".to_owned());
        dispute(contents, EntryValue::Host(gate, notes));
        let address = HostValue::Address("192.0.2.20".to_owned());
        dispute(contents, EntryValue::Host(gate, address));
        let user = IdentityValue::Login(login("carol"));
        dispute(contents, EntryValue::Identity(crew, user));
        let name = IdentityValue::Name("team".to_owned());
        dispute(contents, EntryValue::Identity(crew, name));
    });
    connect(&mut window);
    let expected = "Jump host: gate, or None from studio\n\
                    Address: gate: 192.0.2.10, or 192.0.2.20 from studio\n\
                    Login: identity crew: bob, no key, or carol, no key from studio";
    assert_eq!(window.label("disputed-way").as_deref(), Some(expected));
}

#[gpui_kit::test]
async fn offers_only_values_that_can_be_used(cx: &mut TestAppContext) {
    let (listener, atlas) = listening("usable");
    let mut window = Window::open_with(vec![atlas], cx).await;
    dispute_host(&mut window, HostValue::Port(1));
    dispute_host(&mut window, HostValue::Port(2));
    connect(&mut window);
    assert!(window.is_there("answer-yes") && !window.is_there("use-others"));
    window.press("escape");
    window.change_elsewhere(|contents| {
        contents.conflicts.clear();
        let other = HostLogin::Identity(IdentityId::random());
        let id = contents.hosts[0].id;
        dispute(contents, EntryValue::Host(id, HostValue::Login(other)));
    });
    connect(&mut window);
    assert!(!window.is_there("use-others"));
    window.click("answer-yes");
    accept(&listener);
}

/// Nobody has agreed to what arrives behind the question.
#[gpui_kit::test]
async fn asks_again_if_the_values_change_meanwhile(cx: &mut TestAppContext) {
    let (listener, atlas) = listening("again");
    let (other, port) = silent_host();
    let mut window = Window::open_with(vec![atlas], cx).await;
    dispute_host(&mut window, HostValue::Port(1));
    connect(&mut window);
    window.change_elsewhere(move |contents| contents.hosts[0].port = port);
    window.click("answer-yes");
    assert_eq!(window.dialogs(), [QUESTION]);
    assert_nobody_connects(&mut window, &listener);
    window.click("answer-yes");
    accept(&other);
}

/// Whatever the user has answered, they get the values that they have read.
#[gpui_kit::test]
async fn asks_again_if_another_device_decides_meanwhile(cx: &mut TestAppContext) {
    let (current, atlas) = listening("decided");
    let (other, port) = silent_host();
    let current_port = atlas.port;
    let mut window = Window::open_with(vec![atlas], cx).await;
    for (answer, chosen, decided) in [
        ("use-others", port, current_port),
        ("answer-yes", current_port, port),
    ] {
        window.change_elsewhere(move |contents| contents.hosts[0].port = current_port);
        dispute_host(&mut window, HostValue::Port(port));
        connect(&mut window);
        window.change_elsewhere(move |contents| {
            contents.conflicts.clear();
            contents.hosts[0].port = decided;
        });
        window.click(answer);
        window.settle();
        assert_eq!(window.dialogs(), [QUESTION], "chose {chosen}");
        let details = format!("Port: {decided}");
        assert_eq!(window.label("disputed-way"), Some(details));
        assert!(!window.is_there("use-others"));
        assert_eq!(window.titles(), ["Vault"]);
        window.press("escape");
    }
    assert_nobody_connects(&mut window, &current);
    connect(&mut window);
    accept(&other);
}

/// The user gets to read that as well as what is still open.
#[gpui_kit::test]
async fn tells_what_was_decided_meanwhile_if_something_else_is_open(cx: &mut TestAppContext) {
    let (_, unused_port) = silent_host();
    for (answer, address) in [("answer-yes", "127.0.0.1"), ("use-others", "localhost")] {
        let (listener, atlas) = listening(&format!("partly-{answer}"));
        let port = atlas.port;
        let mut window = Window::open_with(vec![atlas], cx).await;
        window.change_elsewhere(move |contents| contents.hosts[0].port = unused_port);
        dispute_host(&mut window, HostValue::Port(port));
        dispute_host(&mut window, HostValue::Address("localhost".to_owned()));
        connect(&mut window);
        window.change_elsewhere(move |contents| {
            contents.conflicts.remove(0);
            contents.hosts[0].port = port;
        });
        window.click("answer-yes");
        window.settle();
        assert_eq!(window.dialogs(), [QUESTION]);
        let details = window.label("disputed-way").unwrap();
        let open = "Address: 127.0.0.1, or localhost from studio";
        assert!(details.contains(open), "{details}");
        assert!(details.contains(&format!("Port: {port}")), "{details}");
        assert_nobody_connects(&mut window, &listener);

        // By now they know all of it.
        window.click(answer);
        window.settle();
        assert!(window.dialogs().is_empty());
        assert_eq!(first_host(&mut window).address, address);
        accept(&listener);
        window.close();
    }
}

#[gpui_kit::test]
async fn leaves_running_sessions_alone(cx: &mut TestAppContext) {
    let (listener, atlas) = listening("running");
    let mut window = Window::open_with(vec![atlas], cx).await;
    connect(&mut window);
    let _connection = accept(&listener);
    window.click_tab(0);
    select(&mut window, 0);
    for button in ["keep-current", "use-other"] {
        dispute_host(&mut window, HostValue::Address("192.0.2.11".to_owned()));
        click_in_first(&mut window, button);
        assert_eq!(window.state(), SessionState::Connecting);
        assert_eq!(window.titles(), ["Vault", "atlas"]);
    }
}

#[gpui_kit::test]
async fn takes_question_and_form_away_when_it_locks(cx: &mut TestAppContext) {
    let (listener, atlas) = listening("lock");
    let mut window = Window::open_with(vec![atlas], cx).await;
    dispute_host(&mut window, HostValue::Port(1));
    let before = first_host(&mut window);
    connect(&mut window);
    assert_eq!(window.dialogs(), [QUESTION]);
    window.press_lock();
    window.assert_only_the_lock_screen_is_there();
    window.unlock();
    assert!(window.dialogs().is_empty());

    select(&mut window, 0);
    window.click("edit-host");
    fill(&mut window, "host-port", "3");
    window.change_elsewhere(|contents| contents.hosts[0].notes = "other".to_owned());
    window.press_lock();
    window.assert_only_the_lock_screen_is_there();
    window.unlock();
    assert!(!window.is_there("host-form"));
    let after = first_host(&mut window);
    assert_eq!((after.port, after.notes.as_str()), (before.port, "other"));
    assert_eq!(
        contents(&mut window, |contents| contents.conflicts.len()),
        1
    );
    assert_nobody_connects(&mut window, &listener);
}

#[gpui_kit::test]
async fn saves_a_host_beside_what_has_arrived(cx: &mut TestAppContext) {
    let mut window = Window::open_with(vec![host("form")], cx).await;
    select(&mut window, 0);
    window.click("edit-host");
    fill(&mut window, "host-port", "3");
    fill(&mut window, "host-user", "carol");
    window.change_elsewhere(|contents| {
        let host = &mut contents.hosts[0];
        host.port = 4;
        host.address = "192.0.2.11".to_owned();
        host.notes = "other".to_owned();
    });
    let address = window.update(|window, _| window.find("host-address").value().map(str::to_owned));
    assert_eq!(address.as_deref(), Some("192.0.2.10"));
    window.click("save-host");
    window.settle();
    let mut host = first_host(&mut window);
    assert_eq!((host.port, host.address.as_str()), (3, "192.0.2.11"));
    assert_eq!(host.notes, "other");
    assert_eq!(own_login(&mut host).user, "carol");
    let row = "Port, Now: 3, Other: 4, another device, Just now";
    assert_eq!(conflicts(&mut window), [row]);
}

/// Without a word about the password, the one that is saved stays.
#[gpui_kit::test]
async fn keeps_the_password_that_is_saved_now(cx: &mut TestAppContext) {
    let prepare = |vault: &mut Vault| {
        let (own, other) = (seal(vault, OWN_PASSWORD), seal(vault, OTHER_PASSWORD));
        let change = |contents: &mut Contents| {
            own_login(&mut contents.hosts[0]).password = own;
            // Only to have it at hand.
            let mut other_host = contents.hosts[0].clone();
            other_host.id = HostId::random();
            other_host.name = "harbor".to_owned();
            own_login(&mut other_host).password = other;
            contents.hosts.push(other_host);
        };
        vault.change(change).unwrap();
    };
    let (mut window, _dir) = open_prepared(host("arrived"), prepare, cx).await;
    select(&mut window, 0);
    let new_key: Act = |window| {
        let current = Password::new(PASSWORD).unwrap();
        let password = Password::new("another invented password").unwrap();
        window.vault(|vault, cx| vault.change_password(current, password, cx).detach());
        window.settle();
        confirm_recovery_code(window);
    };
    let other_password: Act = |window| {
        window.change_elsewhere(|contents| {
            let other = own_login(&mut contents.hosts[1]).password.clone();
            own_login(&mut contents.hosts[0]).password = other;
        });
    };
    let changes: [(Act, &str); 2] = [(new_key, OWN_PASSWORD), (other_password, OTHER_PASSWORD)];
    for (user, (change, password)) in ["bob", "carol"].into_iter().zip(changes) {
        window.click("edit-host");
        fill(&mut window, "host-user", user);
        change(&mut window);
        window.click("save-host");
        window.settle();
        let login = own_login(&mut first_host(&mut window)).clone();
        assert_eq!(login.user, user);
        let saved = window.vault(|vault, cx| vault.unseal(&login.password.unwrap(), cx));
        assert_eq!(saved.await.unwrap().as_str(), password);
        assert!(!window.is_there("conflicts"));
    }
}

/// Nobody has ever entered the one with the password of the other.
#[gpui_kit::test]
async fn never_gives_a_user_the_password_of_another(cx: &mut TestAppContext) {
    let prepare = |vault: &mut Vault| {
        let (own, other) = (seal(vault, OWN_PASSWORD), seal(vault, OTHER_PASSWORD));
        let change = |contents: &mut Contents| {
            own_login(&mut contents.hosts[0]).password = own;
            // Only to have it at hand.
            let mut other_host = contents.hosts[0].clone();
            other_host.id = HostId::random();
            other_host.name = "harbor".to_owned();
            own_login(&mut other_host).user = "carol".to_owned();
            own_login(&mut other_host).password = other;
            contents.hosts.push(other_host);
        };
        vault.change(change).unwrap();
    };
    let (mut window, _dir) = open_prepared(host("another-user"), prepare, cx).await;
    let mut before = first_host(&mut window);
    select(&mut window, 0);
    window.click("edit-host");
    fill(&mut window, "host-user", "bob");
    window.change_elsewhere(|contents| {
        contents.hosts[0].login = contents.hosts[1].login.clone();
    });
    window.click("save-host");
    window.settle();
    let mut after = first_host(&mut window);
    let after = own_login(&mut after);
    assert_eq!(after.user, "bob");
    assert!(after.password == own_login(&mut before).password);
}

#[gpui_kit::test]
async fn offers_to_add_a_host_again_that_is_gone(cx: &mut TestAppContext) {
    let mut window = Window::open_with(vec![host("lost")], cx).await;
    let former = first_host(&mut window);
    let gone: [fn(&mut Contents); 2] = [
        |contents| contents.hosts[0].deleted_at = Some(SystemTime::now()),
        |contents| contents.purge_host(contents.hosts[0].id),
    ];
    for gone in gone {
        select(&mut window, 0);
        window.click("edit-host");
        fill(&mut window, "host-port", "3");
        assert!(!window.is_there("entry-gone"));
        window.change_elsewhere(gone);
        let notice = "This host was deleted meanwhile.";
        assert_eq!(window.label("entry-gone").as_deref(), Some(notice));
        let buttons = window.elements(Role::Button);
        assert!(
            buttons
                .iter()
                .any(|button| button.label() == Some("Save as new"))
        );
        window.click("save-host");
        window.settle();
        let hosts = |contents: &Contents| {
            let hosts = contents.hosts.iter();
            let hosts = hosts.filter(|host| host.deleted_at.is_none()).cloned();
            hosts.collect::<Vec<_>>()
        };
        let hosts = contents(&mut window, hosts);
        let [host] = &hosts[..] else {
            panic!("{} hosts", hosts.len());
        };
        assert_ne!(host.id, former.id);
        let expected = Host {
            id: host.id,
            port: 3,
            ..former.clone()
        };
        assert!(*host == expected);
        assert!(window.is_there("side-panel-host"));
        window.change_elsewhere(|contents| {
            contents.hosts.retain(|host| host.deleted_at.is_none());
            contents.hosts[0].port = 2222;
        });
    }
}

#[gpui_kit::test]
async fn works_for_identities_as_well(cx: &mut TestAppContext) {
    let mut window = Window::open_with(vec![host("identity")], cx).await;
    window.change_elsewhere(|contents| {
        contents.identities.push(Identity {
            id: IdentityId::random(),
            name: "crew".to_owned(),
            login: login("bob"),
            deleted_at: None,
        });
        let other = IdentityValue::Login(login("carol"));
        dispute(
            contents,
            EntryValue::Identity(contents.identities[0].id, other),
        );
    });
    window.click_area("Keys");
    let entry = window.elements(Role::ListBoxOption).remove(0);
    assert_eq!(entry.label(), Some("crew, has a conflict"));
    select(&mut window, 0);
    let row = "Login, Now: bob, no key, Other: carol, no key, studio, Just now";
    assert_eq!(conflicts(&mut window), [row]);
    click_in_first(&mut window, "use-other");
    let first = |contents: &Contents| contents.identities[0].clone();
    assert_eq!(contents(&mut window, first).login, login("carol"));

    window.click("edit-identity");
    fill(&mut window, "identity-name", "team");
    window.change_elsewhere(|contents| {
        contents.identities[0].name = "staff".to_owned();
        contents.identities[0].login.user = "dave".to_owned();
    });
    window.click("save-identity");
    window.settle();
    let saved = contents(&mut window, first);
    assert_eq!(
        (saved.name.as_str(), saved.login.user.as_str()),
        ("team", "dave")
    );
    let row = "Name, Now: team, Other: staff, another device, Just now";
    assert_eq!(conflicts(&mut window), [row]);

    window.click("edit-identity");
    window.change_elsewhere(|contents| contents.purge_identity(contents.identities[0].id));
    let notice = "This identity was deleted meanwhile.";
    assert_eq!(window.label("entry-gone").as_deref(), Some(notice));
    window.click("save-identity");
    window.settle();
    let again = contents(&mut window, first);
    assert_ne!(again.id, saved.id);
    assert_eq!((again.name, again.login), (saved.name, saved.login));
}

#[gpui_kit::test]
async fn works_for_keys_as_well(cx: &mut TestAppContext) {
    let mut window = Window::open_with(vec![host("key")], cx).await;
    window.change_elsewhere(|contents| {
        let other = KeyValue::Name("old laptop".to_owned());
        dispute(contents, EntryValue::Key(contents.keys[0].id, other));
    });
    window.click_area("Keys");
    let entry = window.elements(Role::ListBoxOption).remove(0);
    assert_eq!(entry.label(), Some("work laptop, has a conflict"));
    select(&mut window, 0);
    click_in_first(&mut window, "use-other");
    let first = |contents: &Contents| contents.keys[0].clone();
    assert_eq!(contents(&mut window, first).name, "old laptop");

    let rename = |window: &mut Window, name: &str| {
        window.press("secondary-a");
        window.input(name);
        window.press("enter");
        window.settle();
    };
    window.click("rename-key");
    window.change_elsewhere(|contents| contents.keys[0].name = "red laptop".to_owned());
    rename(&mut window, "blue laptop");
    assert_eq!(contents(&mut window, first).name, "blue laptop");
    let row = "Name, Now: blue laptop, Other: red laptop, another device, Just now";
    assert_eq!(conflicts(&mut window), [row]);

    let before = contents(&mut window, first);
    let gone: [fn(&mut Contents); 2] = [
        |contents| contents.keys[0].deleted_at = Some(SystemTime::now()),
        |contents| contents.purge_key(contents.keys[0].id),
    ];
    for (name, gone) in ["green laptop", "grey laptop"].into_iter().zip(gone) {
        window.click("rename-key");
        assert!(!window.is_there("entry-gone"));
        window.change_elsewhere(gone);
        assert!(window.is_there("entry-gone"));
        let buttons = window.elements(Role::Button);
        assert!(
            buttons
                .iter()
                .any(|button| button.label() == Some("Add again"))
        );
        rename(&mut window, name);
        let key = contents(&mut window, first);
        assert_eq!((key.name.as_str(), key.deleted_at), (name, None));
        assert_eq!(key.fingerprint, before.fingerprint);
        select(&mut window, 0);
    }
}

const START_QUESTION: &str = "Start with the current values?";

/// The device "studio" has set something else for the first Port Forward.
fn dispute_forward(window: &mut Window, other: PortForwardValue) {
    window.change_elsewhere(|contents| {
        let id = contents.port_forwards[0].id;
        dispute(contents, EntryValue::PortForward(id, other));
    });
}

#[gpui_kit::test]
async fn starts_a_port_forward_only_after_an_answer(cx: &mut TestAppContext) {
    let host = LoginHost::new("conflicts-forward", "a password");
    let (current, other) = (free_port(), free_port());
    let forwards = |atlas: &VaultHost| vec![forward("db", atlas.id, local(current, "db"))];
    let mut window = forwards::open(&host, "a password", forwards, cx).await;
    // Neither of these says where it leads.
    dispute_forward(&mut window, PortForwardValue::Name("invoices".to_owned()));
    dispute_forward(&mut window, PortForwardValue::Reconnects(false));
    toggle(&mut window, "db, has a conflict");
    wait_for(&mut window, "db, has a conflict", RUNNING);
    toggle(&mut window, "db, has a conflict");
    window.change_elsewhere(|contents| contents.conflicts.clear());

    dispute_forward(&mut window, PortForwardValue::Rule(local(other, "db")));
    let name = "db, has a conflict";
    toggle(&mut window, name);
    assert_eq!(window.dialogs(), [START_QUESTION]);
    let details = window.label("disputed-way").unwrap();
    for port in [current, other] {
        assert!(details.contains(&port.to_string()), "{details}");
    }
    window.press("escape");
    assert_eq!(state(&mut window, name), "Stopped");

    toggle(&mut window, name);
    window.click("answer-yes");
    wait_for(&mut window, name, RUNNING);
    assert!(answers(current) && !answers(other));
    assert_eq!(
        contents(&mut window, |contents| contents.conflicts.len()),
        1
    );

    // Nobody asks when it connects again.
    host.hang_up();
    let reason = "Two devices disagree on how it connects. Start the port forward again to decide.";
    wait_for(&mut window, name, reason);
    assert!(window.dialogs().is_empty());

    toggle(&mut window, name);
    window.click("use-others");
    wait_for(&mut window, "db", RUNNING);
    assert!(answers(other) && !answers(current));
    assert_eq!(
        contents(&mut window, |contents| contents.conflicts.len()),
        0
    );

    // The way to its Host counts as well.
    toggle(&mut window, "db");
    dispute_host(&mut window, HostValue::Port(1));
    select_forward(&mut window, "db");
    window.click("toggle-port-forward");
    assert_eq!(window.dialogs(), [START_QUESTION]);
    window.click("answer-yes");
    wait_for(&mut window, "db", RUNNING);
}
