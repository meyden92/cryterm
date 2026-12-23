//! The filter above the Hosts.

mod support;

use std::time::{Duration, Instant};

use cryterm_app::host_element_id;
use cryterm_vault::{Contents, HostLogin, Identity, IdentityId, Login};
use gpui_kit::{Role, TestAppContext, px, test::TestWindowExt};
use support::{
    network::silent_host,
    session::Window,
    vault_host::{VaultHost, VaultKey},
};

/// Every test uses a name of its own.
fn key(test: &str) -> VaultKey {
    VaultKey::generate(&format!("filter-{test}"))
}

/// A Host that nobody connects to.
fn host(name: &str, key: &VaultKey) -> VaultHost {
    VaultHost::new("192.0.2.10", 22, "alice", key.clone()).named(name)
}

fn hosts<const N: usize>(names: [&str; N], key: &VaultKey) -> Vec<VaultHost> {
    names.map(|name| host(name, key)).to_vec()
}

/// The names of the Hosts in the order in which they are shown.
fn names(window: &mut Window) -> Vec<String> {
    let mut cards = window.elements(Role::ListBoxOption);
    cards.retain(|card| card.path().contains(&"hosts".into()));
    let cards = cards.into_iter();
    cards.map(|card| card.label().unwrap().to_owned()).collect()
}

fn groups(window: &mut Window) -> Vec<String> {
    let mut headings = window.elements(Role::Heading);
    headings.retain(|heading| heading.path().contains(&"hosts".into()));
    let headings = headings.into_iter();
    let names = headings.map(|heading| heading.label().unwrap().to_owned());
    names.collect()
}

fn focused_host(window: &mut Window) -> Option<String> {
    let mut cards = window.elements(Role::ListBoxOption).into_iter();
    let card = cards.find(|card| card.focused() == Some(true))?;
    Some(card.label().unwrap().to_owned())
}

fn has_focus(window: &mut Window) -> bool {
    window.draw();
    window.update(|window, _| window.find("filter").focused()) == Some(true)
}

/// What stands in the field.
fn filter(window: &mut Window) -> String {
    window.draw();
    window.update(|window, _| window.find("filter").value().unwrap_or_default().to_owned())
}

/// Replaces the text in the field.
fn filter_by(window: &mut Window, text: &str) {
    window.click("filter");
    let is_mac = cfg!(target_os = "macos");
    window.press(if is_mac { "cmd-a" } else { "ctrl-a" });
    window.press("backspace");
    window.input(text);
}

#[gpui_kit::test]
async fn finds_hosts_by_everything_that_is_known_about_them(cx: &mut TestAppContext) {
    let key = key("details");
    let mut atlas = host("atlas", &key);
    atlas.address = "db1.example.com".to_owned();
    atlas.group = Some("Homelab".to_owned());
    atlas.tags = vec!["postgres".to_owned(), "Prod".to_owned()];
    let mut harbor = host("harbor", &key).with_user("root");
    harbor.group = Some("Studio".to_owned());
    harbor.notes = "Stands in München.\nRestart it on Mondays.".to_owned();
    let mut quarry = host("quarry", &key);
    let identity = IdentityId::random();
    quarry.login = HostLogin::Identity(identity);
    let mut window = Window::open_with(vec![atlas, harbor, quarry], cx).await;
    let login = Login {
        user: "deployer".to_owned(),
        key: Some(key.id),
        password: None,
    };
    let identity = Identity {
        id: identity,
        name: "work".to_owned(),
        login,
        deleted_at: None,
    };
    window.vault(|vault, cx| {
        let change = |contents: &mut Contents| contents.identities.push(identity);
        vault.change(change, cx).detach();
    });
    window.advance_clock(Duration::ZERO);

    for (text, expected) in [
        ("atl", &["atlas"][..]),
        ("DB1.example", &["atlas"]),
        ("root", &["harbor"]),
        ("deployer", &["quarry"]),
        ("homelab", &["atlas"]),
        ("postgres", &["atlas"]),
        ("mondays", &["harbor"]),
        ("MÜNCHEN", &["harbor"]),
        ("münchen", &["harbor"]),
        // Each word in another detail, and in any order.
        ("  prod   atlas ", &["atlas"]),
        ("prod harbor", &[]),
        ("   ", &["atlas", "harbor", "quarry"]),
        ("ar", &["harbor", "quarry"]),
    ] {
        filter_by(&mut window, text);
        assert_eq!(names(&mut window), expected, "{text:?}");
    }
    window.click("show-list");
    assert_eq!(names(&mut window), ["harbor", "quarry"]);
    filter_by(&mut window, "studio");
    assert_eq!(groups(&mut window), ["Studio"]);
}

#[gpui_kit::test]
async fn leads_to_the_matches_by_keyboard(cx: &mut TestAppContext) {
    let key = key("keyboard");
    let (_listener, port) = silent_host();
    let mut all = hosts(["web 1", "db 1", "web 2", "db 2", "web 3"], &key);
    for host in &mut all {
        host.address = "127.0.0.1".to_owned();
        host.port = port;
    }
    let mut window = Window::open_with(all, cx).await;
    // Without a filter, Enter does not connect to just any Host.
    for text in ["", "  "] {
        filter_by(&mut window, text);
        window.press("enter");
        assert_eq!(window.shown_tab(), "Vault");
    }

    // Then Tab leads on to what lies between, such as the live Sessions.
    filter_by(&mut window, "");
    window.press("tab");
    assert_eq!(focused_host(&mut window), None);
    assert!(!has_focus(&mut window));

    for way_in in ["down", "tab"] {
        filter_by(&mut window, "web");
        window.press(way_in);
        assert_eq!(focused_host(&mut window).unwrap(), "web 1", "{way_in}");
    }
    for (key, name) in [("right", "web 2"), ("right", "web 3"), ("right", "web 3")] {
        window.press(key);
        assert_eq!(focused_host(&mut window).unwrap(), name);
    }

    // The selected Host is hidden, so the first match takes its place.
    filter_by(&mut window, "db");
    assert_eq!(window.label("side-panel-host").unwrap(), "web 3");
    window.press("down");
    assert_eq!(focused_host(&mut window).unwrap(), "db 1");

    window.click("filter");
    window.press("enter");
    assert_eq!(window.shown_tab(), "db 1");
    assert_eq!(window.terminal_focused(), Some(true));

    // It stays when another tab or Area is shown.
    window.click_tab(0);
    window.click_area("Snippets");
    window.click_area("Hosts");
    assert_eq!(names(&mut window), ["db 1", "db 2"]);

    window.click("filter");
    window.press("escape");
    assert_eq!(filter(&mut window), "");
    assert_eq!(names(&mut window).len(), 5);
    assert!(has_focus(&mut window));
    window.press("escape");
    assert_eq!(focused_host(&mut window).unwrap(), "db 1");
}

#[gpui_kit::test]
async fn tells_that_no_host_matches(cx: &mut TestAppContext) {
    let key = key("no-match");
    let mut window = Window::open_with(hosts(["atlas", "harbor"], &key), cx).await;
    filter_by(&mut window, " nothing like this ");
    assert_eq!(names(&mut window), [""; 0]);
    assert_eq!(window.label("no-match").unwrap(), "No host matches");
    window.draw();
    let hint = window.update(|window, _| {
        let element = window.find("no-match");
        element.description().map(str::to_owned)
    });
    assert_eq!(hint.unwrap(), "Filtered by “nothing like this”");
    window.press("enter");
    assert_eq!(window.shown_tab(), "Vault");

    // There is a way to the button without the mouse.
    window.focus("clear-filter");
    window.press("enter");
    assert_eq!(names(&mut window), ["atlas", "harbor"]);
    assert!(has_focus(&mut window) && !window.is_there("no-match"));

    filter_by(&mut window, "harbor");
    window.click("clear");
    assert_eq!(names(&mut window), ["atlas", "harbor"]);
    assert!(has_focus(&mut window) && !window.is_there("clear"));
}

#[gpui_kit::test]
async fn cannot_be_used_without_hosts(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click("filter");
    window.input("atlas");
    assert_eq!(filter(&mut window), "");
    assert!(window.is_there("no-hosts"));
}

#[gpui_kit::test]
async fn tells_that_it_hides_a_saved_host(cx: &mut TestAppContext) {
    let key = key("hidden");
    let mut window = Window::open_with(hosts(["harbor"], &key), cx).await;
    let save_new_host = |window: &mut Window, name: &str| {
        window.click("new-host");
        window.input(name);
        window.press("tab");
        window.input("192.0.2.7");
        window.focus("host-user");
        window.input("alice");
        window.press("enter");
        window.advance_clock(Duration::ZERO);
    };
    filter_by(&mut window, "harbor");
    save_new_host(&mut window, "harbor 2");
    assert_eq!(names(&mut window), ["harbor", "harbor 2"]);
    assert_eq!(window.label("hidden-notice"), None);

    save_new_host(&mut window, "atlas");
    assert_eq!(names(&mut window), ["harbor", "harbor 2"]);
    let notice = window.label("hidden-notice");
    assert_eq!(notice.unwrap(), "“atlas” is hidden by the filter");
    assert_eq!(window.label("side-panel-host").unwrap(), "atlas");
    // It cannot be connected to, and Enter does not take another one instead.
    window.press("enter");
    assert_eq!(window.shown_tab(), "Vault");

    window.click("show-hidden");
    assert_eq!(names(&mut window), ["harbor", "harbor 2", "atlas"]);
    assert_eq!(window.label("hidden-notice"), None);
    // The notice was about the filter of that time.
    filter_by(&mut window, "harbor");
    assert_eq!(window.label("hidden-notice"), None);
}

#[gpui_kit::test]
async fn can_be_cleared_when_the_last_host_is_gone(cx: &mut TestAppContext) {
    let key = key("last");
    let atlas = host("atlas", &key);
    let card = host_element_id(atlas.id);
    let mut window = Window::open_with(vec![atlas], cx).await;
    filter_by(&mut window, "atlas");
    window.update(|window, cx| window.click(card, cx));
    window.click("delete-host");
    window.advance_clock(Duration::ZERO);
    assert!(window.is_there("no-hosts"));
    window.click("clear");
    assert_eq!(filter(&mut window), "");
}

/// In front of the Hosts of a Group is its menu.
#[gpui_kit::test]
async fn leads_to_the_menu_of_a_group_by_tab(cx: &mut TestAppContext) {
    let mut atlas = host("atlas", &key("menu"));
    atlas.group = Some("Homelab".to_owned());
    let mut window = Window::open_with(vec![atlas], cx).await;
    filter_by(&mut window, "atlas");
    window.press("tab");
    let mut buttons = window.elements(Role::Button).into_iter();
    let focused = buttons.find(|button| button.focused() == Some(true));
    assert_eq!(focused.unwrap().label(), Some("Group Homelab"));
    window.press("tab");
    assert_eq!(focused_host(&mut window).unwrap(), "atlas");
}

#[gpui_kit::test]
async fn forgets_the_filter_when_the_vault_locks(cx: &mut TestAppContext) {
    let key = key("lock");
    let mut window = Window::open_with(hosts(["atlas", "harbor"], &key), cx).await;
    filter_by(&mut window, "harbor");
    window.press_lock();
    window.unlock();
    assert_eq!(filter(&mut window), "");
    assert_eq!(names(&mut window), ["atlas", "harbor"]);
    // Nor can it be brought back.
    window.click("filter");
    let is_mac = cfg!(target_os = "macos");
    window.press(if is_mac { "cmd-z" } else { "ctrl-z" });
    assert_eq!(filter(&mut window), "");
}

#[gpui_kit::test]
async fn has_room_in_the_smallest_window(cx: &mut TestAppContext) {
    let key = key("small");
    let mut window = Window::open_with(hosts(["atlas"], &key), cx).await;
    window.resize(880., 540.);
    window.update(|window, _| {
        let bounds = |id: &'static str| window.find(id).bounds();
        assert!(bounds("filter-field").size.width >= px(200.));
        for id in ["filter-field", "hosts-view", "new-host"] {
            assert!(bounds(id).right() < bounds("side-panel").left(), "{id}");
        }
        assert!(bounds("filter-field").bottom() < bounds("hosts-view").top());
        assert!(bounds("new-host").bottom() < bounds("all-hosts").top());
    });
}

#[gpui_kit::test]
async fn takes_typing_with_a_hundred_long_notes(cx: &mut TestAppContext) {
    let key = key("speed");
    let mut all: Vec<_> = (0..100)
        .map(|number| host(&format!("host {number}"), &key))
        .collect();
    for host in &mut all {
        host.notes = "ä line of ä long nöte\n".repeat(450);
        host.group = Some("Homelab".to_owned());
    }
    all[70].notes.push_str("needle");
    let mut window = Window::open_with(all, cx).await;
    window.click("filter");
    let mut slowest = Duration::ZERO;
    for letter in ["n", "e", "e", "d", "l", "e"] {
        let started = Instant::now();
        window.input(letter);
        window.draw();
        slowest = slowest.max(started.elapsed());
    }
    assert_eq!(names(&mut window), ["host 70"]);
    // Many times what an optimized build needs.
    assert!(slowest < Duration::from_secs(1), "{slowest:?}");
}
