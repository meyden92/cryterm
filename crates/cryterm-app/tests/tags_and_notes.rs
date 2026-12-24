//! What the user attaches to Hosts: Tags and a note.

mod support;

use std::time::{Duration, SystemTime};

use cryterm_app::host_element_id;
use cryterm_vault::{Contents, Host};
use gpui_kit::{ElementId, Role, TestAppContext, point, px, test::TestWindowExt};
use support::{
    network::silent_host,
    session::{Window, data_dir_with_hosts, data_dir_with_vault},
    vault_host::{VaultHost, VaultKey},
};

/// Every test uses a name of its own.
fn key(test: &str) -> VaultKey {
    VaultKey::generate(&format!("tags-{test}"))
}

/// A Host that nobody connects to.
fn host(name: &str, tags: &[&str], key: &VaultKey) -> VaultHost {
    let mut host = VaultHost::new("192.0.2.10", 22, "alice", key.clone()).named(name);
    host.tags = tags.iter().map(|tag| (*tag).to_owned()).collect();
    host
}

/// The Host with this name as it is in the Vault, also in the Trash.
fn stored(window: &mut Window, name: &str) -> Host {
    window.vault(|vault, _| {
        let mut hosts = vault.contents().unwrap().hosts.iter();
        hosts.find(|host| host.name == name).unwrap().clone()
    })
}

/// The names of the Hosts in the order in which they are shown.
fn names(window: &mut Window) -> Vec<String> {
    let mut cards = window.elements(Role::ListBoxOption);
    cards.retain(|card| card.path().contains(&"hosts".into()));
    let cards = cards.into_iter();
    cards.map(|card| card.label().unwrap().to_owned()).collect()
}

/// The labels of the elements with this id that count up, such as all Tags below
/// this element.
fn labels(window: &mut Window, parent: impl Into<ElementId>, id: &'static str) -> Vec<String> {
    let parent = parent.into();
    window.draw();
    window.update(|window, _| {
        let within = window.within(parent);
        let elements = (0..).map_while(|index| within.try_find((id, index as usize)));
        let elements = elements.map(|element| element.label().unwrap().to_owned());
        elements.collect()
    })
}

fn filter_chips(window: &mut Window) -> Vec<String> {
    labels(window, "filter-field", "chip")
}

fn select(window: &mut Window, name: &str) {
    let id = stored(window, name).id;
    window.draw();
    window.update(|window, cx| window.click(host_element_id(id), cx));
    window.advance_clock(Duration::ZERO);
}

/// Clicks a Tag on the card of the Host.
fn click_tag(window: &mut Window, host: &str, index: usize) {
    let id = stored(window, host).id;
    window.draw();
    window.update(|window, cx| window.within(host_element_id(id)).click(("tag", index), cx));
    window.advance_clock(Duration::ZERO);
}

/// Chooses the entry at this position in the menu of a Tag on the card.
fn choose_for_tag(window: &mut Window, host: &str, index: usize, position: usize) {
    let id = stored(window, host).id;
    window.draw();
    window.update(|window, cx| {
        let mut card = window.within(host_element_id(id));
        card.right_click(("tag", index), cx);
    });
    choose_in_menu(window, position);
}

fn choose_in_menu(window: &mut Window, position: usize) {
    window.advance_clock(Duration::ZERO);
    for _ in 0..=position {
        window.press("down");
    }
    window.press("enter");
}

/// The field is below what the form shows at first.
fn focus_note(window: &mut Window) {
    window.focus("save-host");
    window.press("shift-tab");
}

fn fill_form_dialog(window: &mut Window, text: &str) {
    assert!(window.form_dialog().is_some());
    let is_mac = cfg!(target_os = "macos");
    window.press(if is_mac { "cmd-a" } else { "ctrl-a" });
    window.input(text);
    window.press("enter");
}

#[gpui_kit::test]
async fn keeps_tags_and_note_after_a_restart(cx: &mut TestAppContext) {
    let dir = data_dir_with_vault();
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    // The form is filled in and saved by keyboard alone.
    window.focus("new-first-host");
    window.press("enter");
    window.input("atlas");
    window.press("tab");
    window.input("192.0.2.7");
    window.focus("host-user");
    window.input("alice");
    window.focus("host-tags");
    let in_form = |window: &mut Window| labels(window, "host-tags-field", "tag");
    window.input("Prod");
    window.press("enter");
    window.input(" prod ,");
    assert_eq!(in_form(&mut window), ["Prod"]);
    window.copy_elsewhere_and_paste("web, eu west\r\n\nPROD,db\nweb");
    assert_eq!(in_form(&mut window), ["Prod", "web", "eu west", "db"]);
    window.press("backspace");
    assert_eq!(in_form(&mut window), ["Prod", "web", "eu west"]);
    // What is still being typed counts as well.
    window.input("old");
    focus_note(&mut window);
    window.input("Ask Alice");
    window.press("enter");
    window.press("enter");
    window.input("before a restart.");
    assert!(window.is_there("host-form-title"));
    window.press("tab");
    window.press("enter");
    assert!(!window.is_there("host-form-title"));

    let host = stored(&mut window, "atlas");
    assert_eq!(host.tags, ["Prod", "web", "eu west", "old"]);
    let note = "Ask Alice\n\nbefore a restart.";
    assert_eq!(host.notes, note);
    window.close();
    cx.update(|cx| cx.clear_key_bindings());
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    assert_eq!(stored(&mut window, "atlas"), host);

    select(&mut window, "atlas");
    assert_eq!(labels(&mut window, "side-panel", "tag"), host.tags);
    assert_eq!(window.label("note").as_deref(), Some(note));

    // The form itself changes nothing, and both can be taken away.
    window.click("edit-host");
    window.press("enter");
    assert_eq!(stored(&mut window, "atlas"), host);
    window.click("edit-host");
    window.focus("host-tags");
    for _ in &host.tags {
        window.press("backspace");
    }
    focus_note(&mut window);
    let is_mac = cfg!(target_os = "macos");
    window.press(if is_mac { "cmd-a" } else { "ctrl-a" });
    window.press("backspace");
    window.click("save-host");
    let host = stored(&mut window, "atlas");
    assert!(host.tags.is_empty() && host.notes.is_empty());
    assert!(!window.is_there("tags-heading") && !window.is_there("note-heading"));
}

#[gpui_kit::test]
async fn spells_a_tag_as_it_exists_already(cx: &mut TestAppContext) {
    let key = key("spelling");
    let mut trashed = host("trashed", &["Backup"], &key);
    trashed.deleted_at = Some(SystemTime::now());
    let hosts = vec![
        host("atlas", &[], &key),
        host("harbor", &["prod", "web"], &key),
        trashed,
    ];
    let mut window = Window::open_with(hosts, cx).await;
    select(&mut window, "atlas");
    window.click("edit-host");
    window.focus("host-tags");
    window.input("PROD,backup,New,");
    window.input("we");
    // Only what the Host does not have yet is suggested, and it takes the place of
    // what is being typed.
    window.focus("choose-tag");
    window.press("enter");
    choose_in_menu(&mut window, 0);
    window.click("save-host");
    let tags = stored(&mut window, "atlas").tags;
    assert_eq!(tags, ["prod", "Backup", "New", "web"]);
}

#[gpui_kit::test]
async fn filters_with_a_click(cx: &mut TestAppContext) {
    let key = key("click");
    let hosts = vec![
        host("atlas", &["prod", "web"], &key),
        host("harbor", &["prod"], &key),
        host("mosel", &["web"], &key),
        host("birch", &[], &key),
    ];
    let mut window = Window::open_with(hosts, cx).await;
    select(&mut window, "birch");
    click_tag(&mut window, "atlas", 0);
    assert_eq!(filter_chips(&mut window), ["prod"]);
    assert_eq!(names(&mut window), ["atlas", "harbor"]);
    // The Host is not selected by that.
    assert_eq!(window.label("side-panel-host").unwrap(), "birch");
    click_tag(&mut window, "harbor", 0);
    assert_eq!(filter_chips(&mut window), ["prod"]);

    // Without the mouse, the way leads over the side panel.
    select(&mut window, "atlas");
    window.wait_until("the tag has the keyboard", |window| {
        window.press("tab");
        let mut buttons = window.elements(Role::Button).into_iter();
        buttons.any(|tag| tag.focused() == Some(true) && tag.label() == Some("web"))
    });
    window.press("enter");
    assert_eq!(filter_chips(&mut window), ["prod", "web"]);
    assert_eq!(names(&mut window), ["atlas"]);

    window.click("filter");
    window.press("backspace");
    assert_eq!(names(&mut window), ["atlas", "harbor"]);
    window.press("backspace");
    assert_eq!(names(&mut window).len(), 4);
}

/// The filter moves another Host below the pointer.
#[gpui_kit::test]
async fn does_nothing_else_for_a_double_click(cx: &mut TestAppContext) {
    let key = key("double-click");
    let hosts = vec![
        host("atlas", &[], &key),
        host("birch", &["on the roof", "prod"], &key),
        host("cedar", &["prod"], &key),
        host("dune", &["on the roof", "prod"], &key),
    ];
    let mut window = Window::open_with(hosts, cx).await;
    select(&mut window, "cedar");
    click_tag(&mut window, "birch", 1);
    assert_eq!(names(&mut window), ["birch", "cedar", "dune"]);
    window.click_again();
    assert_eq!(window.tabs().len(), 1);

    // Below the pointer is another tag now.
    window.click("filter");
    window.press("backspace");
    click_tag(&mut window, "cedar", 0);
    window.click_again();
    assert_eq!(filter_chips(&mut window), ["prod"]);
}

#[gpui_kit::test]
async fn renames_merges_and_removes_tags(cx: &mut TestAppContext) {
    let key = key("rename");
    let mut trashed = host("trashed", &["web", "old"], &key);
    trashed.deleted_at = Some(SystemTime::now());
    let hosts = vec![
        host("atlas", &["web", "prod"], &key),
        host("harbor", &["prod"], &key),
        trashed,
    ];
    let mut window = Window::open_with(hosts, cx).await;
    click_tag(&mut window, "atlas", 0);
    choose_for_tag(&mut window, "atlas", 0, 0);
    assert_eq!(window.form_dialog().unwrap(), "Rename “web”");
    for (name, problem) in [
        (" ", "The tag needs a name."),
        ("a,b", "A tag cannot contain a comma."),
        (&"x".repeat(51), "A tag has at most 50 characters."),
    ] {
        fill_form_dialog(&mut window, name);
        assert_eq!(window.problem().unwrap(), problem);
    }
    fill_form_dialog(&mut window, "Web");
    let tags = |window: &mut Window| {
        ["atlas", "harbor", "trashed"].map(|name| stored(window, name).tags.join(" "))
    };
    assert_eq!(tags(&mut window), ["Web prod", "prod", "Web old"]);
    assert_eq!(filter_chips(&mut window), ["Web"]);

    // In the side panel, the menu opens without the mouse.
    select(&mut window, "atlas");
    window.wait_until("the tag has the keyboard", |window| {
        window.press("tab");
        let mut buttons = window.elements(Role::Button).into_iter();
        buttons.any(|tag| tag.focused() == Some(true) && tag.label() == Some("Web"))
    });
    window.press("shift-f10");
    choose_in_menu(&mut window, 0);
    fill_form_dialog(&mut window, "PROD");
    assert_eq!(window.dialogs(), ["Merge “Web” into “prod”?"]);
    window.click("answer-no");
    assert_eq!(tags(&mut window), ["Web prod", "prod", "Web old"]);

    choose_for_tag(&mut window, "atlas", 0, 0);
    fill_form_dialog(&mut window, "PROD");
    window.click("answer-yes");
    assert_eq!(tags(&mut window), ["prod", "prod", "prod old"]);
    assert_eq!(filter_chips(&mut window), ["prod"]);
    assert_eq!(names(&mut window), ["atlas", "harbor"]);

    choose_for_tag(&mut window, "atlas", 0, 1);
    assert_eq!(tags(&mut window), ["", "", "old"]);
    assert_eq!(filter_chips(&mut window), [""; 0]);
    assert_eq!(names(&mut window), ["atlas", "harbor"]);
}

/// It could not be undone after the Host is restored.
#[gpui_kit::test]
async fn asks_before_a_tag_becomes_one_with_a_tag_in_the_trash(cx: &mut TestAppContext) {
    let key = key("trash");
    let mut trashed = host("trashed", &["prod"], &key);
    trashed.deleted_at = Some(SystemTime::now());
    let mut window = Window::open_with(vec![host("atlas", &["web"], &key), trashed], cx).await;
    choose_for_tag(&mut window, "atlas", 0, 0);
    fill_form_dialog(&mut window, "Prod");
    assert_eq!(window.dialogs(), ["Merge “web” into “prod”?"]);
    window.click("answer-yes");
    assert_eq!(stored(&mut window, "atlas").tags, ["prod"]);
}

#[cfg(unix)]
#[gpui_kit::test]
async fn changes_no_tag_if_it_cannot_be_saved(cx: &mut TestAppContext) {
    use std::{fs, os::unix::fs::PermissionsExt};
    let key = key("read-only");
    let hosts = ["atlas", "harbor"].map(|name| host(name, &["prod"], &key));
    let dir = data_dir_with_hosts(hosts.to_vec());
    let set_mode = |mode| {
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(mode)).unwrap();
    };
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    click_tag(&mut window, "atlas", 0);
    set_mode(0o500);
    choose_for_tag(&mut window, "atlas", 0, 1);
    assert!(window.is_there("unsaved-notice"));
    for name in ["atlas", "harbor"] {
        assert_eq!(stored(&mut window, name).tags, ["prod"]);
    }
    assert_eq!(filter_chips(&mut window), ["prod"]);

    select(&mut window, "atlas");
    window.click("edit-host");
    window.focus("host-tags");
    window.input("web,");
    focus_note(&mut window);
    window.input("in the cellar");
    window.click("save-host");
    set_mode(0o700);
    // What was typed is still there.
    window.click("save-host");
    let atlas = stored(&mut window, "atlas");
    assert_eq!(atlas.tags, ["prod", "web"]);
    assert_eq!(atlas.notes, "in the cellar");
}

/// A Tag is spelled in another way while a form is open.
#[gpui_kit::test]
async fn removes_a_tag_that_is_spelled_in_another_way_meanwhile(cx: &mut TestAppContext) {
    let key = key("spelling");
    let hosts = vec![host("atlas", &["Prod", "Web"], &key)];
    let mut window = Window::open_with(hosts, cx).await;
    window.resize(1600., 800.);
    select(&mut window, "atlas");
    window.click("edit-host");
    window.vault(|vault, cx| {
        let change =
            |contents: &mut Contents| contents.hosts[0].tags = vec!["prod".into(), "web".into()];
        vault.change(change, cx).detach();
    });
    window.advance_clock(Duration::ZERO);
    focus_note(&mut window);
    window.draw();
    window.update(|window, cx| {
        let mut field = window.within("host-tags-field");
        field.within(("tag", 0_usize)).click("remove", cx);
    });
    window.click("save-host");
    assert_eq!(stored(&mut window, "atlas").tags, ["web"]);
}

/// A Tag gets another name while a form is open.
#[gpui_kit::test]
async fn saves_only_the_tags_that_were_changed_in_the_form(cx: &mut TestAppContext) {
    let key = key("meanwhile");
    let hosts = vec![host("atlas", &["web", "old", "prod"], &key)];
    let mut window = Window::open_with(hosts, cx).await;
    window.resize(1600., 800.);
    select(&mut window, "atlas");
    window.click("edit-host");
    choose_for_tag(&mut window, "atlas", 0, 0);
    fill_form_dialog(&mut window, "www");
    choose_for_tag(&mut window, "atlas", 2, 1);
    focus_note(&mut window);
    window.draw();
    window.update(|window, cx| {
        let mut field = window.within("host-tags-field");
        field.within(("tag", 1_usize)).click("remove", cx);
    });
    window.input("new");
    window.press("enter");
    window.press("enter");
    assert_eq!(stored(&mut window, "atlas").tags, ["new", "www"]);
}

#[gpui_kit::test]
async fn tells_what_is_too_long(cx: &mut TestAppContext) {
    let key = key("too-long");
    let mut window = Window::open_with(vec![host("atlas", &[], &key)], cx).await;
    select(&mut window, "atlas");
    window.click("edit-host");
    window.focus("host-tags");
    let (longest, too_long) = ("ä".repeat(50), "ä".repeat(51));
    window.input(&format!("{longest},{too_long}"));
    focus_note(&mut window);
    window.copy_elsewhere_and_paste(&"ä".repeat(10_001));
    window.click("save-host");
    let problem = |window: &mut Window, id| window.label(id);
    let tag = Some("A tag has at most 50 characters.".to_owned());
    let note = Some("The note has at most 10,000 characters.".to_owned());
    assert_eq!(problem(&mut window, "tags-problem"), tag);
    assert_eq!(problem(&mut window, "note-problem"), note);
    assert!(stored(&mut window, "atlas").tags.is_empty());

    // The first wrong field has the keyboard.
    window.press("backspace");
    assert_eq!(problem(&mut window, "tags-problem"), None);
    focus_note(&mut window);
    window.press("end");
    window.press("backspace");
    window.click("save-host");
    let atlas = stored(&mut window, "atlas");
    assert_eq!(atlas.tags.concat(), longest);
    assert_eq!(atlas.notes.chars().count(), 10_000);

    // The cursor stays where the user shortens the first of two.
    window.click("edit-host");
    window.focus("host-tags");
    let (first, second) = ("a".repeat(52), "b".repeat(51));
    window.input(&format!("{first},{second}"));
    window.press("home");
    for _ in 0..2 {
        window.press("delete");
    }
    assert_eq!(
        labels(&mut window, "host-tags-field", "tag"),
        [longest, "a".repeat(50)]
    );
}

#[gpui_kit::test]
async fn shows_tags_and_note_beside_a_session(cx: &mut TestAppContext) {
    let key = key("session");
    let (_listener, port) = silent_host();
    let mut atlas = host("atlas", &["web"], &key);
    atlas.address = "127.0.0.1".to_owned();
    atlas.port = port;
    atlas.notes = "restart the library\n".repeat(200);
    let mut window = Window::open_with(vec![atlas], cx).await;
    select(&mut window, "atlas");
    window.click("connect");
    assert_eq!(window.shown_tab(), "atlas");

    // Selected with the mouse and copied, while the terminal had the keyboard.
    window.draw();
    window.update(|window, cx| {
        let note = window.find("note").bounds();
        let line = note.top() + px(8.);
        let (from, to) = (point(note.left(), line), point(note.right(), line));
        window.drag(from, to, cx);
    });
    let is_mac = cfg!(target_os = "macos");
    window.press(if is_mac { "cmd-c" } else { "ctrl-c" });
    assert_eq!(window.copied().unwrap(), "restart the library");

    let top = |window: &mut Window| {
        window.draw();
        window.update(|window, _| window.find("note").bounds().top())
    };
    let first = top(&mut window);
    window.press("down");
    assert!(top(&mut window) < first);
    window.press("end");
    window.draw();
    window.update(|window, _| {
        let bounds = |id: &'static str| window.find(id).bounds();
        let space = bounds("about-host").bottom() - bounds("note").bottom();
        assert!((px(0.)..px(8.)).contains(&space), "{space:?}");
    });
    window.press("home");
    assert!(top(&mut window) >= first);

    window.vault(|vault, cx| {
        let change = |contents: &mut Contents| {
            contents.hosts[0].notes = "all fine".to_owned();
            contents.hosts[0].tags = vec!["www".to_owned()];
        };
        vault.change(change, cx).detach();
    });
    window.advance_clock(Duration::ZERO);
    assert_eq!(window.label("note").unwrap(), "all fine");
    assert_eq!(labels(&mut window, "side-panel", "tag"), ["www"]);
}

#[gpui_kit::test]
async fn moves_nothing_with_many_tags_and_a_long_note(cx: &mut TestAppContext) {
    let key = key("many");
    let (_listener, port) = silent_host();
    let tags: Vec<_> = (0..30).map(|number| format!("tag {number}")).collect();
    let tags: Vec<_> = tags.iter().map(String::as_str).collect();
    let mut full = host(
        "a host with quite a long name, longer than its card",
        &tags,
        &key,
    );
    full.address = "127.0.0.1".to_owned();
    full.port = port;
    full.notes = "a line of a note\n".repeat(588);
    let long = "a single tag that is far longer than a card";
    let hosts = vec![
        full.clone(),
        host("harbor", &[], &key),
        host("mosel", &[long], &key),
    ];
    let ids: Vec<_> = hosts.iter().map(|host| host_element_id(host.id)).collect();
    let mut window = Window::open_with(hosts, cx).await;
    window.resize(880., 540.);
    for view in ["show-cards", "show-list"] {
        window.click(view);
        window.draw();
        window.update(|window, _| {
            let bounds: Vec<_> = ids
                .iter()
                .map(|id| window.find(id.clone()).bounds())
                .collect();
            assert!(
                bounds
                    .iter()
                    .all(|b| b.size.height == bounds[0].size.height)
            );
            for (id, bounds) in ids.iter().zip(&bounds) {
                let card = window.within(id.clone());
                let more = card.try_find("more-tags");
                if view == "show-cards" {
                    // One that is too long is cut off instead.
                    assert_eq!(more.is_some(), *id == ids[0]);
                }
                let chips = (0..30).filter_map(|index| card.try_find(("tag", index as usize)));
                for chip in chips.chain(more) {
                    let chip = chip.bounds();
                    assert!(chip.left() >= bounds.left() && chip.right() <= bounds.right());
                    assert!(chip.top() >= bounds.top() && chip.bottom() <= bounds.bottom());
                }
            }
        });
    }
    let more = window.update(|window, _| {
        let row = window.within(ids[0].clone());
        row.find("more-tags").label().unwrap().to_owned()
    });
    assert!(more.starts_with("All tags: tag 0, tag 1,") && more.ends_with("tag 29"));

    // The buttons stay in reach, also beside a Session.
    let name = full.name.clone();
    select(&mut window, &name);
    let assert_in_reach = |window: &mut Window, button: &'static str| {
        window.draw();
        window.update(|window, _| {
            let panel = window.find("side-panel").bounds();
            let button = window.find(button).bounds();
            assert!(button.bottom() <= panel.bottom(), "{button:?} in {panel:?}");
        });
    };
    assert_in_reach(&mut window, "delete-host");
    let about = window.update(|window, _| window.find("about-host").bounds());
    assert!(about.size.height > px(100.), "{about:?}");
    // A Tag that gets the keyboard comes into view.
    window.wait_until("the last tag has the keyboard", |window| {
        window.press("tab");
        let mut buttons = window.elements(Role::Button).into_iter();
        buttons.any(|tag| tag.focused() == Some(true) && tag.label() == Some("tag 29"))
    });
    window.draw();
    window.update(|window, _| {
        let about = window.find("about-host").bounds();
        let tag = window.within("side-panel").find(("tag", 29_usize)).bounds();
        assert!(tag.top() >= about.top() && tag.bottom() <= about.bottom());
    });
    window.click("connect");
    assert_eq!(window.shown_tab(), name);
    let note = window.label("note").unwrap();
    assert_eq!(note.lines().count(), 588);
    assert_eq!(labels(&mut window, "side-panel", "tag").len(), 30);
    window.click_tab(0);
    window.click("edit-host");
    assert_in_reach(&mut window, "save-host");
}
