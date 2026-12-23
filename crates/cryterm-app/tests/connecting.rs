//! What happens before a Host has answered, against ports on this machine.

mod support;

use std::{
    io::Read,
    net::{TcpListener, TcpStream},
    thread,
    time::{Duration, Instant},
};

use cryterm_app::{Host, SessionState};
use cryterm_ssh::EndReason;
use gpui_kit::{Role, TestAppContext, test::TestWindowExt};
use support::{network::silent_host, session::Window, target};

/// Hosts with these names, which all have the same address.
fn hosts<const N: usize>(names: [&str; N], port: u16) -> [Host; N] {
    names.map(|name| Host {
        name: name.to_owned(),
        ..target(name, port).into()
    })
}

#[gpui_kit::test]
async fn tells_when_nothing_answers(cx: &mut TestAppContext) {
    // Nothing has listened on this port since the days of tcpmux.
    let mut window = Window::open(target("unreachable", 1), cx).await;
    window.wait_for_end(EndReason::Unreachable);
    let notice = "Cannot reach an SSH server at 127.0.0.1, port 1.".to_owned();
    assert_eq!(window.label("session-notice"), Some(notice));
}

#[gpui_kit::test]
async fn reconnects_on_request(cx: &mut TestAppContext) {
    let (listener, port) = silent_host();
    let mut window = Window::open(target("reconnect", port), cx).await;
    // Hangs up at once.
    drop(accept(&listener));
    window.wait_for_end(EndReason::Unreachable);

    window.click("reconnect");
    let _connection = accept(&listener);
    assert_eq!(window.state(), SessionState::Connecting);
    assert_eq!(window.label("session-notice"), None);
}

#[gpui_kit::test]
async fn gives_up_on_a_host_that_does_not_answer(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let mut target = target("silent", port);
    target.timings.connect_timeout = Duration::from_millis(200);
    let mut window = Window::open(target, cx).await;
    window.wait_for_end(EndReason::TimedOut);
    let notice = "The host did not answer in time.".to_owned();
    assert_eq!(window.label("session-notice"), Some(notice));
}

#[gpui_kit::test]
async fn can_be_cancelled(cx: &mut TestAppContext) {
    let (listener, port) = silent_host();
    let mut window = Window::open(target("cancelled", port), cx).await;
    let mut connection = accept(&listener);
    window.click("cancel-connecting");
    window.wait_for_end(EndReason::ClosedByUser);
    assert_disconnected(&mut connection);
}

#[gpui_kit::test]
async fn closing_the_window_ends_the_attempt(cx: &mut TestAppContext) {
    let (listener, port) = silent_host();
    let window = Window::open(target("closed", port), cx).await;
    let mut connection = accept(&listener);
    window.close();
    assert_disconnected(&mut connection);
}

/// The next connection, which has to come soon.
#[track_caller]
fn accept(listener: &TcpListener) -> TcpStream {
    let started = Instant::now();
    listener.set_nonblocking(true).unwrap();
    loop {
        if let Ok((connection, _)) = listener.accept() {
            // Windows and macOS hand the mode down.
            connection.set_nonblocking(false).unwrap();
            return connection;
        }
        assert!(started.elapsed() < Duration::from_secs(5), "no connection");
        thread::sleep(Duration::from_millis(5));
    }
}

/// Reads until the app has hung up, but not forever.
#[track_caller]
fn assert_disconnected(connection: &mut TcpStream) {
    connection
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut received = Vec::new();
    let result = connection.read_to_end(&mut received);
    assert!(result.is_ok(), "still connected: {result:?}");
}

#[gpui_kit::test]
async fn shows_the_session_of_the_start_arguments_in_a_tab(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let mut window = Window::open(target("start", port), cx).await;
    let connecting = Some("Connecting…".to_owned());
    let tabs = [
        ("Vault".to_owned(), None),
        ("127.0.0.1".to_owned(), connecting),
    ];
    assert_eq!(window.tabs(), tabs);
    assert_eq!(window.shown_tab(), "127.0.0.1");
    assert_eq!(window.terminal_focused(), Some(true));

    window.click_tab(0);
    assert_eq!(window.shown_tab(), "Vault");
    assert_eq!(window.tabs(), tabs);
    assert_eq!(window.label("no-hosts"), Some("No hosts yet".to_owned()));
    assert_eq!(window.terminal_focused(), None);

    window.click_tab(1);
    assert_eq!(window.shown_tab(), "127.0.0.1");
    assert_eq!(window.terminal_focused(), Some(true));
}

#[gpui_kit::test]
async fn opens_one_tab_for_every_host(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let hosts = hosts(["atlas", "harbor"], port);
    let mut window = Window::open_with(hosts.to_vec(), None, cx).await;
    for (host, shown) in [(0, "atlas"), (1, "harbor"), (0, "atlas")] {
        window.sessions(|sessions, window, cx| sessions.connect(&hosts[host], window, cx));
        assert_eq!(window.shown_tab(), shown);
    }
    assert_eq!(window.titles(), ["Vault", "atlas", "harbor"]);
}

/// The terminal is not drawn meanwhile, so it cannot follow the window.
#[gpui_kit::test]
async fn fits_the_terminal_when_its_tab_is_shown_again(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let mut window = Window::open(target("resized", port), cx).await;
    let before = window.size();
    window.click_tab(0);
    window.resize(900., 600.);
    assert_eq!(window.size(), before);
    window.click_tab(1);
    let after = window.size();
    assert!(after.columns < before.columns && after.rows < before.rows);
}

#[gpui_kit::test]
async fn numbers_the_sessions_of_a_host(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let [atlas, harbor] = hosts(["numbered-atlas", "numbered-harbor"], port);
    let mut window = Window::open_with(Vec::new(), None, cx).await;
    for host in [&atlas, &atlas, &harbor, &atlas] {
        window.sessions(|sessions, window, cx| sessions.open_another(host, window, cx));
    }
    let titles = [
        "Vault",
        "numbered-atlas",
        "numbered-atlas 2",
        "numbered-harbor",
        "numbered-atlas 3",
    ];
    assert_eq!(window.titles(), titles);
    assert_eq!(window.shown_tab(), "numbered-atlas 3");

    // The others keep their numbers, and the next one fills the gap.
    window.close_tab(2);
    window.sessions(|sessions, window, cx| sessions.open_another(&atlas, window, cx));
    let titles = [
        "Vault",
        "numbered-atlas",
        "numbered-harbor",
        "numbered-atlas 3",
        "numbered-atlas 2",
    ];
    assert_eq!(window.titles(), titles);
}

#[gpui_kit::test]
async fn closes_a_tab_and_shows_its_neighbour(cx: &mut TestAppContext) {
    let (listener, port) = silent_host();
    let hosts = hosts(["close-a", "close-b", "close-c", "close-d"], port);
    let mut window = Window::open_with(Vec::new(), None, cx).await;
    let mut connections = Vec::new();
    for host in &hosts {
        window.sessions(|sessions, window, cx| sessions.connect(host, window, cx));
        connections.push(accept(&listener));
    }

    // One that is not shown.
    window.close_tab(1);
    assert_disconnected(&mut connections[0]);
    assert_eq!(window.shown_tab(), "close-d");
    assert_eq!(window.terminal_focused(), Some(true));

    window.click_tab(2);
    window.close_tab(2);
    assert_disconnected(&mut connections[2]);
    assert_eq!(window.titles(), ["Vault", "close-b", "close-d"]);
    assert_eq!(window.shown_tab(), "close-d");
    assert_eq!(window.terminal_focused(), Some(true));

    window.middle_click_tab(2);
    assert_disconnected(&mut connections[3]);
    assert_eq!(window.shown_tab(), "close-b");

    window.close_tab(1);
    assert_disconnected(&mut connections[1]);
    assert_eq!(window.shown_tab(), "Vault");
    window.middle_click_tab(0);
    assert_eq!(window.titles(), ["Vault"]);
}

#[gpui_kit::test]
async fn sorts_tabs_but_never_the_vault(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let hosts = hosts(["sort-a", "sort-b", "sort-c"], port);
    let mut window = Window::open_with(Vec::new(), None, cx).await;
    for host in &hosts {
        window.sessions(|sessions, window, cx| sessions.connect(host, window, cx));
    }

    window.drag_tab(1, 3);
    assert_eq!(window.titles(), ["Vault", "sort-b", "sort-c", "sort-a"]);
    assert_eq!(window.shown_tab(), "sort-c");
    assert_eq!(window.terminal_focused(), Some(true));

    window.drag_tab(0, 2);
    assert_eq!(window.titles(), ["Vault", "sort-b", "sort-c", "sort-a"]);
    for (from, to, titles) in [
        (0, 2, ["Vault", "sort-b", "sort-c", "sort-a"]),
        (3, 0, ["Vault", "sort-a", "sort-b", "sort-c"]),
        (1, 2, ["Vault", "sort-b", "sort-a", "sort-c"]),
    ] {
        window.sessions(|sessions, _, cx| sessions.reorder(from, to, cx));
        assert_eq!(window.titles(), titles);
    }
}

#[gpui_kit::test]
async fn connects_in_the_tab_that_the_user_has_looked_at_last(cx: &mut TestAppContext) {
    let (listener, port) = silent_host();
    let [host] = hosts(["again"], port);
    let mut window = Window::open_with(Vec::new(), None, cx).await;
    let mut connections = Vec::new();
    for _ in 0..3 {
        window.sessions(|sessions, window, cx| sessions.open_another(&host, window, cx));
        connections.push(accept(&listener));
    }
    let connect = |window: &mut Window| {
        window.sessions(|sessions, window, cx| sessions.connect(&host, window, cx));
        window.shown_tab()
    };
    window.click_tab(2);
    window.click_tab(0);
    assert_eq!(connect(&mut window), "again 2");

    // One that has ended does not count as long as another goes on.
    window.look_at(2);
    drop(connections.remove(1));
    window.wait_for_end(EndReason::Unreachable);
    window.click_tab(0);
    assert_eq!(connect(&mut window), "again 3");

    for position in [1, 3] {
        drop(connections.remove(0));
        window.look_at(position);
        window.wait_for_end(EndReason::Unreachable);
    }
    window.click_tab(0);
    assert_eq!(connect(&mut window), "again 3");
    assert_eq!(window.titles(), ["Vault", "again", "again 2", "again 3"]);
    assert_eq!(window.state(), SessionState::Connecting);
    let _connection = accept(&listener);
}

#[gpui_kit::test]
async fn keeps_the_vault_in_reach_of_thirty_tabs(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let [host] = hosts(["crowded"], port);
    let mut window = Window::open_with(Vec::new(), None, cx).await;
    window.resize(880., 540.);
    for _ in 0..30 {
        window.sessions(|sessions, window, cx| sessions.open_another(&host, window, cx));
    }
    assert_eq!(window.titles().len(), 31);
    assert!(window.tab_fits(0) && window.tab_fits(30) && !window.tab_fits(1));

    window.click_tab(0);
    assert_eq!(window.shown_tab(), "Vault");
    window.scroll_tabs(30, 10_000.);
    assert!(window.tab_fits(0) && window.tab_fits(1) && !window.tab_fits(30));
    window.click_tab(1);
    assert_eq!(window.shown_tab(), "crowded");
}

#[gpui_kit::test]
async fn shortens_a_long_title_but_tells_it_in_full(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let [short, mut long] = hosts(["short", "long"], port);
    long.name = "atlas-".repeat(50);
    let mut window = Window::open_with(Vec::new(), None, cx).await;
    window.resize(880., 540.);
    for host in [&long, &short] {
        window.sessions(|sessions, window, cx| sessions.open_another(host, window, cx));
    }
    assert!(window.tab_fits(1) && window.tab_fits(2));
    assert_eq!(window.titles(), ["Vault", &long.name, "short"]);
    assert_eq!(window.tooltip_of_tab(1), Some(long.name));

    // The button is still there.
    window.close_tab(1);
    assert_eq!(window.titles(), ["Vault", "short"]);
}

/// What the user types next is meant for the terminal in view.
#[gpui_kit::test]
async fn leaves_the_keyboard_to_the_terminal_until_another_tab_is_shown(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let hosts = hosts(["press-a", "press-b"], port);
    let mut window = Window::open_with(Vec::new(), None, cx).await;
    for host in &hosts {
        window.sessions(|sessions, window, cx| sessions.connect(host, window, cx));
    }
    window.draw();
    for (bar, tab) in [("window-tabs", 0_usize), ("vault-tab", 0)] {
        window.update(|window, cx| {
            let from = window.within(bar).find(tab).bounds().center();
            let terminal = window.find("terminal").bounds().center();
            window.drag(from, terminal, cx);
        });
        assert_eq!(window.terminal_focused(), Some(true), "dragged in {bar}");
        window.update(|window, cx| window.within(bar).right_click(tab, cx));
        assert_eq!(
            window.terminal_focused(),
            Some(true),
            "right click in {bar}"
        );
        assert_eq!(window.shown_tab(), "press-b");
    }

    // The keyboard still leads to the tabs.
    let tab_focused = |window: &mut Window| {
        let tabs = window.elements(Role::Tab);
        let tab = tabs.into_iter().find(|tab| tab.focused() == Some(true));
        tab.map(|tab| tab.label().unwrap().to_owned())
    };
    window.wait_until("a tab has the keyboard", |window| {
        window.press("shift-tab");
        tab_focused(window).as_deref() == Some("press-b")
    });
    window.press("left");
    window.press("enter");
    assert_eq!(window.shown_tab(), "press-a");
    assert_eq!(window.terminal_focused(), Some(true));
}

#[gpui_kit::test]
async fn leads_through_the_vault_by_keyboard_after_leaving_a_terminal(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let leave: [fn(&mut Window); 2] = [
        |window| window.click_tab(0),
        |window| {
            window.toggle_palette();
            window.choose("hosts");
        },
    ];
    let mut window = Window::open(target("leave", port), cx).await;
    for leave in leave {
        window.click_tab(1);
        assert_eq!(window.terminal_focused(), Some(true));
        leave(&mut window);
        assert_eq!(window.shown_tab(), "Vault");
        window.press("tab");
        let focused = window.elements(Role::Tab)[0].focused();
        assert_eq!(focused, Some(true));
    }
}
