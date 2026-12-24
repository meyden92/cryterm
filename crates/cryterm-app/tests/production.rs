//! Hosts that the user has marked as production.

mod support;

use std::fs;

use cryterm_app::{SessionState, host_element_id};
use cryterm_files_testing::FileHost;
use gpui_kit::{
    ElementId, Role, TestAppContext, px,
    test::{ElementSnapshot, TestWindowExt},
};
use support::{
    files::{self, LEFT, RIGHT},
    login_host::LoginHost,
    session::{PASSWORD as VAULT_PASSWORD, Window},
    splits::SPLIT_RIGHT,
    vault_host::{VaultHost, VaultKey},
};

const PASSWORD: &str = "secret";

/// A Host of this Group that nobody connects to, for the one test with this name.
fn host(test: &str, name: &str, group: Option<&str>) -> VaultHost {
    let key = VaultKey::generate(&format!("production-{test}"));
    let mut host = VaultHost::new("192.0.2.10", 22, "alice", key).named(name);
    host.group = group.map(str::to_owned);
    host
}

/// The names of the marked Hosts in the Vault.
fn marked(window: &mut Window) -> Vec<String> {
    window.vault(|vault, _| {
        let hosts = vault.contents().unwrap().hosts.iter();
        let marked = hosts.filter(|host| host.is_production);
        marked.map(|host| host.name.clone()).collect()
    })
}

fn mark_elsewhere(window: &mut Window, is_production: bool) {
    window.change_elsewhere(move |contents| {
        for host in &mut contents.hosts {
            host.is_production = is_production;
        }
    });
}

/// The marks in elements with this role, each with the element around it.
fn marks_in(window: &mut Window, role: Role) -> Vec<(ElementSnapshot, ElementSnapshot)> {
    let mut marks = window.elements(Role::Label);
    marks.retain(|mark| mark.label() == Some("Production"));
    let mut around = window.elements(role);
    // The inner one comes first.
    around.sort_by_key(|element| std::cmp::Reverse(element.path().len()));
    let marks = marks.into_iter().filter_map(|mark| {
        let mut around = around.iter();
        let element = around.find(|element| mark.path().starts_with(element.path()))?;
        Some((mark, element.clone()))
    });
    marks.collect()
}

fn options(window: &mut Window, list: &'static str) -> Vec<String> {
    window.tile_labels(list)
}

fn select(window: &mut Window, host: &VaultHost) {
    window.draw();
    window.update(|window, cx| window.click(host_element_id(host.id), cx));
    window.settle();
}

fn choose_for_group(window: &mut Window, title: &str) {
    window.draw();
    window.update(|window, cx| window.click(ElementId::from(("group-menu", 0_usize)), cx));
    window.settle();
    window.choose_in_menu(title);
}

fn menu_of_group(window: &mut Window) -> Vec<String> {
    window.draw();
    window.update(|window, cx| window.click(ElementId::from(("group-menu", 0_usize)), cx));
    window.settle();
    let items = window.elements(Role::MenuItem).into_iter();
    let items = items.map(|item| item.label().unwrap().to_owned()).collect();
    window.press("escape");
    items
}

/// Answers what the Host in the active terminal asks.
fn log_in(window: &mut Window) {
    window.look_at_shown();
    window.wait_until("the host answers", |window| {
        window.state() != SessionState::Connecting
    });
    if window.state() == SessionState::AwaitingHostKey {
        window.click("accept-host-key");
        window.wait_for_state(SessionState::AwaitingLogin);
    }
    window.input(PASSWORD);
    window.press("enter");
    window.wait_for_state(SessionState::Connected);
}

#[gpui_kit::test]
async fn marks_a_host_in_the_form_and_brings_the_old_state_back(cx: &mut TestAppContext) {
    let atlas = host("mark", "atlas", None);
    let mut window = Window::open_with(vec![atlas.clone()], cx).await;
    select(&mut window, &atlas);
    assert_eq!(marks_in(&mut window, Role::Complementary).len(), 0);
    window.click("edit-host");
    window.focus("production-host");
    window.press("space");
    assert!(marked(&mut window).is_empty());
    // It counts as a change that would be lost.
    window.press_quit();
    assert_eq!(window.dialogs().len(), 1);
    window.press("escape");
    window.click("save-host");
    assert_eq!(marked(&mut window), ["atlas"]);
    assert_eq!(options(&mut window, "hosts"), ["atlas, production"]);
    assert_eq!(marks_in(&mut window, Role::Complementary).len(), 1);

    let changes = window.elements(Role::ListItem);
    let change = changes[0].clone();
    let label = change.label().unwrap();
    assert!(label.starts_with("Production host"), "{label}");
    let row = change.path().last().unwrap().clone();
    window.update(|window, cx| window.within(row).click("bring-back", cx));
    window.settle();
    assert!(marked(&mut window).is_empty());
    assert_eq!(options(&mut window, "hosts"), ["atlas"]);
}

#[gpui_kit::test]
async fn marks_a_whole_group(cx: &mut TestAppContext) {
    let hosts = vec![
        host("group", "atlas", Some("Homelab")),
        host("group", "birch", Some("Homelab")),
        host("group", "mosel", Some("Studio")),
    ];
    let mut window = Window::open_with(hosts, cx).await;
    let mark = "Mark all as production";
    assert_eq!(menu_of_group(&mut window), ["Rename", mark, "Dissolve"]);
    choose_for_group(&mut window, mark);
    assert_eq!(marked(&mut window), ["atlas", "birch"]);
    let unmark = "Unmark all";
    assert_eq!(menu_of_group(&mut window), ["Rename", unmark, "Dissolve"]);
    window.press_lock();
    window.input(VAULT_PASSWORD);
    window.press("enter");
    window.wait_until("the vault is open", |window| !window.is_locked());
    assert_eq!(marked(&mut window), ["atlas", "birch"]);
    choose_for_group(&mut window, unmark);
    assert!(marked(&mut window).is_empty());
}

#[gpui_kit::test]
async fn finds_marked_hosts(cx: &mut TestAppContext) {
    let mut atlas = host("filter", "atlas", None);
    atlas.is_production = true;
    let mut window = Window::open_with(vec![atlas, host("filter", "birch", None)], cx).await;
    window.click("filter");
    window.input("production");
    assert_eq!(options(&mut window, "hosts"), ["atlas, production"]);
    window.press("escape");
    window.toggle_palette();
    window.input("production");
    assert_eq!(
        window.palette().unwrap(),
        ["atlas", "Browse files on atlas"]
    );
    assert_eq!(marks_in(&mut window, Role::ListBoxOption).len(), 3);
}

/// Even with names of 100 characters in the smallest window.
#[gpui_kit::test]
async fn shows_the_mark_wherever_the_host_appears(cx: &mut TestAppContext) {
    let hosts = ["first", "second"].map(|name| {
        let host = LoginHost::new(&format!("production-{name}"), PASSWORD);
        let name = format!("{name} {}", "x".repeat(99 - name.len()));
        let target = host.target(&name);
        (host, target, name)
    });
    let targets = hosts.iter().map(|(_, target, _)| target.clone()).collect();
    let mut window = Window::open_with(targets, cx).await;
    window.resize(880., 540.);
    let first = &hosts[0].1;
    window.sessions(|sessions, window, cx| sessions.open_another(first, window, cx));
    log_in(&mut window);
    let assert_marks = |window: &mut Window, role, count| {
        let marks = marks_in(window, role);
        assert_eq!(marks.len(), count, "in {role:?}: {marks:?}");
        for (mark, around) in marks {
            assert!(mark.bounds().size.width > px(25.), "cut off in {role:?}");
            assert!(mark.bounds().right() <= around.bounds().right(), "{role:?}");
        }
    };
    let everywhere = [Role::Tab, Role::Group, Role::Complementary];
    for role in everywhere {
        assert_marks(&mut window, role, 0);
    }
    // As a sync would, while the tab is shown.
    mark_elsewhere(&mut window, true);
    for role in everywhere {
        assert_marks(&mut window, role, 1);
    }

    window.press_keys(SPLIT_RIGHT);
    window.choose("second");
    log_in(&mut window);
    assert_marks(&mut window, Role::Group, 2);
    // The panel, and the tile of the other one within it.
    assert_marks(&mut window, Role::ListBoxOption, 1);
    window.toggle_palette();
    // Two Sessions, two Hosts and their files, and the tile again.
    assert_marks(&mut window, Role::ListBoxOption, 7);
    window.press("escape");

    window.click_tab(0);
    // The cards and the tiles.
    assert_marks(&mut window, Role::ListBoxOption, 4);
    window.click("show-list");
    assert_marks(&mut window, Role::ListBoxOption, 4);
    assert!(options(&mut window, "live-sessions")[0].contains(", production, "));
    window.click("show-cards");

    mark_elsewhere(&mut window, false);
    window.click_tab(1);
    for role in everywhere {
        assert_marks(&mut window, role, 0);
    }
}

#[gpui_kit::test]
async fn never_marks_a_host_that_is_not_saved(cx: &mut TestAppContext) {
    let host = LoginHost::new("production-unsaved", PASSWORD);
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.toggle_palette();
    window.choose(&format!("alice@127.0.0.1:{}", host.port()));
    log_in(&mut window);
    assert_eq!(marks_in(&mut window, Role::Tab).len(), 0);
    window.click("save-as-host");
    mark_elsewhere(&mut window, true);
    assert_eq!(marks_in(&mut window, Role::Tab).len(), 1);
}

/// Even with a name of 100 characters in the smallest window.
#[gpui_kit::test]
async fn shows_the_mark_wherever_files_of_the_host_change(cx: &mut TestAppContext) {
    let folders = [(); 2].map(|()| tempfile::tempdir().unwrap());
    let [there, other] = folders.each_ref().map(|folder| {
        fs::write(folder.path().join("both"), "x").unwrap();
        FileHost::start(folder.path(), PASSWORD)
    });
    let mut marked = files::target(&there, &format!("atlas {}", "x".repeat(94)));
    marked.is_production = true;
    let hosts = vec![marked, files::target(&other, "cellar")];
    let mut window = Window::open_with(hosts, cx).await;
    window.resize(880., 540.);
    let marks = |window: &mut Window, role| {
        let marks = marks_in(window, role).into_iter();
        let marks = marks.map(|(mark, around)| {
            assert!(mark.bounds().size.width > px(25.), "cut off in {role:?}");
            assert!(mark.bounds().right() <= around.bounds().right(), "{role:?}");
        });
        marks.count()
    };
    window.click_area("Files");
    window.open_places(RIGHT);
    assert_eq!(marks(&mut window, Role::ListItem), 1);
    window.press("escape");
    window.show_atlas(PASSWORD);
    window.show_place(LEFT, "cellar");
    window.log_in_for_files(PASSWORD);
    window.wait_for_files(LEFT, &["both"]);
    let panes = marks_in(&mut window, Role::Group).into_iter();
    let panes: Vec<_> = panes
        .filter_map(|(_, pane)| pane.label().map(str::to_owned))
        .collect();
    assert_eq!(panes, ["Right half"]);
    assert_eq!(marks(&mut window, Role::Group), 1);

    for (half, expected) in [(LEFT, 0), (RIGHT, 1)] {
        window.choose_for_file(half, "both", "Delete…");
        assert_eq!(marks(&mut window, Role::AlertDialog), expected);
        window.press("escape");
        window.choose_for_file(half, "both", "Permissions…");
        assert_eq!(marks(&mut window, Role::Dialog), expected);
        window.press("escape");
    }
    // Only where the copy goes matters.
    for (half, expected) in [(RIGHT, 0), (LEFT, 1)] {
        window.choose_for_file(half, "both", "Copy to other side");
        window.wait_until("it asks", |window| !window.dialogs().is_empty());
        assert_eq!(marks(&mut window, Role::AlertDialog), expected);
        assert_eq!(marks(&mut window, Role::ListItem), expected);
        window.press("escape");
        window.wait_until("it is over", |window| window.dialogs().is_empty());
        window.click_in_transfer(0, "Clear");
    }

    window.open_file(RIGHT, "both");
    window.wait_until("the file is open", |window| window.opened_file().is_some());
    fs::write(window.opened_file().unwrap(), "mine").unwrap();
    fs::write(folders[0].path().join("both"), "of somebody else").unwrap();
    window.wait_until("it has changed", |window| {
        !window.changed_files().is_empty()
    });
    assert_eq!(marks(&mut window, Role::Alert), 1);
    window.click_in_changed_file(0, "Upload");
    window.wait_until("it asks", |window| !window.dialogs().is_empty());
    assert_eq!(marks(&mut window, Role::AlertDialog), 1);
    window.press("escape");

    // As a sync would.
    assert_eq!(marks(&mut window, Role::Group), 1);
    mark_elsewhere(&mut window, false);
    assert_eq!(marks(&mut window, Role::Group), 0);
}
