//! Making, changing, grouping and deleting Hosts in the Area "Hosts".

mod support;

use std::time::{Duration, Instant, SystemTime};

use cryterm_app::{SessionState, host_element_id};
use cryterm_ssh::EndReason;
use cryterm_vault::{
    Contents, Host, HostId, HostLogin, Identity, IdentityId, KeyId, Login, Password, SecretText,
    Vault,
};
use gpui_kit::{App, Role, ScrollDelta, TestAppContext, point, px, test::TestWindowExt};
use support::{
    network::{accept, silent_host},
    session::{PASSWORD, Window, data_dir_with_hosts, data_dir_with_vault},
    vault_host::{VaultHost, VaultKey},
};

/// Something that the user does.
type Step = fn(&mut Window);

/// Leaves the form for a Host, maybe to the one with this id.
type Leave = fn(&mut gpui_kit::Window, &mut App, HostId);

/// Every test uses a name of its own.
fn key(test: &str) -> VaultKey {
    VaultKey::generate(&format!("manage-{test}"))
}

/// A Host that nobody connects to.
fn host(name: &str, group: Option<&str>, key: &VaultKey) -> VaultHost {
    let mut host = VaultHost::new("192.0.2.10", 22, "alice", key.clone()).named(name);
    host.group = group.map(str::to_owned);
    host
}

/// The names of all Hosts in the order in which they are shown.
fn names(window: &mut Window) -> Vec<String> {
    let mut cards = window.elements(Role::ListBoxOption);
    cards.retain(|card| card.path().contains(&"hosts".into()));
    let cards = cards.into_iter();
    cards.map(|card| card.label().unwrap().to_owned()).collect()
}

fn headings(window: &mut Window) -> Vec<String> {
    let mut headings = window.elements(Role::Heading);
    headings.retain(|heading| heading.path().contains(&"hosts".into()));
    let headings = headings.into_iter();
    headings
        .map(|heading| heading.label().unwrap().to_owned())
        .collect()
}

fn contents<R>(window: &mut Window, read: impl FnOnce(&Contents) -> R) -> R {
    window.vault(|vault, _| read(vault.contents().expect("the vault is open")))
}

/// The Host with this name as it is in the Vault, also in the Trash.
fn stored(window: &mut Window, name: &str) -> Host {
    contents(window, |contents| {
        let mut hosts = contents.hosts.iter();
        let host = hosts.find(|host| host.name == name);
        host.unwrap_or_else(|| panic!("no host {name}")).clone()
    })
}

fn select(window: &mut Window, name: &str) {
    let id = stored(window, name).id;
    window.draw();
    window.update(|window, cx| window.click(host_element_id(id), cx));
    window.advance_clock(Duration::ZERO);
}

/// Replaces what is in the field.
fn fill(window: &mut Window, field: &'static str, text: &str) {
    window.click(field);
    let is_mac = cfg!(target_os = "macos");
    window.press(if is_mac { "cmd-a" } else { "ctrl-a" });
    window.press("backspace");
    window.input(text);
}

/// Opens a menu with the keyboard and chooses the entry at this position.
fn choose(window: &mut Window, menu: &'static str, position: usize) {
    window.focus(menu);
    choose_in_open_menu(window, position);
}

fn choose_in_open_menu(window: &mut Window, position: usize) {
    window.press("enter");
    for _ in 0..=position {
        window.press("down");
    }
    window.press("enter");
}

/// Does the same with the menu beside the heading of a Group.
fn choose_for_group(window: &mut Window, group: &str, position: usize) {
    let label = format!("Group {group}");
    window.wait_until("the menu has the keyboard", |window| {
        window.press("tab");
        let mut buttons = window.elements(Role::Button).into_iter();
        buttons.any(|button| button.focused() == Some(true) && button.label() == Some(&label))
    });
    choose_in_open_menu(window, position);
}

fn is_disabled(window: &mut Window, button: &'static str) -> bool {
    window.draw();
    window.update(|window, _| window.find(button).disabled() == Some(true))
}

#[gpui_kit::test]
async fn keeps_new_changed_and_deleted_hosts_after_a_restart(cx: &mut TestAppContext) {
    let dir = data_dir_with_vault();
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    window.vault(|vault, cx| {
        let key = key("new").key;
        vault.add_key("work laptop".to_owned(), key, cx).detach();
    });
    window.focus("new-first-host");
    window.press("enter");
    assert_eq!(window.label("host-form-title").unwrap(), "New host");
    // The form is filled in and saved by keyboard alone.
    window.input(" atlas ");
    window.press("tab");
    window.input(" 192.0.2.7 ");
    window.focus("host-user");
    window.input("alice");
    window.focus("host-group");
    window.input("Homelab ");
    choose(&mut window, "choose-key", 1);
    assert_eq!(window.label("choose-key").unwrap(), "Key: work laptop");
    window.focus("host-user");
    window.press("enter");

    assert!(!window.is_there("host-form-title"));
    assert_eq!(names(&mut window), ["atlas"]);
    assert_eq!(headings(&mut window), ["Homelab"]);
    let details = "Address: 192.0.2.7\nPort: 22\nUser: alice\nKey: work laptop";
    assert_eq!(window.label("host-details").unwrap(), details);
    assert!(!is_disabled(&mut window, "connect"));
    let created = stored(&mut window, "atlas");

    window.close();
    cx.update(|cx| cx.clear_key_bindings());
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    assert_eq!(names(&mut window), ["atlas"]);
    assert_eq!(stored(&mut window, "atlas"), created);
    select(&mut window, "atlas");
    assert_eq!(window.label("host-details").unwrap(), details);

    window.click("edit-host");
    fill(&mut window, "host-name", "harbor");
    fill(&mut window, "host-port", "2222");
    window.press("enter");
    let changed = stored(&mut window, "harbor");
    assert_eq!((changed.id, changed.port), (created.id, 2222));
    window.close();
    cx.update(|cx| cx.clear_key_bindings());
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    assert_eq!(names(&mut window), ["harbor"]);
    assert_eq!(stored(&mut window, "harbor"), changed);

    select(&mut window, "harbor");
    window.click("delete-host");
    let deleted = stored(&mut window, "harbor");
    window.close();
    cx.update(|cx| cx.clear_key_bindings());
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    assert_eq!(names(&mut window), [""; 0]);
    assert!(deleted.deleted_at.is_some());
    assert_eq!(stored(&mut window, "harbor"), deleted);
}

/// Everything that the form does not show, or that nobody has changed in it.
#[gpui_kit::test]
async fn changes_only_what_was_changed_in_the_form(cx: &mut TestAppContext) {
    let (first, second) = (key("first").named("first"), key("second").named("second"));
    let mut atlas = host("atlas", Some("Homelab"), &first);
    atlas.tags = vec!["web".to_owned()];
    atlas.notes = "in the cellar".to_owned();
    atlas.jump_host = Some(HostId::random());
    atlas.forwarded_keys = vec![first.id];
    atlas.last_used = Some(SystemTime::UNIX_EPOCH);
    let harbor = host("harbor", None, &second);
    // Any sealed secret does for the password.
    let mut window = Window::open_with(vec![atlas, harbor], cx).await;
    window.vault(|vault, cx| {
        let change = |contents: &mut Contents| {
            let sealed = contents.keys[1].private_key.clone();
            if let HostLogin::Own(login) = &mut contents.hosts[0].login {
                login.password = Some(sealed);
            }
        };
        vault.change(change, cx).detach();
    });
    window.advance_clock(Duration::ZERO);
    let before = stored(&mut window, "atlas");

    select(&mut window, "atlas");
    window.click("edit-host");
    assert_eq!(window.label("host-form-title").unwrap(), "Edit host");
    // The Group gets another name meanwhile.
    choose_for_group(&mut window, "Homelab", 0);
    fill_form_dialog(&mut window, "Lab");
    fill(&mut window, "host-port", "2222");
    choose(&mut window, "choose-key", 2);
    window.click("save-host");
    let mut expected = before.clone();
    expected.port = 2222;
    expected.group = Some("Lab".to_owned());
    if let HostLogin::Own(login) = &mut expected.login {
        login.key = Some(second.id);
    }
    assert_eq!(stored(&mut window, "atlas"), expected);

    // Without a name, the address counts, also if that changes later.
    window.click("edit-host");
    fill(&mut window, "host-name", "");
    window.press("enter");
    window.click("edit-host");
    fill(&mut window, "host-address", "192.0.2.99");
    window.press("enter");
    expected.name = "192.0.2.99".to_owned();
    expected.address = expected.name.clone();
    assert_eq!(stored(&mut window, "192.0.2.99"), expected);

    // The Host gets a name elsewhere meanwhile.
    window.click("edit-host");
    window.vault(|vault, cx| {
        let change = |contents: &mut Contents| contents.hosts[0].name = "harbor".to_owned();
        vault.change(change, cx).detach();
    });
    fill(&mut window, "host-address", "192.0.2.100");
    window.press("enter");
    expected.name = "harbor".to_owned();
    expected.address = "192.0.2.100".to_owned();
    assert_eq!(stored(&mut window, "harbor"), expected);
}

fn fill_form_dialog(window: &mut Window, text: &str) {
    assert!(window.form_dialog().is_some());
    let is_mac = cfg!(target_os = "macos");
    window.press(if is_mac { "cmd-a" } else { "ctrl-a" });
    window.input(text);
    window.press("enter");
}

#[gpui_kit::test]
async fn leaves_a_login_to_the_identity_it_belongs_to(cx: &mut TestAppContext) {
    let key = key("identity");
    let mut atlas = host("atlas", None, &key);
    let id = IdentityId::random();
    atlas.login = HostLogin::Identity(id);
    let mut window = Window::open_with(vec![atlas], cx).await;
    let identity = Identity {
        id,
        name: "admin".to_owned(),
        login: Login {
            user: "root".to_owned(),
            key: Some(key.id),
            password: None,
        },
        deleted_at: None,
    };
    window.vault(|vault, cx| {
        let change = |contents: &mut Contents| contents.identities.push(identity);
        vault.change(change, cx).detach();
    });
    window.advance_clock(Duration::ZERO);
    select(&mut window, "atlas");
    let details = window.label("host-details").unwrap();
    assert!(details.contains("User: root\nKey: test"), "{details}");
    window.click("edit-host");
    assert!(is_disabled(&mut window, "choose-key"));
    window.click("host-user");
    window.update(|window, _| assert_ne!(window.find("host-user").focused(), Some(true)));
    fill(&mut window, "host-port", "2222");
    window.press("enter");
    let stored = stored(&mut window, "atlas");
    assert_eq!((stored.port, stored.login), (2222, HostLogin::Identity(id)));
}

#[gpui_kit::test]
async fn names_what_is_wrong_beside_the_field(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click("new-host");
    window.press("enter");
    let problem = |window: &mut Window, id| window.label(id);
    let address = Some("The address is missing.".to_owned());
    let user = Some("The user is missing.".to_owned());
    assert_eq!(problem(&mut window, "address-problem"), address);
    assert_eq!(problem(&mut window, "user-problem"), user);
    assert_eq!(problem(&mut window, "port-problem"), None);

    // All of it is in reach in the smallest window.
    window.resize(880., 540.);
    window.update(|window, _| {
        let save = window.find("save-host").bounds();
        assert!(save.bottom() <= px(540.) && window.find("cancel-host").visible());
    });

    // The first wrong field has the keyboard.
    window.input("192.0.2.7");
    fill(&mut window, "host-user", "alice");
    let port = Some("The port is a number from 1 to 65535.".to_owned());
    for wrong in ["", "0", "65536", "ssh", "-1"] {
        fill(&mut window, "host-port", wrong);
        window.press("enter");
        assert_eq!(problem(&mut window, "port-problem"), port, "{wrong:?}");
        assert_eq!(problem(&mut window, "address-problem"), None);
        assert_eq!(problem(&mut window, "user-problem"), None);
        assert_eq!(names(&mut window), [""; 0]);
    }
    fill(&mut window, "host-port", " 65535 ");
    window.press("enter");
    assert_eq!(names(&mut window), ["192.0.2.7"]);
    assert_eq!(stored(&mut window, "192.0.2.7").port, 65535);
}

#[gpui_kit::test]
async fn asks_before_it_discards_changes(cx: &mut TestAppContext) {
    let key = key("discard");
    let hosts = ["atlas", "harbor"].map(|name| host(name, None, &key));
    let mut window = Window::open_with(hosts.to_vec(), cx).await;
    select(&mut window, "atlas");
    // Without changes there is nothing to ask.
    window.click("edit-host");
    select(&mut window, "harbor");
    assert!(window.dialogs().is_empty());
    assert_eq!(window.label("side-panel-host").unwrap(), "harbor");

    let leave: [(Step, &str); 2] = [
        (|window| select(window, "atlas"), "side-panel-host"),
        (|window| window.click("new-host"), "host-form-title"),
    ];
    for (leave, shown) in leave {
        select(&mut window, "harbor");
        window.click("edit-host");
        fill(&mut window, "host-user", "bob");
        // The Host itself is no other one.
        select(&mut window, "harbor");
        assert!(window.dialogs().is_empty());
        leave(&mut window);
        assert_eq!(window.dialogs(), ["Discard your changes?"]);
        // The first button and Escape change nothing.
        for key in ["enter", "escape"] {
            window.press(key);
            assert!(window.dialogs().is_empty());
            assert_eq!(window.label("host-form-title").unwrap(), "Edit host");
            leave(&mut window);
        }
        window.click("answer-yes");
        assert_ne!(
            window.label("host-form-title").as_deref(),
            Some("Edit host")
        );
        assert!(window.is_there(shown));
        window.press("escape");
    }

    // Escape gives up without a question.
    select(&mut window, "harbor");
    window.click("edit-host");
    fill(&mut window, "host-user", "bob");
    window.press("escape");
    assert!(window.dialogs().is_empty());
    assert_eq!(window.label("side-panel-host").unwrap(), "harbor");
    window.click("edit-host");
    fill(&mut window, "host-user", "bob");
    window.click("cancel-host");
    assert!(!window.is_there("host-form-title"));
    assert_eq!(stored(&mut window, "harbor"), hosts[1].host);
}

#[gpui_kit::test]
async fn keeps_the_form_while_the_user_is_elsewhere(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.toggle_palette();
    window.choose("new host");
    window.input("half");
    // The palette gives the keyboard back.
    window.toggle_palette();
    window.press("escape");
    window.input(" typed");
    // So does a menu that is closed without a choice.
    window.focus("choose-key");
    window.press("enter");
    window.press("escape");
    assert!(window.is_there("host-form-title"));
    // Whatever the Area has shown last, the way leads to the keys of the user.
    window.click_area("Keys");
    window.click("show-known-keys");
    window.click_area("Hosts");
    choose(&mut window, "choose-key", 1);
    assert_eq!(window.shown_area(), "Keys");
    window.click("new-key");
    window.input("fresh");
    window.press("enter");
    window.toggle_palette();
    window.choose("hosts");
    choose(&mut window, "choose-key", 1);
    assert_eq!(window.label("choose-key").unwrap(), "Key: fresh");
    fill(&mut window, "host-address", "192.0.2.7");
    fill(&mut window, "host-user", "alice");
    window.press("enter");
    assert_eq!(names(&mut window), ["half typed"]);
}

/// The user deletes the chosen key for good while the form is open.
#[gpui_kit::test]
async fn saves_no_key_that_is_gone_by_then(cx: &mut TestAppContext) {
    let (stays, gone) = (key("stays").named("stays"), key("gone").named("vanishes"));
    for name in ["atlas", "new"] {
        let hosts = vec![host("atlas", None, &stays), host("harbor", None, &gone)];
        let mut window = Window::open_with(hosts, cx).await;
        if name == "atlas" {
            select(&mut window, name);
            window.click("edit-host");
        } else {
            window.click("new-host");
            window.input(name);
            fill(&mut window, "host-address", "192.0.2.7");
            fill(&mut window, "host-user", "alice");
        }
        choose(&mut window, "choose-key", 2);
        assert_eq!(window.label("choose-key").unwrap(), "Key: vanishes");
        let id = gone.id;
        let purged = window.vault(|vault, cx| {
            let purge = move |contents: &mut Contents| contents.keys.retain(|key| key.id != id);
            vault.change(purge, cx)
        });
        purged.await.unwrap();
        window.click("save-host");
        assert!(!window.is_there("host-form-title"));
        let HostLogin::Own(login) = stored(&mut window, name).login else {
            panic!("has a login of its own");
        };
        assert_eq!(login.key, None);
        window.close();
        cx.update(|cx| cx.clear_key_bindings());
    }
}

/// The form is half filled in, or still to be saved when it locks.
#[gpui_kit::test]
async fn leaves_nothing_of_a_form_when_it_locks(cx: &mut TestAppContext) {
    let key = key("locks");
    let hosts = vec![
        host("atlas", Some("Homelab"), &key),
        host("harbor", Some("Studio"), &key),
    ];
    let mut window = Window::open_with(hosts, cx).await;
    window.connect_screen_reader();
    let preparations: [fn(&mut Window); 7] = [
        |window| {
            window.click("new-host");
            window.input("half a name");
        },
        |window| {
            select(window, "atlas");
            window.click("edit-host");
            fill(window, "host-user", "half a name");
        },
        |window| {
            select(window, "atlas");
            window.click("edit-host");
            fill(window, "host-user", "half a name");
            select(window, "harbor");
            assert_eq!(window.dialogs(), ["Discard your changes?"]);
        },
        |window| {
            window.click("new-host");
            window.focus("choose-key");
            window.press("enter");
        },
        |window| {
            window.click("new-host");
            window.focus("choose-group");
            window.press("enter");
        },
        |window| {
            choose_for_group(window, "Homelab", 0);
            window.input("half a name");
        },
        |window| {
            choose_for_group(window, "Homelab", 0);
            fill_form_dialog(window, "Studio");
            assert_eq!(window.dialogs(), ["Merge “Homelab” into “Studio”?"]);
        },
    ];
    for (index, prepare) in preparations.into_iter().enumerate() {
        prepare(&mut window);
        window.press_lock();
        window.assert_only_the_lock_screen_is_there();
        let tree = window.accessibility_tree();
        for hidden in ["half a name", "atlas", "Homelab", "Studio"] {
            assert!(!tree.contains(hidden), "{index}: {tree}");
        }
        window.unlock();
        assert_eq!(names(&mut window), ["atlas", "harbor"], "{index}");
        assert_eq!(headings(&mut window), ["Homelab", "Studio"], "{index}");
        assert!(!window.is_there("host-form-title"), "{index}");
        assert!(window.dialogs().is_empty() && window.form_dialog().is_none());
        assert_eq!(stored(&mut window, "atlas").login, {
            let login = Login {
                user: "alice".to_owned(),
                key: Some(key.id),
                password: None,
            };
            HostLogin::Own(login)
        });
    }
}

#[cfg(unix)]
#[gpui_kit::test]
async fn keeps_the_form_if_the_host_cannot_be_saved(cx: &mut TestAppContext) {
    use std::{fs, os::unix::fs::PermissionsExt};
    let dir = data_dir_with_hosts(vec![host("atlas", None, &key("unsaved"))]);
    let set_mode = |mode| {
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(mode)).unwrap();
    };
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    select(&mut window, "atlas");
    window.click("edit-host");
    fill(&mut window, "host-name", "harbor");
    set_mode(0o500);
    window.press("enter");
    let reason = "The last change is not saved. The vault cannot be written: permission denied.";
    assert_eq!(window.label("unsaved-notice").as_deref(), Some(reason));
    assert_eq!(names(&mut window), ["atlas"]);
    assert_eq!(window.label("host-form-title").unwrap(), "Edit host");

    // Neither does anything else change.
    window.click("cancel-host");
    window.click("delete-host");
    assert_eq!(names(&mut window), ["atlas"]);
    assert!(!window.is_there("deleted-notice"));

    window.click("edit-host");
    fill(&mut window, "host-name", "harbor");
    window.press("enter");
    set_mode(0o700);
    // What was typed is still there.
    window.press("enter");
    assert_eq!(names(&mut window), ["harbor"]);
    assert!(!window.is_there("unsaved-notice"));
}

/// The user wants to leave the form before the Host is written.
#[cfg(unix)]
#[gpui_kit::test]
async fn leaves_the_form_only_once_the_host_is_saved(cx: &mut TestAppContext) {
    use std::{fs, os::unix::fs::PermissionsExt};
    let key = key("leaving");
    let hosts = ["atlas", "harbor"].map(|name| host(name, None, &key));
    let harbor = hosts[1].id;
    let dir = data_dir_with_hosts(hosts.to_vec());
    let set_mode = |mode| {
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(mode)).unwrap();
    };
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    let leave: [(Leave, &str); 4] = [
        (
            |window, cx, id| window.click(host_element_id(id), cx),
            "harbor",
        ),
        (|window, cx, _| window.click("new-host", cx), "New host"),
        (|window, cx, _| window.press("escape", cx), "atlas"),
        (|window, cx, _| window.click("cancel-host", cx), "atlas"),
    ];
    for (index, (leave, shown)) in leave.into_iter().enumerate() {
        select(&mut window, "atlas");
        window.click("edit-host");
        let user = format!("user {index}");
        fill(&mut window, "host-user", &user);
        let save_and_leave = |window: &mut Window| {
            window.draw();
            // Nothing in the background gets its turn in between.
            window.update(|window, cx| {
                window.click("save-host", cx);
                window.render_frame(cx);
                leave(window, cx, harbor);
            });
            window.advance_clock(Duration::ZERO);
        };
        set_mode(0o500);
        save_and_leave(&mut window);
        set_mode(0o700);
        assert!(window.is_there("unsaved-notice"), "{index}");
        assert!(window.dialogs().is_empty(), "{index}");
        let title = window.label("host-form-title");
        assert_eq!(title.as_deref(), Some("Edit host"), "{index}");

        // What was typed is still there, and nobody leaves later on.
        window.click("save-host");
        let title = window.label("side-panel-host");
        assert_eq!(title.as_deref(), Some("atlas"), "{index}");
        let login = stored(&mut window, "atlas").login;
        assert!(matches!(login, HostLogin::Own(login) if login.user == user));

        window.click("edit-host");
        fill(&mut window, "host-user", "carol");
        save_and_leave(&mut window);
        assert!(window.dialogs().is_empty(), "{index}");
        let title = match shown {
            "New host" => window.label("host-form-title"),
            _ => window.label("side-panel-host"),
        };
        assert_eq!(title.as_deref(), Some(shown), "{index}");
        let login = stored(&mut window, "atlas").login;
        assert!(matches!(login, HostLogin::Own(login) if login.user == "carol"));
        if shown == "New host" {
            window.press("escape");
        }
    }
}

#[gpui_kit::test]
async fn renames_merges_and_dissolves_groups(cx: &mut TestAppContext) {
    let key = key("groups");
    let mut hosts = vec![
        host("atlas", Some("Homelab"), &key),
        host("birch", Some("Homelab"), &key),
        host("mosel", Some("Studio"), &key),
        host("trashed", Some("Homelab"), &key),
    ];
    hosts[3].deleted_at = Some(SystemTime::now());
    let mut window = Window::open_with(hosts, cx).await;
    choose_for_group(&mut window, "Homelab", 0);
    assert_eq!(window.form_dialog().unwrap(), "Rename “Homelab”");
    fill_form_dialog(&mut window, " ");
    assert_eq!(window.problem().unwrap(), "The group needs a name.");
    fill_form_dialog(&mut window, "Lab");
    assert_eq!(headings(&mut window), ["Lab", "Studio"]);
    // It would bring the old name back.
    let group = stored(&mut window, "trashed").group;
    assert_eq!(group.as_deref(), Some("Lab"));

    for (answer, expected) in [
        ("answer-no", ["Lab", "Studio"].as_slice()),
        ("answer-yes", &["Studio"]),
    ] {
        choose_for_group(&mut window, "Lab", 0);
        fill_form_dialog(&mut window, "Studio");
        assert_eq!(window.dialogs(), ["Merge “Lab” into “Studio”?"]);
        window.click(answer);
        assert_eq!(headings(&mut window), expected);
    }
    assert_eq!(names(&mut window), ["atlas", "birch", "mosel"]);

    choose_for_group(&mut window, "Studio", 1);
    assert_eq!(headings(&mut window), ["No group"]);
    assert_eq!(names(&mut window), ["atlas", "birch", "mosel"]);

    // An existing Group can be chosen in the form, and a new one typed.
    select(&mut window, "atlas");
    window.click("edit-host");
    assert!(!window.is_there("choose-group"));
    fill(&mut window, "host-group", "Fresh");
    window.press("enter");
    select(&mut window, "birch");
    window.click("edit-host");
    choose(&mut window, "choose-group", 0);
    window.click("save-host");
    assert_eq!(headings(&mut window), ["Fresh", "No group"]);
    assert_eq!(names(&mut window), ["atlas", "birch", "mosel"]);
}

#[gpui_kit::test]
async fn finds_new_hosts_in_the_palette_but_no_deleted_ones(cx: &mut TestAppContext) {
    let mut window = Window::open_with(vec![host("atlas", None, &key("palette"))], cx).await;
    window.click("new-host");
    fill(&mut window, "host-address", "harbor.example.com");
    fill(&mut window, "host-user", "alice");
    window.press("enter");
    window.click("new-session");
    assert_eq!(window.palette().unwrap(), ["atlas", "harbor.example.com"]);
    window.press("escape");
    select(&mut window, "atlas");
    window.click("delete-host");
    let notice = "Moved to trash: “atlas”";
    assert_eq!(window.label("deleted-notice").unwrap(), notice);
    assert!(window.is_there("no-host-selected"));
    assert!(stored(&mut window, "atlas").deleted_at.is_some());
    window.click("new-session");
    assert_eq!(window.palette().unwrap(), ["harbor.example.com"]);
    window.press("escape");
    window.click("dismiss-deleted-notice");
    assert!(!window.is_there("deleted-notice"));
}

/// Nothing else tells about it, because there was no question.
#[gpui_kit::test]
async fn tells_about_a_deleted_host_in_a_scrolled_list(cx: &mut TestAppContext) {
    let key = key("scrolled");
    let hosts = (10..70).map(|number| host(&format!("host {number}"), None, &key));
    let hosts: Vec<_> = hosts.collect();
    for view in ["show-cards", "show-list"] {
        let mut window = Window::open_with(hosts.clone(), cx).await;
        window.resize(880., 540.);
        window.click(view);
        let last = names(&mut window).pop().unwrap();
        let id = host_element_id(stored(&mut window, &last).id);
        let is_visible = |window: &mut Window| {
            window.draw();
            window.update(|window, _| window.find(id.clone()).visible())
        };
        assert!(!is_visible(&mut window));
        window.draw();
        window.update(|window, cx| {
            let down = ScrollDelta::Pixels(point(px(0.), px(-100_000.)));
            window.scroll("all-hosts", down, cx);
        });
        assert!(is_visible(&mut window));
        select(&mut window, &last);
        window.click("delete-host");
        window.draw();
        window.update(|window, _| {
            let notice = window.find("deleted-notice");
            assert!(notice.visible() && notice.bounds().bottom() <= px(540.));
        });
        window.close();
        cx.update(|cx| cx.clear_key_bindings());
    }
}

#[gpui_kit::test]
async fn forgets_a_deleted_host_with_the_next_change(cx: &mut TestAppContext) {
    let key = key("forgets");
    let hosts = ["atlas", "birch", "cedar", "delta", "elder"];
    let hosts = hosts.map(|name| host(name, Some("Homelab"), &key));
    let mut window = Window::open_with(hosts.to_vec(), cx).await;
    let next: [(&str, Step); 4] = [
        ("atlas", |window| {
            select(window, "elder");
            window.click("edit-host");
            fill(window, "host-port", "2222");
            window.press("enter");
        }),
        ("birch", |window| {
            window.click("new-host");
            fill(window, "host-address", "192.0.2.7");
            fill(window, "host-user", "alice");
            window.press("enter");
        }),
        ("cedar", |window| {
            choose_for_group(window, "Homelab", 0);
            fill_form_dialog(window, "Lab");
        }),
        ("delta", |window| {
            window.click_area("Snippets");
            window.toggle_palette();
            window.choose("hosts");
        }),
    ];
    for (name, change) in next {
        select(&mut window, name);
        window.click("delete-host");
        // Looking at another Host changes nothing.
        select(&mut window, "elder");
        let notice = format!("Moved to trash: “{name}”");
        assert_eq!(window.label("deleted-notice"), Some(notice));
        change(&mut window);
        assert_eq!(window.shown_area(), "Hosts");
        assert!(!window.is_there("deleted-notice"), "{name}");
    }
}

#[gpui_kit::test]
async fn goes_on_with_the_session_of_a_deleted_host(cx: &mut TestAppContext) {
    let (listener, port) = silent_host();
    let mut atlas = host("atlas", None, &key("deleted"));
    atlas.address = "127.0.0.1".to_owned();
    atlas.port = port;
    let mut window = Window::open(atlas, cx).await;
    let _connection = accept(&listener);
    window.click_tab(0);
    select(&mut window, "atlas");
    window.click("delete-host");
    assert_eq!(names(&mut window), [""; 0]);
    window.click_tab(1);
    assert_eq!(window.state(), SessionState::Connecting);
    assert_eq!(window.titles(), ["Vault", "atlas"]);
    assert_eq!(window.label("session-title").unwrap(), "alice@127.0.0.1");
    assert_eq!(window.label("side-panel-host").unwrap(), "atlas");
}

#[gpui_kit::test]
async fn connects_to_the_new_address_only_the_next_time(cx: &mut TestAppContext) {
    let (old, old_port) = silent_host();
    let (new, new_port) = silent_host();
    let mut atlas = host("atlas", None, &key("moved"));
    atlas.address = "127.0.0.1".to_owned();
    atlas.port = old_port;
    let mut window = Window::open(atlas, cx).await;
    let connection = accept(&old);
    window.click_tab(0);
    select(&mut window, "atlas");
    window.click("edit-host");
    fill(&mut window, "host-port", &new_port.to_string());
    window.press("enter");
    window.click_tab(1);
    assert_eq!(window.state(), SessionState::Connecting);
    let details = window.label("host-details").unwrap();
    assert!(details.contains(&format!("Port: {old_port}")), "{details}");

    drop(connection);
    window.wait_for_end(EndReason::Unreachable);
    window.click("reconnect");
    accept(&new);
    let details = window.label("host-details").unwrap();
    assert!(details.contains(&format!("Port: {new_port}")), "{details}");
}

/// Sets or takes back when the key was deleted.
fn trash_key(window: &mut Window, id: KeyId, deleted_at: Option<SystemTime>) {
    window.vault(|vault, cx| {
        let change = move |contents: &mut Contents| {
            let mut keys = contents.keys.iter_mut();
            keys.find(|key| key.id == id).unwrap().deleted_at = deleted_at;
        };
        vault.change(change, cx).detach();
    });
    window.advance_clock(Duration::ZERO);
}

#[gpui_kit::test]
async fn tells_why_it_cannot_connect_without_a_key(cx: &mut TestAppContext) {
    let (listener, port) = silent_host();
    let key = key("no-key");
    let mut atlas = host("atlas", None, &key);
    atlas.address = "127.0.0.1".to_owned();
    atlas.port = port;
    let mut keyless = host("keyless", None, &key);
    keyless.login = HostLogin::Own(Login {
        user: "alice".to_owned(),
        key: None,
        password: None,
    });
    let mut window = Window::open_with(vec![atlas, keyless], cx).await;
    trash_key(&mut window, key.id, Some(SystemTime::now()));
    window.click("toggle-side-panel");
    let connect: [fn(&mut Window, &str); 2] = [
        |window, name| {
            let id = host_element_id(stored(window, name).id);
            window.draw();
            window.update(|window, cx| window.double_click(id, cx));
        },
        |window, name| {
            window.click_area("Snippets");
            window.toggle_palette();
            window.choose(name);
        },
    ];
    let in_trash = "The key of this host is in the trash.";
    for connect in connect {
        for (name, reason) in [
            ("atlas", in_trash),
            ("keyless", "This host has no key to log in with."),
        ] {
            connect(&mut window, name);
            assert_eq!(window.titles(), ["Vault"]);
            assert_eq!(window.label("side-panel-host").unwrap(), name);
            assert_eq!(window.label("connect-obstacle").unwrap(), reason);
            assert!(is_disabled(&mut window, "connect"));
        }
    }

    // The same goes for a tab that is there already.
    trash_key(&mut window, key.id, None);
    select(&mut window, "atlas");
    window.click("connect");
    window.look_at_shown();
    let connection = accept(&listener);
    trash_key(&mut window, key.id, Some(SystemTime::now()));
    assert!(is_disabled(&mut window, "open-another-session"));
    drop(connection);
    window.wait_for_end(EndReason::Unreachable);
    let notice = window.label("session-notice").unwrap();
    assert!(notice.ends_with(in_trash), "{notice}");
    assert!(is_disabled(&mut window, "reconnect") && is_disabled(&mut window, "connect"));
    trash_key(&mut window, key.id, None);
    window.click("reconnect");
    accept(&listener);
}

/// The user locks before the Vault has given the private key away.
#[gpui_kit::test]
async fn ends_a_session_that_waits_for_its_key_when_it_locks(cx: &mut TestAppContext) {
    let (listener, port) = silent_host();
    listener.set_nonblocking(true).unwrap();
    let mut atlas = host("atlas", None, &key("waits"));
    atlas.address = "127.0.0.1".to_owned();
    atlas.port = port;
    let mut window = Window::open_with(vec![atlas.clone()], cx).await;
    window.connect_and_lock(&atlas);
    window.look_at(1);
    assert_eq!(window.state(), SessionState::Ended(EndReason::ClosedByUser));
    window.watch(Duration::from_millis(200));
    assert!(listener.accept().is_err());
    window.unlock();
    let notice = "You closed the session.";
    assert_eq!(window.label("session-notice").unwrap(), notice);
}

#[cfg(unix)]
#[gpui_kit::test]
async fn connects_although_the_last_use_cannot_be_saved(cx: &mut TestAppContext) {
    use std::{fs, os::unix::fs::PermissionsExt};
    let (listener, port) = silent_host();
    let mut atlas = host("atlas", None, &key("read-only"));
    atlas.address = "127.0.0.1".to_owned();
    atlas.port = port;
    let dir = data_dir_with_hosts(vec![atlas.clone()]);
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o500)).unwrap();
    window.sessions(|sessions, window, cx| sessions.connect(&atlas, window, cx));
    accept(&listener);
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(window.last_used(), [None]);
    // The user has changed nothing.
    assert!(!window.is_there("unsaved-notice"));
}

#[gpui_kit::test]
async fn tells_when_the_key_in_the_vault_cannot_be_used(cx: &mut TestAppContext) {
    let atlas = host("atlas", None, &key("unusable"));
    let dir = data_dir_with_hosts(vec![atlas.clone()]);
    let password = Password::new(PASSWORD).unwrap();
    let mut vault = Vault::unlock(dir.path(), &password).unwrap();
    let sealed = vault.seal(&SecretText::new("not a key".to_owned()));
    vault
        .change(|contents| contents.keys[0].private_key = sealed)
        .unwrap();
    drop(vault);
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    window.sessions(|sessions, window, cx| sessions.connect(&atlas, window, cx));
    let notice = "The key of this host cannot be read from the vault.";
    assert_eq!(window.label("session-notice").unwrap(), notice);
    assert_eq!(window.tabs()[1].1.as_deref(), Some("Ended"));
}

/// A debug build takes about 0.2 s for each step. The limit leaves room for a busy
/// machine.
#[gpui_kit::test]
async fn stays_usable_with_a_hundred_hosts(cx: &mut TestAppContext) {
    let key = key("hundred");
    let hosts = (0..100).map(|number| {
        let group = format!("Group {}", number % 7);
        let key = key.named(&format!("key {number}"));
        host(&format!("host {number}"), Some(&group), &key)
    });
    let mut window = Window::open_with(hosts.collect(), cx).await;
    window.resize(1280., 6000.);
    select(&mut window, "host 42");
    window.click("edit-host");
    fill(&mut window, "host-name", "renamed");
    let steps: [(&str, Step); 5] = [
        ("saving", |window| window.press("enter")),
        ("the list", |window| window.click("show-list")),
        ("moving on", |window| window.press("down")),
        ("the palette", |window| window.toggle_palette()),
        ("searching", |window| window.input("n")),
    ];
    for (what, step) in steps {
        let started = Instant::now();
        step(&mut window);
        window.draw();
        let elapsed = started.elapsed();
        assert!(elapsed < Duration::from_secs(5), "{what} takes {elapsed:?}");
    }
    window.input("amed");
    assert_eq!(window.palette().unwrap(), ["renamed"]);
}
