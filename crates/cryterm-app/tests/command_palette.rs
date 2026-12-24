//! The Command Palette and the shortcuts, without a Host that answers.

mod support;

use std::time::SystemTime;

use cryterm_app::host_element_id;
use cryterm_vault::HostId;
use gpui_kit::{OperatingSystem, TestAppContext, px, test::TestWindowExt};
use support::{
    forwards::{self, RUNNING, forward, free_port, local, select, state, wait_for},
    login_host::LoginHost,
    network::silent_host,
    session::{Window, run_on},
    target,
    vault_host::VaultHost,
};

fn host(name: &str, port: u16) -> VaultHost {
    let host = target(name, port).named(name);
    host.with_user(&format!("{name}-user"))
}

#[gpui_kit::test]
async fn leads_to_an_area(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    assert_eq!(window.palette(), None);
    window.toggle_palette();
    let entries = window.palette().expect("the palette is open");
    let areas = [
        "Hosts",
        "Keys",
        "Snippets",
        "Files",
        "Forwarding",
        "Trash",
        "Settings",
    ];
    assert_eq!(entries[..areas.len()], areas);

    window.choose("SNIP");
    assert_eq!(window.palette(), None);
    assert_eq!(window.shown_area(), "Snippets");
}

#[gpui_kit::test]
async fn connects_to_a_host_and_goes_back_to_its_tab(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let mut grouped = host("found-atlas", port);
    grouped.group = Some("Homelab".to_owned());
    let hosts = vec![grouped, host("found-harbor", port)];
    let mut window = Window::open_with(hosts, cx).await;
    window.toggle_palette();
    window.choose("homelab");
    assert_eq!(window.shown_tab(), "found-atlas");
    assert_eq!(window.terminal_focused(), Some(true));

    let last_used = window.last_used();
    assert!(last_used[0].is_some() && last_used[1].is_none());

    window.toggle_palette();
    window.input("harbor-user@127");
    let harbor = ["found-harbor", "Browse files on found-harbor"];
    assert_eq!(window.palette(), Some(harbor.map(str::to_owned).to_vec()));
    window.press("enter");
    assert_eq!(window.shown_tab(), "found-harbor");

    window.toggle_palette();
    let entries = window.palette().expect("the palette is open");
    let expected = ["found-atlas", "found-harbor", "found-atlas", "found-harbor"];
    assert_eq!(entries[..4], expected);
    // The first result is the open tab, the second one the Host.
    window.choose("atlas");
    assert_eq!(window.shown_tab(), "found-atlas");
    assert_eq!(window.terminal_focused(), Some(true));
    assert_eq!(window.titles(), ["Vault", "found-atlas", "found-harbor"]);

    // Connecting shows the tab as well.
    window.toggle_palette();
    window.input("harbor");
    window.press("down");
    window.press("enter");
    assert_eq!(window.shown_tab(), "found-harbor");
    assert_eq!(window.titles().len(), 3);
}

#[gpui_kit::test]
async fn finds_a_host_by_its_tags_and_notes(cx: &mut TestAppContext) {
    let mut tagged = host("tagged", 1);
    tagged.tags = vec!["postgres".to_owned(), "Prod".to_owned()];
    let mut noted = host("noted", 1);
    noted.notes = "Stands in München.\nRestart it on Mondays.".to_owned();
    let hosts = vec![tagged, noted, host("other", 1)];
    let mut window = Window::open_with(hosts, cx).await;
    for (text, name) in [
        ("prod", "tagged"),
        ("MÜNCHEN", "noted"),
        ("mondays", "noted"),
    ] {
        window.toggle_palette();
        window.input(text);
        assert_eq!(window.palette(), Some(vec![name.to_owned()]), "{text}");
        window.press("escape");
    }
}

#[gpui_kit::test]
async fn offers_only_the_commands_that_are_possible(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let hosts = vec![host("possible", port)];
    let mut window = Window::open_with(hosts, cx).await;
    window.toggle_palette();
    assert!(!window.offers("Close tab") && !window.offers("Open another session"));
    assert!(!window.offers("Open command palette"));
    window.choose("new session");
    // Only what a terminal can be for is left.
    assert_eq!(window.palette().unwrap(), ["possible", "Local shell"]);
    window.press("enter");
    assert_eq!(window.shown_tab(), "possible");

    window.toggle_palette();
    assert!(window.offers("Close tab") && window.offers("Open another session"));
    window.choose("another");
    assert_eq!(window.titles(), ["Vault", "possible", "possible 2"]);
    assert_eq!(window.terminal_focused(), Some(true));

    window.toggle_palette();
    window.choose("close tab");
    assert_eq!(window.titles(), ["Vault", "possible"]);
}

#[gpui_kit::test]
async fn opens_and_closes_with_the_same_keys(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let start = target("focus", port);
    let mut window = Window::open(start, cx).await;
    window.toggle_palette();
    assert_eq!(window.terminal_focused(), Some(false));
    window.toggle_palette();
    assert_eq!(window.palette(), None);
    assert_eq!(window.terminal_focused(), Some(true));

    // Even with something in the search field.
    window.toggle_palette();
    window.input("keys");
    window.press("escape");
    assert_eq!(window.palette(), None);
    assert_eq!(window.terminal_focused(), Some(true));

    window.toggle_palette();
    // Enter without a result leaves it open.
    window.choose("no such thing");
    assert_eq!(window.palette(), Some(Vec::new()));
    assert_eq!(
        window.label("nothing-found"),
        Some("Nothing found".to_owned())
    );
    window.press("escape");

    window.click_tab(0);
    window.click_area("Keys");
    window.toggle_palette();
    window.press("escape");
    assert!(window.navigation_focused());
}

#[gpui_kit::test]
async fn keeps_the_keyboard_after_a_click_on_the_title_bar(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let start = target("title-bar", port);
    let mut window = Window::open(start, cx).await;
    window.toggle_palette();
    window.click_tab(0);
    assert_eq!(window.shown_tab(), "127.0.0.1");
    window.choose("no such thing");
    assert_eq!(window.palette(), Some(Vec::new()));
    window.toggle_palette();
    assert_eq!(window.palette(), None);
    assert_eq!(window.terminal_focused(), Some(true));

    window.toggle_palette();
    window.click_tab(0);
    window.choose("snip");
    assert_eq!(window.palette(), None);
    assert_eq!(window.shown_area(), "Snippets");
    window.toggle_palette();
    assert!(window.palette().is_some());
}

#[gpui_kit::test]
async fn offers_the_hosts_behind_the_tabs(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let hosts = vec![host("plus-atlas", port), host("plus-harbor", port)];
    let mut window = Window::open_with(hosts, cx).await;
    window.resize(880., 540.);
    window.click("new-session");
    let names = ["plus-atlas", "plus-harbor", "Local shell"].map(str::to_owned);
    assert_eq!(window.palette(), Some(names.to_vec()));
    window.choose("harbor");
    assert_eq!(window.shown_tab(), "plus-harbor");

    for _ in 0..30 {
        window.sessions(|sessions, window, cx| {
            let session = sessions.active_terminal(cx).unwrap().session().unwrap();
            let host = session.read(cx).host().clone();
            sessions.open_another(&host, window, cx);
        });
    }
    let button = window.update(|window, _| window.find("new-session").bounds());
    assert!(button.right() <= px(880.));
    window.click("new-session");
    assert_eq!(window.palette(), Some(names.to_vec()));
    window.press("escape");
    assert_eq!(window.terminal_focused(), Some(true));
}

#[gpui_kit::test]
async fn tells_why_there_is_nothing_to_connect_to(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click("new-session");
    window.input("atlas");
    assert_eq!(window.palette(), Some(Vec::new()));
    let hint = "No hosts yet. Add the first one to connect to it.".to_owned();
    assert_eq!(window.label("nothing-found"), Some(hint));
}

#[gpui_kit::test]
async fn closes_a_tab_with_the_keys_of_the_system(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    for (os, keys) in [
        (OperatingSystem::Mac, "cmd-w"),
        (OperatingSystem::Windows, "ctrl-shift-w"),
        (OperatingSystem::Linux, "ctrl-shift-w"),
    ] {
        run_on(os, cx);
        let start = target("keys", port);
        let mut window = Window::open(start, cx).await;
        window.press("ctrl-w");
        assert_eq!(window.shown_tab(), "127.0.0.1", "on {os:?}");
        window.press(keys);
        assert_eq!(window.titles(), ["Vault"], "on {os:?}");
        // The Vault stays.
        window.press(keys);
        assert_eq!(window.titles(), ["Vault"], "on {os:?}");
        window.close();
        cx.update(|cx| cx.clear_key_bindings());
    }
}

#[gpui_kit::test]
async fn opens_with_the_keys_of_the_system(cx: &mut TestAppContext) {
    for (os, others) in [
        (OperatingSystem::Mac, ["ctrl-k", "ctrl-shift-k"]),
        (OperatingSystem::Windows, ["ctrl-k", "cmd-k"]),
        (OperatingSystem::Linux, ["ctrl-k", "cmd-k"]),
    ] {
        run_on(os, cx);
        let mut window = Window::open_with(Vec::new(), cx).await;
        for keys in others {
            window.press(keys);
            assert_eq!(window.palette(), None, "{keys} on {os:?}");
        }
        window.toggle_palette();
        window.choose("keys");
        assert_eq!(window.shown_area(), "Keys", "on {os:?}");
        window.close();
        cx.update(|cx| cx.clear_key_bindings());
    }
}

#[gpui_kit::test]
async fn shows_the_side_panel_with_the_keys_of_the_system(cx: &mut TestAppContext) {
    for (os, keys) in [
        (OperatingSystem::Mac, "cmd-b"),
        (OperatingSystem::Windows, "ctrl-shift-b"),
        (OperatingSystem::Linux, "ctrl-shift-b"),
    ] {
        run_on(os, cx);
        let mut window = Window::open_with(Vec::new(), cx).await;
        window.press("ctrl-b");
        assert!(window.label("side-panel").is_some(), "on {os:?}");
        window.press(keys);
        assert!(window.label("side-panel").is_none(), "on {os:?}");
        window.toggle_palette();
        window.choose("side panel");
        assert!(window.label("side-panel").is_some(), "on {os:?}");

        // Without a panel there is nothing to hide.
        window.click_area("Snippets");
        window.toggle_palette();
        assert!(!window.offers("Toggle side panel"), "on {os:?}");
        window.press("escape");
        window.press(keys);
        window.click_area("Hosts");
        assert!(window.label("side-panel").is_some(), "on {os:?}");
        window.close();
        cx.update(|cx| cx.clear_key_bindings());
    }
}

#[gpui_kit::test]
async fn opens_another_session_with_the_selected_host(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let hosts = vec![host("another-atlas", port), host("another-harbor", port)];
    let mut window = Window::open_with(hosts.clone(), cx).await;
    let select = |window: &mut Window, index: usize| {
        window.click_tab(0);
        let card = host_element_id(hosts[index].id);
        window.update(|window, cx| window.click(card, cx));
    };
    select(&mut window, 0);
    assert!(!window.is_there("open-another-session"));
    window.toggle_palette();
    assert!(!window.offers("Open another session"));
    window.choose("another-atlas");
    let before = SystemTime::now();
    window.click("open-another-session");
    assert!(window.last_used()[0] >= Some(before));
    let titles = ["Vault", "another-atlas", "another-atlas 2"];
    assert_eq!(window.titles(), titles);
    assert_eq!(window.shown_tab(), "another-atlas 2");
    assert_eq!(window.terminal_focused(), Some(true));

    select(&mut window, 1);
    assert!(!window.is_there("open-another-session"));
    select(&mut window, 0);
    window.click("open-another-session");
    assert_eq!(window.shown_tab(), "another-atlas 3");
    select(&mut window, 0);
    window.toggle_palette();
    window.choose("open another");
    assert_eq!(window.shown_tab(), "another-atlas 4");
}

#[gpui_kit::test]
async fn starts_and_stops_port_forwards(cx: &mut TestAppContext) {
    let host = LoginHost::new("palette-forwards", "a password");
    let port = free_port();
    let forwards = |atlas: &VaultHost| {
        vec![
            forward("invoices", atlas.id, local(port, "db.internal")),
            forward("nowhere", HostId::random(), local(port, "elsewhere")),
        ]
    };
    let mut window = forwards::open(&host, "a password", forwards, cx).await;
    window.click_area("Hosts");
    for text in ["invoi", "db.internal", &port.to_string()] {
        window.toggle_palette();
        window.input(text);
        let entries = window.palette().unwrap();
        assert!(
            entries.contains(&"invoices".to_owned()),
            "{text}: {entries:?}"
        );
        window.toggle_palette();
    }
    window.toggle_palette();
    window.input("atlas");
    let entries = ["atlas", "Browse files on atlas", "invoices"];
    assert_eq!(window.palette().unwrap()[..3], entries);
    window.press("down");
    window.press("down");
    window.press("enter");
    assert_eq!(window.shown_area(), "Hosts");
    window.click_area("Forwarding");
    wait_for(&mut window, "invoices", RUNNING);

    // The other one cannot start, so it is shown with the reason.
    window.click_area("Hosts");
    window.toggle_palette();
    window.choose("nowhere");
    assert_eq!(window.shown_area(), "Forwarding");
    let obstacle = window.label("start-obstacle").unwrap();
    assert_eq!(obstacle, "The host is no longer in the vault.");

    window.toggle_palette();
    window.choose("invoices");
    assert_eq!(state(&mut window, "invoices"), "Stopped");
    select(&mut window, "invoices");
    window.toggle_palette();
    window.choose("new port forward");
    assert_eq!(
        window.label("port-forward-form-title").unwrap(),
        "New port forward"
    );
}
