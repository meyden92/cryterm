//! What the side panel shows of the past of a Host or a key.

mod support;

use std::time::{Duration, SystemTime};

use cryterm_ssh::load_private_key;
use cryterm_vault::{
    Backspace, Contents, CursorShape, CursorStyle, Device, DeviceKeys, FontSize, HostLogin,
    Identity, IdentityId, KdfCost, KnownHost, Login, OwnTerminalSettings, Password, SecretText,
    TerminalFont, Theme, Vault,
};
use gpui_kit::{
    Role, TestAppContext, px,
    test::{ElementSnapshot, TestWindowExt},
};
use support::{
    generate_key, network,
    session::{PASSWORD, Window},
    vault_host::{self, VaultHost, VaultKey},
};
use tempfile::TempDir;

/// Every test uses a name of its own.
fn host(test: &str) -> VaultHost {
    let key = VaultKey::generate(&format!("history-{test}")).named("work laptop");
    VaultHost::new("192.0.2.10", 2222, "alice", key).named("atlas")
}

async fn change(window: &mut Window<'_>, change: impl FnOnce(&mut Contents) + Send + 'static) {
    let change = window.vault(|vault, cx| vault.change(change, cx));
    change.await.unwrap();
}

/// Selects the only Host or key of the Area that is shown.
fn select(window: &mut Window) {
    let row = window.elements(Role::ListBoxOption).remove(0);
    let id = row.path().last().unwrap().clone();
    window.update(|window, cx| window.click(id, cx));
}

/// Opens the window with this Host selected.
async fn open(host: VaultHost, cx: &mut TestAppContext) -> Window<'_> {
    let mut window = Window::open_with(vec![host], cx).await;
    select(&mut window);
    window
}

fn rows(window: &mut Window) -> Vec<ElementSnapshot> {
    window.elements(Role::ListItem)
}

/// What the rows say, without the time.
fn past(window: &mut Window) -> Vec<String> {
    let rows = rows(window).into_iter();
    let label = |row: ElementSnapshot| row.label().unwrap().replace(", Just now", "");
    rows.map(label).collect()
}

fn bring_back(window: &mut Window, row: usize) {
    let row = rows(window)[row].path().last().unwrap().clone();
    window.update(|window, cx| window.within(row).click("bring-back", cx));
    window.settle();
}

/// What the buttons in the rows are called.
fn ways_back(window: &mut Window) -> Vec<String> {
    let buttons = window.elements(Role::Button).into_iter();
    let names = buttons.filter_map(|button| button.label().map(str::to_owned));
    names
        .filter(|name| name.starts_with("Bring back"))
        .collect()
}

fn is_focused(window: &mut Window, id: &'static str) -> bool {
    window.draw();
    window.update(|window, _| window.find(id).focused()) == Some(true)
}

#[gpui_kit::test]
async fn brings_back_one_detail_of_a_host(cx: &mut TestAppContext) {
    let mut window = open(host("bring-back"), cx).await;
    assert!(!window.is_there("history") && !window.is_there("history-heading"));

    change(&mut window, |contents| {
        contents.hosts[0].address = "192.0.2.11".to_owned();
    })
    .await;
    change(&mut window, |contents| {
        contents.hosts[0].address = "192.0.2.12".to_owned();
        contents.hosts[0].port = 22;
    })
    .await;
    assert_eq!(window.label("history-heading").as_deref(), Some("History"));
    let labels: Vec<_> = rows(&mut window)
        .iter()
        .map(|row| row.label().unwrap().to_owned())
        .collect();
    let expected = [
        "Port: 2222, Just now",
        "Address: 192.0.2.11, Just now",
        "Address: 192.0.2.10, Just now",
    ];
    assert_eq!(labels, expected);
    assert!(!window.is_there("show-all-changes"));

    bring_back(&mut window, 2);
    let details = window.label("host-details").unwrap();
    assert!(
        details.starts_with("Address: 192.0.2.10\nPort: 22\n"),
        "{details}"
    );
    let card = window.elements(Role::ListBoxOption).remove(0);
    let texts = window.elements(Role::Label);
    let of_card = |text: &ElementSnapshot| text.path().starts_with(card.path());
    let mut texts = texts.iter().filter(|text| of_card(text));
    assert!(texts.any(|text| text.label() == Some("alice@192.0.2.10")));
    let expected = ["Address: 192.0.2.12", "Port: 2222", "Address: 192.0.2.11"];
    assert_eq!(past(&mut window), expected);
    window.click("show-all-changes");
    assert_eq!(past(&mut window)[..3], expected);
    assert_eq!(past(&mut window)[3..], ["Address: 192.0.2.10"]);
    assert!(!window.is_there("show-all-changes"));
}

#[gpui_kit::test]
async fn works_with_the_keyboard_alone(cx: &mut TestAppContext) {
    let mut window = open(host("keyboard"), cx).await;
    for port in 1..=4 {
        change(&mut window, move |contents| contents.hosts[0].port = port).await;
    }
    window.focus("show-all-changes");
    window.press("enter");
    assert_eq!(rows(&mut window).len(), 4);
    assert!(is_focused(&mut window, "history"));

    // The row moves when another one appears above it.
    window.press("tab");
    window.press("tab");
    window.press("enter");
    window.settle();
    assert_eq!(
        past(&mut window),
        ["Port: 4", "Port: 3", "Port: 2", "Port: 1", "Port: 2222"]
    );
    let details = window.label("host-details").unwrap();
    assert!(details.contains("Port: 2\n"), "{details}");
    assert!(is_focused(&mut window, "history"));
    window.press("tab");
    window.press("enter");
    window.settle();
    let details = window.label("host-details").unwrap();
    assert!(details.contains("Port: 4\n"), "{details}");
}

#[gpui_kit::test]
async fn puts_every_detail_into_words(cx: &mut TestAppContext) {
    let mut window = open(host("words"), cx).await;
    // Enough for all rows.
    window.resize(1280., 1600.);
    let crew = IdentityId::random();
    let identity = Identity {
        id: crew,
        name: "crew".to_owned(),
        login: Login {
            user: "bob".to_owned(),
            key: None,
            password: None,
        },
        deleted_at: None,
    };
    change(&mut window, move |contents| {
        contents.identities.push(identity);
        let (host, key) = (&mut contents.hosts[0], contents.keys[0].id);
        host.name = "harbor".to_owned();
        host.login = HostLogin::Identity(crew);
        host.forwarded_keys = vec![key];
        host.group = Some("Homelab".to_owned());
        host.tags = vec!["blue".to_owned(), "old".to_owned()];
        host.notes = "first line\nsecond line".to_owned();
        host.jump_host = Some(host.id);
    })
    .await;
    window.click("show-all-changes");
    let nothing = [
        "Jump host: None",
        "Notes: None",
        "Tags: None",
        "Group: None",
        "Forwarded keys: None",
        "Login: alice, key work laptop",
        "Name: atlas",
    ];
    assert_eq!(past(&mut window), nothing);
    change(&mut window, |contents| {
        let host = &mut contents.hosts[0];
        host.login = HostLogin::Own(Login {
            user: "carol".to_owned(),
            key: None,
            password: None,
        });
        host.forwarded_keys.clear();
        host.group = None;
        host.tags.clear();
        host.notes.clear();
        host.jump_host = None;
    })
    .await;
    let something = [
        "Jump host: harbor",
        "Notes: first line second line",
        "Tags: blue, old",
        "Group: Homelab",
        "Forwarded keys: work laptop",
        "Login: Identity crew",
    ];
    assert_eq!(past(&mut window)[..6], something);
    let set_deleted = |deleted_at| {
        move |contents: &mut Contents| {
            contents.identities[0].deleted_at = deleted_at;
            contents.keys[0].deleted_at = deleted_at;
        }
    };
    change(&mut window, set_deleted(Some(SystemTime::now()))).await;
    let in_trash = past(&mut window);
    assert_eq!(in_trash[4], "Forwarded keys: work laptop (in the trash)");
    assert_eq!(in_trash[5], "Login: Identity crew (in the trash)");
    change(&mut window, set_deleted(None)).await;

    // All that is gone for good now.
    let gone = "Its key was deleted for good.";
    change(&mut window, move |contents| {
        contents.purge_identity(crew);
        contents.purge_key(contents.keys[0].id);
    })
    .await;
    let past = past(&mut window);
    assert_eq!(past[4], format!("Forwarded keys: deleted key, {gone}"));
    let identity = "Login: Deleted identity, Its identity was deleted for good.";
    assert_eq!(past[5], identity);
    assert_eq!(past[11], format!("Login: alice, deleted key, {gone}"));

    let last = rows(&mut window)[11].path().last().unwrap().clone();
    let row = last.clone();
    window.update(|window, cx| {
        let mut row = window.within(row);
        assert_eq!(row.find("bring-back").disabled(), Some(true));
        row.hover("bring-back", cx);
    });
    window.wait_until("the tooltip shows the reason", |window| {
        window.label("obstacle").as_deref() == Some(gone)
    });
    let before = window.vault(|vault, _| vault.contents().unwrap().clone());
    window.update(|window, cx| window.within(last).click("bring-back", cx));
    window.settle();
    assert!(window.vault(|vault, _| *vault.contents().unwrap() == before));
}

#[gpui_kit::test]
async fn puts_the_terminal_settings_of_a_host_into_words(cx: &mut TestAppContext) {
    let mut window = open(host("terminal"), cx).await;
    window.resize(1280., 1600.);
    change(&mut window, |contents| {
        contents.hosts[0].is_production = true;
        contents.hosts[0].terminal = OwnTerminalSettings {
            theme: Some(Theme::SolarizedLight),
            font: Some(TerminalFont::Installed("invented font".to_owned())),
            font_size: FontSize::new(17),
            cursor: Some(CursorStyle {
                shape: CursorShape::Bar,
                blinks: true,
            }),
            backspace: Some(Backspace::ControlH),
        };
    })
    .await;
    window.click("show-all-changes");
    let before = [
        "Backspace: Same as in settings",
        "Cursor: Same as in settings",
        "Font size: Same as in settings",
        "Font: Same as in settings",
        "Theme: Same as in settings",
        "Production host: No",
    ];
    assert_eq!(past(&mut window), before);
    change(&mut window, |contents| {
        contents.hosts[0].is_production = false;
        contents.hosts[0].terminal = OwnTerminalSettings::default();
    })
    .await;
    let own = [
        "Backspace: Control-H (^H)",
        "Cursor: Bar, blinking",
        "Font size: 17 px",
        "Font: invented font",
        "Theme: Solarized Light",
        "Production host: Yes",
    ];
    assert_eq!(past(&mut window)[..6], own);

    bring_back(&mut window, 4);
    let theme = window.vault(|vault, _| vault.contents().unwrap().hosts[0].terminal.theme);
    assert!(theme == Some(Theme::SolarizedLight));
}

#[gpui_kit::test]
async fn tells_of_the_trash_without_a_way_back(cx: &mut TestAppContext) {
    let mut window = open(host("trash"), cx).await;
    change(&mut window, |contents| {
        contents.hosts[0].deleted_at = Some(SystemTime::now());
        let HostLogin::Own(login) = &mut contents.hosts[0].login else {
            panic!("has no login of its own");
        };
        login.user.clear();
    })
    .await;
    change(&mut window, |contents| {
        contents.hosts[0].deleted_at = None;
        contents.hosts[0].login = HostLogin::Own(Login {
            user: "bob".to_owned(),
            key: None,
            password: None,
        });
    })
    .await;
    select(&mut window);
    window.click("show-all-changes");
    let expected = [
        "Restored from the trash",
        "Login: No user, key work laptop",
        "Moved to the trash",
        "Login: alice, key work laptop",
    ];
    assert_eq!(past(&mut window), expected);
    let expected = [
        "Bring back Login: No user, key work laptop",
        "Bring back Login: alice, key work laptop",
    ];
    assert_eq!(ways_back(&mut window), expected);
}

const PAST_PASSWORD: &str = "invented-past-password";
const OTHER_PASSWORD: &str = "invented-other-password";

/// A Host whose password has changed once.
fn data_dir_with_passwords() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let password = Password::new(PASSWORD).unwrap();
    let (mut vault, _) = Vault::create(dir.path(), &password, KdfCost::MINIMUM).unwrap();
    let add = vault_host::add(vec![host("password")], |text| vault.seal(text));
    vault.change(add).unwrap();
    for password in [PAST_PASSWORD, OTHER_PASSWORD] {
        let sealed = vault.seal(&SecretText::new(password.to_owned()));
        let set = |contents: &mut Contents| {
            let HostLogin::Own(login) = &mut contents.hosts[0].login else {
                panic!("has no login of its own");
            };
            login.password = Some(sealed);
        };
        vault.change(set).unwrap();
    }
    dir
}

#[gpui_kit::test]
async fn never_shows_a_password(cx: &mut TestAppContext) {
    let dir = data_dir_with_passwords();
    let mut window = Window::start(dir.path(), cx).await;
    window.connect_screen_reader();
    window.unlock();
    select(&mut window);
    assert_eq!(past(&mut window), ["Password changed", "Password changed"]);
    let names = [
        "Bring back the former password",
        "Bring back Password: None",
    ];
    assert_eq!(ways_back(&mut window), names);
    change(&mut window, |contents| {
        let HostLogin::Own(login) = &mut contents.hosts[0].login else {
            panic!("has no login of its own");
        };
        login.user = "bob".to_owned();
    })
    .await;
    let expected = [
        "Login: alice, key work laptop, with a password",
        "Password changed",
        "Password changed",
    ];
    assert_eq!(past(&mut window), expected);
    let tree = window.accessibility_tree();
    assert!(tree.contains("Password changed"));
    for password in [PAST_PASSWORD, OTHER_PASSWORD] {
        assert!(!tree.contains(password));
    }

    window.press_lock();
    window.assert_only_the_lock_screen_is_there();
    let tree = window.accessibility_tree();
    assert!(!tree.contains("Password changed") && !tree.contains("work laptop"));
}

#[gpui_kit::test]
async fn names_the_device_and_the_exact_time(cx: &mut TestAppContext) {
    let mut window = open(host("device"), cx).await;
    change(&mut window, |contents| contents.hosts[0].port = 22).await;
    change(&mut window, |contents| {
        let keys = DeviceKeys::random();
        contents.devices.push(Device {
            id: keys.id,
            name: "studio".to_owned(),
            public_key: keys.private_key.public_key(),
            added_at: SystemTime::UNIX_EPOCH,
            pushes: 0,
            removed: None,
        });
        contents.history[0].device = Some(keys.id);
        // 2026-12-23, 14:05 UTC
        contents.history[0].at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_798_034_700);
    })
    .await;
    let row = rows(&mut window).remove(0);
    let label = row.label().unwrap();
    assert!(
        label.starts_with("Port: 2222, ") && label.ends_with(", studio"),
        "{label}"
    );
    let row = row.path().last().unwrap().clone();
    window.update(|window, cx| window.within(row).hover("time", cx));
    window.wait_until("the tooltip shows the exact time", |window| {
        window.label("exact-time").as_deref() == Some("2026-12-23, 14:05 UTC")
    });
}

#[gpui_kit::test]
async fn leaves_the_side_panel_usable(cx: &mut TestAppContext) {
    let mut window = open(host("long"), cx).await;
    window.resize(880., 540.);
    for number in 0..=20 {
        let notes = format!("note {number}\n{}", "a long line of notes ".repeat(200));
        change(&mut window, |contents| contents.hosts[0].notes = notes).await;
    }
    window.focus("show-all-changes");
    window.press("enter");
    assert_eq!(rows(&mut window).len(), 20);
    window.draw();
    window.update(|window, _| {
        for button in ["connect", "edit-host", "delete-host"] {
            let button = window.find(button);
            assert!(button.visible() && button.bounds().bottom() <= px(540.));
        }
    });

    // The last row comes into view with the keyboard.
    assert!(!rows(&mut window)[19].visible());
    for _ in 0..20 {
        window.press("tab");
    }
    let last = rows(&mut window).remove(19);
    assert!(last.visible() && last.bounds().bottom() <= px(540.));
    window.press("enter");
    window.settle();
    let notes = window.vault(|vault, _| vault.contents().unwrap().hosts[0].notes.clone());
    assert!(notes.starts_with("note 0\n"), "{}", &notes[..10]);
}

/// A Host with a trusted key and a long past.
#[gpui_kit::test]
async fn reaches_everything_in_the_smallest_window(cx: &mut TestAppContext) {
    let mut window = open(host("everything"), cx).await;
    window.resize(880., 540.);
    let host_key = load_private_key(&generate_key("history-host-key", "")).unwrap();
    let known = KnownHost {
        address: "192.0.2.10".to_owned(),
        port: 2222,
        jump_host: None,
        keys: vec![host_key.public_key().to_openssh().unwrap()],
    };
    change(&mut window, |contents| contents.known_hosts.push(known)).await;
    for port in 1..=4 {
        change(&mut window, move |contents| contents.hosts[0].port = port).await;
    }
    change(&mut window, |contents| contents.hosts[0].port = 2222).await;
    let fits = |window: &mut Window, id: &'static str| {
        window.draw();
        window.update(|window, _| {
            let element = window.find(id);
            element.visible() && element.bounds().bottom() <= px(540.)
        })
    };
    for id in ["known-host-keys", "connect"] {
        assert!(fits(&mut window, id), "{id}");
    }
    for id in ["forget-host-key", "show-all-changes"] {
        window.focus(id);
        // The keyboard brings it into view.
        window.press("shift-tab");
        window.press("tab");
        assert!(is_focused(&mut window, id) && fits(&mut window, id), "{id}");
    }
}

#[gpui_kit::test]
async fn begins_at_the_top_of_every_host(cx: &mut TestAppContext) {
    let harbor = host("harbor").named("harbor");
    let mut window = Window::open_with(vec![host("top"), harbor], cx).await;
    window.resize(880., 540.);
    for port in 1..=6 {
        change(&mut window, move |contents| {
            for host in &mut contents.hosts {
                host.port = port;
            }
        })
        .await;
    }
    select(&mut window);
    let top = |window: &mut Window| {
        window.draw();
        window.update(|window, _| window.find("host-details").bounds().top())
    };
    let first = top(&mut window);
    // Goes down to the last row by keyboard, which scrolls.
    window.focus("show-all-changes");
    window.press("enter");
    for _ in 0..6 {
        window.press("tab");
    }
    assert!(top(&mut window) < first, "scrolls");
    let row = window.elements(Role::ListBoxOption).remove(1);
    let id = row.path().last().unwrap().clone();
    window.update(|window, cx| window.click(id, cx));
    assert_eq!(top(&mut window), first);
}

#[gpui_kit::test]
async fn shows_the_past_of_a_key(cx: &mut TestAppContext) {
    let mut window = Window::open_with(vec![host("key")], cx).await;
    window.click_area("Keys");
    select(&mut window);
    assert!(!window.is_there("history"));
    change(&mut window, |contents| {
        contents.keys[0].name = "old laptop".to_owned();
    })
    .await;
    assert_eq!(past(&mut window), ["Name: work laptop"]);
    bring_back(&mut window, 0);
    assert_eq!(
        window.label("side-panel-key").as_deref(),
        Some("work laptop")
    );
    assert_eq!(past(&mut window), ["Name: old laptop", "Name: work laptop"]);
}

#[gpui_kit::test]
async fn shows_the_past_of_an_identity(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click_area("Keys");
    let login = |user: &str| Login {
        user: user.to_owned(),
        key: None,
        password: None,
    };
    let crew = Identity {
        id: IdentityId::random(),
        name: "crew".to_owned(),
        login: login("alice"),
        deleted_at: None,
    };
    change(&mut window, |contents| contents.identities.push(crew)).await;
    select(&mut window);
    assert!(!window.is_there("history"));
    let other = login("bob");
    change(&mut window, |contents| contents.identities[0].login = other).await;
    assert_eq!(past(&mut window), ["Login: alice, no key"]);
    bring_back(&mut window, 0);
    let details = window.label("identity-details").unwrap();
    assert!(details.starts_with("User: alice\n"), "{details}");
    let expected = ["Login: bob, no key", "Login: alice, no key"];
    assert_eq!(past(&mut window), expected);
}

#[gpui_kit::test]
async fn leaves_the_keyboard_to_the_terminal(cx: &mut TestAppContext) {
    let (_listener, port) = network::silent_host();
    let mut host = host("terminal");
    host.address = "127.0.0.1".to_owned();
    host.port = port;
    let mut window = open(host, cx).await;
    change(&mut window, |contents| {
        contents.hosts[0].name = "harbor".to_owned()
    })
    .await;
    assert!(window.is_there("history"));
    window.click("connect");
    assert_eq!(window.terminal_focused(), Some(true));
    change(&mut window, |contents| {
        contents.hosts[0].name = "quarry".to_owned()
    })
    .await;
    assert_eq!(window.terminal_focused(), Some(true));
    // The panel of a Session shows the Host as it was then.
    assert!(!window.is_there("history"));
}
