//! The Area "Trash", taking back a deletion, and deleting for good.

mod support;

use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    time::{Duration, SystemTime},
};

use cryterm_app::SessionState;
use cryterm_vault::{
    AutoLock, Backup, Contents, Endpoint, ForwardRule, HostLogin, Identity, IdentityId, KdfCost,
    KeyId, Layout, Login, Password, PortForward, PortForwardId, SavedTerminal, Snippet, SnippetId,
    Vault, Workspace, WorkspaceId, WorkspaceView,
};
use gpui_kit::{
    Role, TestAppContext,
    test::{ElementSnapshot, TestWindowExt},
};
use support::{
    log::Log,
    network::{accept, silent_host},
    session::{PASSWORD, Window, data_dir_with_hosts},
    vault_host::{VaultHost, VaultKey},
};
use tracing_subscriber::util::SubscriberInitExt;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Every test uses a name of its own.
fn key(test: &str) -> VaultKey {
    VaultKey::generate(&format!("trash-{test}"))
}

/// A Host that nobody connects to.
fn host(name: &str, key: &VaultKey) -> VaultHost {
    VaultHost::new("192.0.2.10", 22, "alice", key.clone()).named(name)
}

fn identity(name: &str, key: Option<KeyId>) -> Identity {
    Identity {
        id: IdentityId::random(),
        name: name.to_owned(),
        login: Login {
            user: format!("{name}-user"),
            key,
            password: None,
        },
        deleted_at: None,
    }
}

/// So long ago.
fn ago(duration: Duration) -> Option<SystemTime> {
    Some(SystemTime::now() - duration)
}

/// Changes the Vault in the folder while no window has it open.
fn prepare(dir: &Path, change: impl FnOnce(&mut Contents)) {
    let mut vault = Vault::unlock(dir, &Password::new(PASSWORD).unwrap()).unwrap();
    vault.change(change).unwrap();
}

/// What the file in the folder contains.
fn in_file(dir: &Path) -> Contents {
    let vault = Vault::unlock(dir, &Password::new(PASSWORD).unwrap()).unwrap();
    vault.contents().clone()
}

fn contents<R>(window: &mut Window, read: impl FnOnce(&Contents) -> R) -> R {
    window.vault(|vault, _| read(vault.contents().expect("the vault is open")))
}

/// Opens the unlocked window with the Area "Trash".
async fn open<'a>(dir: &Path, cx: &'a mut TestAppContext) -> Window<'a> {
    cx.update(|cx| cx.clear_key_bindings());
    let mut window = Window::start(dir, cx).await;
    window.unlock();
    window.click_area("Trash");
    window
}

fn options(window: &mut Window, list: &'static str) -> Vec<ElementSnapshot> {
    let mut options = window.elements(Role::ListBoxOption);
    options.retain(|option| option.path().contains(&list.into()));
    options
}

/// The names in one of the lists "trash", "hosts" and "keys".
fn names(window: &mut Window, list: &'static str) -> Vec<String> {
    let options = options(window, list).into_iter();
    options
        .map(|option| option.label().unwrap().to_owned())
        .collect()
}

/// Every row of the Trash: name, kind and the days that are left.
fn rows(window: &mut Window) -> Vec<[String; 3]> {
    let cells = window.elements(Role::Label);
    let rows = options(window, "trash").into_iter().map(|row| {
        let cells = cells
            .iter()
            .filter(|cell| cell.path().starts_with(row.path()));
        let cells: Vec<_> = cells.map(|cell| cell.label().unwrap().to_owned()).collect();
        cells.try_into().expect("three cells")
    });
    rows.collect()
}

fn select(window: &mut Window, list: &'static str, name: &str) {
    let mut options = options(window, list).into_iter();
    let option = options.find(|option| option.label() == Some(name));
    let id = option.expect(name).path().last().unwrap().clone();
    window.update(|window, cx| window.click(id, cx));
    window.advance_clock(Duration::ZERO);
}

/// Moves the keyboard to the list with the Tab key.
fn focus_list(window: &mut Window) {
    window.wait_until("a row has the keyboard", |window| {
        window.press("tab");
        let mut rows = options(window, "trash").into_iter();
        rows.any(|row| row.focused() == Some(true))
    });
}

fn is_disabled(window: &mut Window, button: &'static str) -> bool {
    window.draw();
    window.update(|window, _| window.find(button).disabled() == Some(true))
}

#[gpui_kit::test]
async fn keeps_what_was_deleted_until_it_is_restored(cx: &mut TestAppContext) {
    let (work, home) = (key("work").named("work"), key("home").named("home"));
    let mut atlas = host("atlas", &home);
    atlas.group = Some("Homelab".to_owned());
    atlas.notes = "in the attic".to_owned();
    let dir = data_dir_with_hosts(vec![atlas, host("birch", &work), host("cedar", &home)]);
    prepare(dir.path(), |contents| {
        contents.identities.push(identity("admin", Some(home.id)));
        contents.identities.push(identity("guest", None));
    });
    let before = in_file(dir.path());
    prepare(dir.path(), |contents| {
        contents.hosts[0].deleted_at = ago(DAY * 3 / 2);
        contents.hosts[1].deleted_at = ago(Duration::ZERO);
        contents.identities[0].deleted_at = ago(DAY * 59 / 2);
        let mut keys = contents.keys.iter_mut();
        // The clock was set back since then.
        let later = SystemTime::now() + 90 * DAY;
        keys.find(|key| key.name == "work").unwrap().deleted_at = Some(later);
    });

    let mut window = open(dir.path(), cx).await;
    let expected = [
        ["work", "SSH key", "30"],
        ["birch", "Host", "30"],
        ["atlas", "Host", "29"],
        ["admin", "Identity", "1"],
    ];
    assert_eq!(rows(&mut window), expected);
    assert!(!window.is_there("side-panel"));
    assert!(is_disabled(&mut window, "restore"));
    // They are nowhere else.
    window.click_area("Hosts");
    assert_eq!(names(&mut window, "hosts"), ["cedar"]);
    window.click("new-host");
    window.focus("choose-key");
    window.press("enter");
    let choices = window.elements(Role::MenuItem).into_iter();
    let choices: Vec<_> = choices
        .map(|item| item.label().unwrap().to_owned())
        .collect();
    assert_eq!(choices, ["None", "home", "Import a key…"]);
    window.press("escape");
    window.click("cancel-host");
    window.click_area("Keys");
    assert_eq!(names(&mut window, "keys"), ["home"]);
    window.toggle_palette();
    for name in ["atlas", "birch", "admin", "work"] {
        assert!(!window.offers(name), "{name}");
    }
    window.press("escape");

    // By keyboard alone, from the top of the list.
    window.click_area("Trash");
    for left in [3, 2, 1, 0] {
        focus_list(&mut window);
        window.press("enter");
        window.focus("restore");
        window.press("enter");
        assert_eq!(rows(&mut window).len(), left);
    }
    assert_eq!(
        window.label("trash-is-empty").unwrap(),
        "The trash is empty"
    );
    window.click_area("Hosts");
    assert_eq!(names(&mut window, "hosts"), ["atlas", "birch", "cedar"]);
    window.close();
    let mut after = in_file(dir.path());
    after.settings = before.settings.clone();
    // Every deletion and its way back.
    after.history.clone_from(&before.history);
    assert!(after == before);
}

/// The names of everything in the Trash that is there according to the file,
/// sorted.
fn trashed(contents: &Contents) -> Vec<&str> {
    let hosts = contents
        .hosts
        .iter()
        .map(|host| (host.deleted_at, &host.name));
    let identities = contents.identities.iter();
    let identities = identities.map(|identity| (identity.deleted_at, &identity.name));
    let keys = contents.keys.iter().map(|key| (key.deleted_at, &key.name));
    let all = hosts.chain(identities).chain(keys);
    let mut names: Vec<_> = all
        .filter(|(deleted_at, _)| deleted_at.is_some())
        .map(|(_, name)| name.as_str())
        .collect();
    names.sort_unstable();
    names
}

#[gpui_kit::test]
async fn offers_to_restore_what_an_entry_uses(cx: &mut TestAppContext) {
    let (work, home) = (
        key("uses-work").named("work"),
        key("uses-home").named("home"),
    );
    let admin = identity("admin", Some(work.id));
    // Is not in the Trash, but its key is.
    let guest = identity("guest", Some(work.id));
    let mut shared = host("shared", &home);
    shared.login = HostLogin::Identity(admin.id);
    let mut guests = host("guests", &home);
    guests.login = HostLogin::Identity(guest.id);
    let mut forwards = host("forwards", &home);
    forwards.forwarded_keys = vec![home.id, work.id];
    let own = host("own", &work);
    let mut alone = host("alone", &home);
    alone.login = HostLogin::Own(Login {
        user: "alice".to_owned(),
        key: None,
        password: None,
    });
    let deleted_at = ago(DAY);
    let mut hosts = vec![shared, guests, forwards, own, alone];
    for host in &mut hosts {
        host.deleted_at = deleted_at;
    }
    let dir = data_dir_with_hosts(hosts);
    prepare(dir.path(), |contents| {
        contents.identities = vec![admin, guest];
        contents.identities[0].deleted_at = deleted_at;
        let mut keys = contents.keys.iter_mut();
        keys.find(|key| key.name == "work").unwrap().deleted_at = deleted_at;
    });
    let before = in_file(dir.path());
    let all = [
        "admin", "alone", "forwards", "guests", "own", "shared", "work",
    ];
    assert_eq!(trashed(&before), all);

    let cases = [
        (
            "shared",
            "Identity: admin\nSSH key: work",
            &["admin", "shared", "work"][..],
        ),
        ("guests", "SSH key: work", &["guests", "work"]),
        ("forwards", "SSH key: work", &["forwards", "work"]),
        ("own", "SSH key: work", &["own", "work"]),
        ("admin", "SSH key: work", &["admin", "work"]),
    ];
    for (name, details, restored) in cases {
        prepare(dir.path(), |contents| contents.clone_from(&before));
        let mut window = open(dir.path(), cx).await;
        let ask = |window: &mut Window| {
            select(window, "trash", name);
            window.click("restore");
            assert_eq!(window.dialogs(), [format!("Restore “{name}”?")]);
            assert_eq!(window.label("used-from-trash").as_deref(), Some(details));
        };
        // The keyboard starts at the button that changes nothing.
        for key in ["enter", "escape"] {
            ask(&mut window);
            window.press(key);
            assert_eq!(window.dialogs(), [""; 0]);
            assert_eq!(names(&mut window, "trash").len(), all.len());
        }
        ask(&mut window);
        window.focus("restore-only-this");
        window.press("enter");
        assert_eq!(window.dialogs(), [""; 0]);
        let mut rest = all.to_vec();
        rest.retain(|other| *other != name);
        assert!(contents(&mut window, |contents| trashed(contents) == rest));
        window.close();

        prepare(dir.path(), |contents| contents.clone_from(&before));
        let mut window = open(dir.path(), cx).await;
        ask(&mut window);
        window.focus("answer-yes");
        window.press("enter");
        window.close();
        let mut rest = all.to_vec();
        rest.retain(|other| !restored.contains(other));
        assert_eq!(trashed(&in_file(dir.path())), rest, "{name}");
    }

    // Nothing to ask about.
    prepare(dir.path(), |contents| contents.clone_from(&before));
    let mut window = open(dir.path(), cx).await;
    for name in ["alone", "work", "own", "admin", "shared"] {
        select(&mut window, "trash", name);
        window.click("restore");
        assert_eq!(window.dialogs(), [""; 0], "{name}");
    }
    let mut left = names(&mut window, "trash");
    left.sort_unstable();
    assert_eq!(left, ["forwards", "guests"]);
}

const NO_WAY_BACK: &str = "There is no way back, except from a backup.";

#[gpui_kit::test]
async fn deletes_for_good_only_after_a_question(cx: &mut TestAppContext) {
    let (work, home) = (
        key("purge-work").named("work"),
        key("purge-home").named("home"),
    );
    let admin = identity("admin", Some(home.id));
    let mut shared = host("shared", &home);
    shared.login = HostLogin::Identity(admin.id);
    let mut hosts = vec![host("atlas", &work), shared, host("birch", &work)];
    hosts[2].deleted_at = ago(DAY);
    let dir = data_dir_with_hosts(hosts);
    prepare(dir.path(), |contents| {
        contents.identities.push(admin);
        contents.identities[0].deleted_at = ago(DAY);
        let mut keys = contents.keys.iter_mut();
        keys.find(|key| key.name == "work").unwrap().deleted_at = ago(DAY);
    });
    let mut window = open(dir.path(), cx).await;
    assert!(is_disabled(&mut window, "delete-for-good"));
    for name in ["admin", "work"] {
        select(&mut window, "trash", name);
        for key in ["enter", "escape"] {
            window.focus("delete-for-good");
            window.press("enter");
            assert_eq!(window.dialogs(), [format!("Delete “{name}” for good?")]);
            let dialog = window.elements(Role::AlertDialog).remove(0);
            assert_eq!(dialog.description(), Some(NO_WAY_BACK));
            // The keyboard starts at the button that changes nothing.
            window.press(key);
            assert_eq!(window.dialogs(), [""; 0]);
            assert!(names(&mut window, "trash").contains(&name.to_owned()));
        }
        window.click("delete-for-good");
        window.focus("confirm-delete-for-good");
        window.press("enter");
        assert!(!names(&mut window, "trash").contains(&name.to_owned()));
    }
    assert_eq!(names(&mut window, "trash"), ["birch"]);

    // It comes back without its key, and says so.
    select(&mut window, "trash", "birch");
    window.click("restore");
    assert_eq!(window.dialogs(), [""; 0]);
    window.click_area("Hosts");
    for (name, user) in [
        ("atlas", "alice"),
        ("birch", "alice"),
        ("shared", "admin-user"),
    ] {
        select(&mut window, "hosts", name);
        let details = window.label("host-details").unwrap();
        assert!(
            details.ends_with(&format!("User: {user}\nKey: None")),
            "{details}"
        );
        // A password may be enough.
        assert_eq!(window.label("connect-obstacle"), None);
    }
    window.close();
    let file = in_file(dir.path());
    assert!(file.identities.is_empty());
    let keys: Vec<_> = file.keys.iter().map(|key| key.id).collect();
    assert_eq!(keys, [home.id]);
}

#[gpui_kit::test]
async fn empties_the_trash_and_nothing_else(cx: &mut TestAppContext) {
    let (work, home) = (
        key("empty-work").named("work"),
        key("empty-home").named("home"),
    );
    let mut hosts = vec![
        host("atlas", &work),
        host("birch", &home),
        host("cedar", &home),
    ];
    hosts[0].deleted_at = ago(DAY);
    hosts[1].deleted_at = ago(DAY);
    let dir = data_dir_with_hosts(hosts);
    prepare(dir.path(), |contents| {
        contents.identities.push(identity("admin", None));
        contents.identities[0].deleted_at = ago(DAY);
        let mut keys = contents.keys.iter_mut();
        keys.find(|key| key.name == "work").unwrap().deleted_at = ago(DAY);
    });
    let mut window = open(dir.path(), cx).await;
    window.click("empty-trash");
    assert_eq!(window.dialogs(), ["Delete all 4 entries for good?"]);
    window.press("enter");
    assert_eq!(names(&mut window, "trash").len(), 4);

    // Whatever is restored while the question is open stays.
    window.click("empty-trash");
    window.vault(|vault, cx| {
        let restore = move |contents: &mut Contents| contents.restore_key(work.id);
        vault.change(restore, cx).detach();
    });
    window.focus("confirm-delete-for-good");
    window.press("enter");
    assert!(window.is_there("trash-is-empty"));
    assert!(is_disabled(&mut window, "empty-trash"));
    window.close();
    let file = in_file(dir.path());
    assert!(file.identities.is_empty());
    let hosts: Vec<_> = file.hosts.iter().map(|host| host.name.as_str()).collect();
    assert_eq!(hosts, ["cedar"]);
    assert_eq!(file.keys.len(), 2);
}

#[gpui_kit::test]
async fn keeps_the_session_of_a_host_that_is_deleted_for_good(cx: &mut TestAppContext) {
    let (listener, port) = silent_host();
    let mut atlas = host("atlas", &key("session"));
    atlas.address = "127.0.0.1".to_owned();
    atlas.port = port;
    let mut window = Window::open(atlas, cx).await;
    let _connection = accept(&listener);
    window.click_tab(0);
    select(&mut window, "hosts", "atlas");
    window.click("delete-host");
    window.click_area("Trash");
    window.click("empty-trash");
    window.click("confirm-delete-for-good");
    assert!(window.is_there("trash-is-empty"));
    assert_eq!(window.titles(), ["Vault", "atlas"]);
    window.click_tab(1);
    assert_eq!(window.state(), SessionState::Connecting);
}

#[gpui_kit::test]
async fn leaves_nothing_of_a_question_when_it_locks(cx: &mut TestAppContext) {
    let mut atlas = host("atlas", &key("locks"));
    atlas.deleted_at = ago(DAY);
    let dir = data_dir_with_hosts(vec![atlas]);
    prepare(dir.path(), |contents| {
        contents.keys[0].deleted_at = ago(DAY)
    });
    let mut window = open(dir.path(), cx).await;
    for button in ["restore", "delete-for-good", "empty-trash"] {
        select(&mut window, "trash", "atlas");
        window.click(button);
        assert_eq!(window.dialogs().len(), 1);
        window.press_lock();
        window.assert_only_the_lock_screen_is_there();
        window.unlock();
        assert_eq!(window.dialogs(), [""; 0]);
        assert_eq!(names(&mut window, "trash").len(), 2);
    }
}

/// Sets when the Host was deleted while the Vault is open.
fn trash_host(window: &mut Window, name: &'static str, deleted_at: Option<SystemTime>) {
    window.vault(|vault, cx| {
        let change = move |contents: &mut Contents| {
            let mut hosts = contents.hosts.iter_mut();
            hosts.find(|host| host.name == name).unwrap().deleted_at = deleted_at;
        };
        vault.change(change, cx).detach();
    });
    window.advance_clock(Duration::ZERO);
}

#[gpui_kit::test]
async fn deletes_for_good_after_30_days_when_it_unlocks(cx: &mut TestAppContext) {
    let (work, home) = (key("due-work").named("work"), key("due-home").named("home"));
    let hosts = ["atlas", "birch", "cedar", "delta"].map(|name| host(name, &home));
    let mut hosts = hosts.to_vec();
    hosts.push(host("elder", &work));
    hosts[0].deleted_at = ago(31 * DAY);
    hosts[1].deleted_at = ago(29 * DAY);
    // The clock was set back since then.
    hosts[2].deleted_at = Some(SystemTime::now() + 400 * DAY);
    let dir = data_dir_with_hosts(hosts);
    prepare(dir.path(), |contents| {
        contents.identities.push(identity("admin", None));
        contents.identities[0].deleted_at = ago(31 * DAY);
        let mut keys = contents.keys.iter_mut();
        keys.find(|key| key.name == "work").unwrap().deleted_at = ago(31 * DAY);
    });
    let later = in_file(dir.path()).hosts[2].deleted_at;
    let mut window = open(dir.path(), cx).await;
    let expected = [["cedar", "Host", "30"], ["birch", "Host", "1"]];
    assert_eq!(rows(&mut window), expected);
    window.close();
    let file = in_file(dir.path());
    let hosts: Vec<_> = file.hosts.iter().map(|host| host.name.as_str()).collect();
    assert_eq!(hosts, ["birch", "cedar", "delta", "elder"]);
    assert_eq!(file.hosts[1].deleted_at, later);
    let HostLogin::Own(login) = &file.hosts[3].login else {
        panic!("has no login of its own");
    };
    assert_eq!(login.key, None);
    assert!(file.identities.is_empty());
    assert_eq!(file.keys.len(), 1);
}

#[gpui_kit::test]
async fn deletes_for_good_once_a_day_while_it_is_open(cx: &mut TestAppContext) {
    let key = key("daily");
    let hosts = ["atlas", "birch"].map(|name| host(name, &key));
    let dir = data_dir_with_hosts(hosts.to_vec());
    prepare(dir.path(), |contents| {
        contents.settings.auto_lock = AutoLock::Never;
    });
    let minute = Duration::from_secs(60);
    let mut window = open(dir.path(), cx).await;
    trash_host(&mut window, "atlas", ago(31 * DAY));
    assert_eq!(rows(&mut window), [["atlas", "Host", "0"]]);
    window.advance_clock(DAY);
    assert!(window.is_there("trash-is-empty"));

    trash_host(&mut window, "birch", ago(31 * DAY));
    window.advance_clock(DAY - minute);
    assert_eq!(names(&mut window, "trash"), ["birch"]);
    // It is locked when the second day is over.
    window.press_lock();
    let file = || fs::read(dir.path().join("vault.cryterm")).unwrap();
    // It would look different if it was written again.
    let before = file();
    window.advance_clock(2 * minute);
    assert!(file() == before);
    window.unlock();
    assert!(window.is_there("trash-is-empty"));
}

/// An old Backup may bring what has been deleted long ago. The user has a day to
/// get at it, or until the next unlocking.
#[gpui_kit::test]
async fn deletes_nothing_from_a_backup_within_a_day(cx: &mut TestAppContext) {
    let mut atlas = host("atlas", &key("restored"));
    atlas.deleted_at = ago(31 * DAY);
    let former = data_dir_with_hosts(vec![atlas]);
    let path = former.path().join("my.cryterm-backup");
    let password = Password::new(PASSWORD).unwrap();
    Vault::unlock(former.path(), &password)
        .unwrap()
        .write_backup(&path, &password, KdfCost::MINIMUM)
        .unwrap();
    let dir = data_dir_with_hosts(Vec::new());
    prepare(dir.path(), |contents| {
        contents.settings.auto_lock = AutoLock::Never;
    });
    let minute = Duration::from_secs(60);
    let mut window = open(dir.path(), cx).await;
    window.advance_clock(DAY - minute);
    let backup = Backup::open(&path, &password).unwrap();
    window.vault(|vault, cx| vault.restore(backup, cx).detach());
    window.wait_until("the backup is restored", |window| {
        !names(window, "trash").is_empty()
    });
    window.advance_clock(DAY - minute);
    assert_eq!(names(&mut window, "trash"), ["atlas"]);
    window.advance_clock(minute);
    assert!(window.is_there("trash-is-empty"));
}

#[cfg(unix)]
#[gpui_kit::test]
async fn unlocks_also_if_it_cannot_delete_for_good(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let mut atlas = host("atlas", &key("read-only"));
    atlas.deleted_at = ago(29 * DAY);
    let dir = data_dir_with_hosts(vec![atlas]);
    let set_mode = |mode| {
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(mode)).unwrap();
    };
    for (days, tries) in [(29, false), (31, true)] {
        prepare(dir.path(), |contents| {
            contents.hosts[0].deleted_at = ago(days * DAY)
        });
        set_mode(0o500);
        let log = Log::default();
        let writer = log.clone();
        let subscriber = tracing_subscriber::fmt().with_writer(move || writer.clone());
        let logging = subscriber.set_default();
        let mut window = open(dir.path(), cx).await;
        assert_eq!(names(&mut window, "trash"), ["atlas"]);
        // The user has changed nothing.
        assert!(!window.is_there("unsaved-notice"));
        window.close();
        drop(logging);
        set_mode(0o700);
        let text = log.text();
        assert_eq!(
            text.contains("a change of the vault is not saved"),
            tries,
            "{text}"
        );
    }
}

/// Shows the Area, unless it is shown already. Its heading then has the same name as
/// its entry in the navigation.
fn go_to(window: &mut Window, area: &str) {
    if window.shown_area() != area {
        window.click_area(area);
    }
}

/// Something that the user does.
type Step = fn(&mut Window);

/// Deletes something with this name in the Area that is shown.
type Delete = fn(&mut Window, &str);

const AREAS: [(&str, &str, Delete); 2] = [
    ("Hosts", "hosts", |window, name| {
        select(window, "hosts", name);
        window.click("delete-host");
    }),
    ("Keys", "keys", |window, name| {
        select(window, "keys", name);
        window.click("delete-key");
        window.click("confirm-delete-key");
    }),
];

#[gpui_kit::test]
async fn takes_back_exactly_the_last_deletion(cx: &mut TestAppContext) {
    let names_of_all = ["atlas", "birch", "cedar"];
    let hosts = names_of_all.map(|name| {
        let key = key(&format!("undo-{name}")).named(name);
        let mut host = host(name, &key);
        host.group = Some("Homelab".to_owned());
        host
    });
    let mut window = Window::open_with(hosts.to_vec(), cx).await;
    let before = contents(&mut window, Contents::clone);
    for (area, list, delete) in AREAS {
        window.click_area(area);
        delete(&mut window, "atlas");
        let notice = "Moved to trash: “atlas”";
        assert_eq!(window.label("deleted-notice").as_deref(), Some(notice));
        delete(&mut window, "birch");
        let notice = "Moved to trash: “birch”";
        assert_eq!(window.label("deleted-notice").as_deref(), Some(notice));
        window.focus("undo-delete");
        window.press("enter");
        assert_eq!(names(&mut window, list), ["birch", "cedar"]);
        assert!(!window.is_there("deleted-notice"));

        window.click_area("Trash");
        assert_eq!(names(&mut window, "trash"), ["atlas"]);
        select(&mut window, "trash", "atlas");
        window.click("restore");
        let mut after = contents(&mut window, Contents::clone);
        // Every deletion and its way back.
        after.history.clone_from(&before.history);
        assert!(after == before);
    }
}

#[gpui_kit::test]
async fn forgets_a_deletion_once_something_else_happens(cx: &mut TestAppContext) {
    let next: [(&str, Step); 4] = [
        ("dismiss", |window| window.click("dismiss-deleted-notice")),
        ("another area", |window| window.click_area("Snippets")),
        ("lock", |window| {
            window.press_lock();
            window.unlock();
        }),
        ("another change", |window| trash_host(window, "cedar", None)),
    ];
    let names_of_all = ["atlas", "birch", "cedar"];
    let hosts = names_of_all.map(|name| {
        let key = key(&format!("forget-{name}")).named(name);
        host(name, &key)
    });
    let mut window = Window::open_with(hosts.to_vec(), cx).await;
    let before = contents(&mut window, Contents::clone);
    for (area, _, delete) in AREAS {
        for (what, next) in next {
            go_to(&mut window, area);
            delete(&mut window, "atlas");
            assert!(window.is_there("deleted-notice"));
            next(&mut window);
            go_to(&mut window, area);
            assert!(!window.is_there("deleted-notice"), "{area}: {what}");
            let before = before.clone();
            window.vault(|vault, cx| {
                let reset = |contents: &mut Contents| *contents = before;
                vault.change(reset, cx).detach();
            });
            window.advance_clock(Duration::ZERO);
        }
    }
}

#[cfg(unix)]
#[gpui_kit::test]
async fn offers_to_take_back_a_deletion_until_that_is_saved(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let atlas = host("atlas", &key("undo-read-only").named("atlas"));
    let dir = data_dir_with_hosts(vec![atlas]);
    let set_mode = |mode| {
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(mode)).unwrap();
    };
    let mut window = open(dir.path(), cx).await;
    for (area, list, delete) in AREAS {
        window.click_area(area);
        set_mode(0o500);
        delete(&mut window, "atlas");
        assert!(!window.is_there("deleted-notice"));
        assert!(window.is_there("unsaved-notice"));
        set_mode(0o700);
        delete(&mut window, "atlas");
        set_mode(0o500);
        window.click("undo-delete");
        assert!(window.is_there("unsaved-notice"));
        assert_eq!(names(&mut window, list), [""; 0]);
        set_mode(0o700);
        window.click("undo-delete");
        assert_eq!(names(&mut window, list), ["atlas"]);
        assert!(!window.is_there("unsaved-notice"));
    }
}

#[gpui_kit::test]
async fn keeps_workspaces_port_forwards_and_snippets_too(cx: &mut TestAppContext) {
    let atlas = host("atlas", &key("other-kinds"));
    let host = atlas.id;
    let dir = data_dir_with_hosts(vec![atlas]);
    prepare(dir.path(), |contents| {
        contents.workspaces.push(Workspace {
            id: WorkspaceId::random(),
            name: "watch".to_owned(),
            layout: Layout::Terminal(SavedTerminal::Host(host)),
            view: WorkspaceView::Split,
            deleted_at: None,
        });
        contents.port_forwards.push(PortForward {
            id: PortForwardId::random(),
            name: "database".to_owned(),
            host,
            rule: ForwardRule::Dynamic {
                bind: Endpoint {
                    address: "127.0.0.1".to_owned(),
                    port: 1080,
                },
            },
            reconnects: false,
            deleted_at: None,
        });
        contents.snippets.push(Snippet {
            id: SnippetId::random(),
            name: "log".to_owned(),
            command: "tail -f log".to_owned(),
            group: None,
            defaults: BTreeMap::new(),
            deleted_at: None,
        });
    });
    let delete_all = |contents: &mut Contents| {
        contents.workspaces[0].deleted_at = ago(DAY * 1 / 2);
        contents.port_forwards[0].deleted_at = ago(DAY * 3 / 2);
        contents.snippets[0].deleted_at = ago(DAY * 5 / 2);
    };
    let before = in_file(dir.path());
    prepare(dir.path(), delete_all);
    let mut window = open(dir.path(), cx).await;
    let expected = [
        ["watch", "Workspace", "30"],
        ["database", "Port forward", "29"],
        ["log", "Snippet", "28"],
    ];
    assert_eq!(rows(&mut window), expected);
    for [name, ..] in expected {
        select(&mut window, "trash", name);
        window.click("restore");
        assert_eq!(window.dialogs(), [""; 0]);
    }
    assert!(rows(&mut window).is_empty());
    let same = contents(&mut window, |contents| {
        contents.workspaces == before.workspaces
            && contents.port_forwards == before.port_forwards
            && contents.snippets == before.snippets
    });
    assert!(same);

    window.vault(|vault, cx| vault.change(delete_all, cx).detach());
    window.settle();
    for [name, ..] in expected {
        select(&mut window, "trash", name);
        window.click("delete-for-good");
        window.click("confirm-delete-for-good");
    }
    window.close();
    let file = in_file(dir.path());
    assert!(file.workspaces.is_empty());
    assert!(file.port_forwards.is_empty());
    assert!(file.snippets.is_empty());
}
