//! Several terminals in one tab.

mod support;

use cryterm_app::{PaneTarget, SessionState};
use cryterm_terminal::TerminalSize;
use cryterm_vault::Side;
use gpui_kit::{Bounds, Pixels, TestAppContext, point, px};
use support::{
    login_host::LoginHost,
    session::{Keys, Window},
    vault_host::VaultHost,
};

const PASSWORD: &str = "secret";

const SPLIT_RIGHT: Keys = ("cmd-d", "ctrl-shift-d");
const SPLIT_BELOW: Keys = ("cmd-shift-d", "ctrl-shift-e");

/// Hosts with these names that all take [`PASSWORD`].
fn start<const N: usize>(test: &str, names: [&str; N]) -> [(LoginHost, VaultHost); N] {
    names.map(|name| {
        let host = LoginHost::new(&format!("splits-{test}-{name}"), PASSWORD);
        let target = host.target(name);
        (host, target)
    })
}

async fn open<'a, const N: usize>(
    hosts: &[(LoginHost, VaultHost); N],
    cx: &'a mut TestAppContext,
) -> Window<'a> {
    let targets = hosts.iter().map(|(_, target)| target.clone());
    let mut window = Window::open_with(targets.collect(), cx).await;
    let first = &hosts[0].1;
    window.sessions(|sessions, window, cx| sessions.open_another(first, window, cx));
    log_in(&mut window);
    window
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

/// Presses the keys and connects the new terminal to this Host.
fn split(window: &mut Window, keys: Keys, host: &str) {
    window.press_keys(keys);
    assert!(window.palette().is_some(), "{keys:?} offers nothing");
    window.choose(host);
    log_in(window);
}

fn names(window: &mut Window) -> Vec<String> {
    window.panes().into_iter().map(|(name, _)| name).collect()
}

fn place(window: &mut Window, name: &str) -> Bounds<Pixels> {
    let panes = window.panes();
    let pane = panes.iter().find(|(other, _)| other == name);
    pane.unwrap_or_else(|| panic!("no {name} in {panes:?}")).1
}

#[gpui_kit::test]
async fn splits_a_tab_and_types_only_into_the_active_terminal(cx: &mut TestAppContext) {
    let hosts = start("typing", ["atlas", "harbor", "delta"]);
    let mut window = open(&hosts, cx).await;
    split(&mut window, SPLIT_RIGHT, "harbor");
    split(&mut window, SPLIT_BELOW, "delta");
    assert_eq!(names(&mut window), ["atlas", "harbor", "delta"]);
    assert_eq!(window.titles(), ["Vault", "atlas · harbor · delta"]);

    let atlas = place(&mut window, "atlas");
    let harbor = place(&mut window, "harbor");
    let delta = place(&mut window, "delta");
    assert_eq!(atlas.right(), harbor.left());
    assert_eq!(harbor.bottom(), delta.top());
    assert_eq!(delta.left(), harbor.left());
    assert_eq!(delta.bottom(), atlas.bottom());

    window.input("only delta");
    window.click_pane("atlas");
    window.input("only atlas");
    for ((host, _), typed) in hosts.iter().zip(["only atlas", "", "only delta"]) {
        window.wait_until("the host has it", |_| host.typed() == typed);
    }
}

/// The Host may have a Session already, and may also be typed in.
#[gpui_kit::test]
async fn offers_for_a_split_what_a_new_session_offers(cx: &mut TestAppContext) {
    let hosts = start("offer", ["atlas"]);
    let mut window = open(&hosts, cx).await;
    window.press_keys(SPLIT_RIGHT);
    let offered = window.palette();
    window.press("escape");
    window.click("new-session");
    assert_eq!(window.palette(), offered);
    window.press("escape");

    split(&mut window, SPLIT_RIGHT, "atlas");
    split(
        &mut window,
        SPLIT_BELOW,
        &format!("bob@127.0.0.1:{}", hosts[0].0.port()),
    );
    assert_eq!(names(&mut window), ["atlas", "atlas 2", "127.0.0.1"]);
    assert_eq!(window.titles().len(), 2);
}

#[gpui_kit::test]
async fn tells_every_host_its_part_of_a_moved_divider(cx: &mut TestAppContext) {
    let hosts = start("divider", ["atlas", "harbor"]);
    let mut window = open(&hosts, cx).await;
    split(&mut window, SPLIT_RIGHT, "harbor");
    let before = place(&mut window, "atlas");
    let divider = point(before.right(), before.center().y);
    window.drag(divider, divider + point(px(-150.), px(0.)));

    let atlas = place(&mut window, "atlas");
    let harbor = place(&mut window, "harbor");
    assert!((atlas.size.width - before.size.width + px(150.)).abs() < px(3.));
    assert_eq!(atlas.right(), harbor.left());
    assert_hosts_know_the_sizes(&mut window, &hosts);

    let ratio = atlas.size.width / harbor.size.width;
    window.resize(1000., 600.);
    let atlas = place(&mut window, "atlas");
    let harbor = place(&mut window, "harbor");
    assert!((atlas.size.width / harbor.size.width - ratio).abs() < 0.01);
    assert_hosts_know_the_sizes(&mut window, &hosts);

    // It stops where the terminal would get too small.
    let divider = point(atlas.right(), atlas.center().y);
    window.drag(divider, point(atlas.left(), atlas.center().y));
    let atlas = place(&mut window, "atlas");
    assert!((atlas.size.width - px(200.)).abs() < px(2.), "{atlas:?}");
}

/// The Hosts are those of the terminals in the tab, in the same order.
fn assert_hosts_know_the_sizes<const N: usize>(
    window: &mut Window,
    hosts: &[(LoginHost, VaultHost); N],
) {
    let sizes = window.sessions(|sessions, _, cx| {
        let terminals = sessions.terminals(cx);
        let sizes = terminals.map(|terminal| terminal.terminal(cx).read(cx).size());
        sizes.collect::<Vec<_>>()
    });
    for ((host, _), TerminalSize { columns, rows, .. }) in hosts.iter().zip(sizes) {
        window.wait_until("the host knows its size", |_| {
            host.size() == (columns.into(), rows.into())
        });
    }
}

#[gpui_kit::test]
async fn drops_a_tab_beside_a_terminal(cx: &mut TestAppContext) {
    let hosts = start("drop", ["atlas", "harbor", "delta"]);
    let mut window = open(&hosts, cx).await;
    for (_, target) in &hosts[1..] {
        window.sessions(|sessions, window, cx| sessions.open_another(target, window, cx));
        log_in(&mut window);
    }
    window.click_tab(1);

    // On the bar, it only changes the order.
    window.drag_tab(2, 3);
    assert_eq!(window.titles(), ["Vault", "atlas", "delta", "harbor"]);

    let atlas = place(&mut window, "atlas");
    window.start_dragging_tab(2);
    window.move_dragged(point(atlas.left() + px(30.), atlas.center().y));
    let mark = window.bounds("drop-place");
    assert_eq!(mark.left(), atlas.left());
    assert_eq!(mark.size.width, atlas.size.width / 2.);
    window.release_mouse();
    assert_eq!(window.titles(), ["Vault", "delta · atlas", "harbor"]);
    assert_eq!(
        place(&mut window, "atlas").size,
        place(&mut window, "delta").size
    );

    // All terminals of the tab move, and the others make room for them.
    window.click_tab(2);
    let harbor = place(&mut window, "harbor");
    window.start_dragging_tab(1);
    window.move_dragged(point(harbor.center().x, harbor.bottom() - px(30.)));
    window.release_mouse();
    assert_eq!(window.titles(), ["Vault", "harbor · delta · atlas"]);
    let states = window.sessions(|sessions, _, cx| sessions.live(cx).count());
    assert_eq!(states, 3);

    // The one that was active there is active now.
    window.input("to delta");
    window.wait_until("the host has it", |_| hosts[2].0.typed() == "to delta");
}

#[gpui_kit::test]
async fn forgets_a_dragged_tab_when_the_vault_locks(cx: &mut TestAppContext) {
    let hosts = start("lock", ["atlas", "harbor"]);
    let mut window = open(&hosts, cx).await;
    window.sessions(|sessions, window, cx| sessions.open_another(&hosts[1].1, window, cx));
    log_in(&mut window);
    let harbor = place(&mut window, "harbor");
    window.start_dragging_tab(1);
    window.move_dragged(harbor.center());
    window.press_lock();
    assert!(!window.is_dragging());
    window.release_mouse();
    window.unlock();
    assert_eq!(window.titles(), ["Vault", "atlas", "harbor"]);
    assert!(!window.is_there("drop-place"));
}

#[gpui_kit::test]
async fn closes_one_terminal_after_the_other(cx: &mut TestAppContext) {
    let hosts = start("close", ["atlas", "harbor", "delta"]);
    let mut window = open(&hosts, cx).await;
    split(&mut window, SPLIT_RIGHT, "harbor");
    split(&mut window, SPLIT_BELOW, "delta");

    window.press_shortcut("w");
    assert_eq!(names(&mut window), ["atlas", "harbor"]);
    assert_eq!(window.terminal_focused(), Some(true));
    // The one that has got the room.
    window.input("to harbor");
    window.wait_until("the host has it", |_| hosts[1].0.typed() == "to harbor");
    window.press_shortcut("w");
    assert_eq!(names(&mut window), ["atlas"]);
    window.press_shortcut("w");
    assert_eq!(window.titles(), ["Vault"]);
}

#[gpui_kit::test]
async fn asks_before_closing_a_tab_with_several_sessions(cx: &mut TestAppContext) {
    let hosts = start("ask", ["atlas", "harbor"]);
    let mut window = open(&hosts, cx).await;
    split(&mut window, SPLIT_RIGHT, "harbor");
    window.close_tab(1);
    assert_eq!(window.dialogs(), ["Close 2 sessions?"]);
    window.click("answer-no");
    window.middle_click_tab(1);
    assert_eq!(window.dialogs(), ["Close 2 sessions?"]);
    window.click("answer-no");
    assert_eq!(names(&mut window), ["atlas", "harbor"]);

    window.toggle_palette();
    window.choose("Close tab");
    window.click("answer-yes");
    assert_eq!(window.titles(), ["Vault"]);
}

/// ```text
/// atlas  | harbor
///        |-------------
///        | delta | echo
/// ```
#[gpui_kit::test]
async fn goes_to_the_neighbour_that_the_user_sees(cx: &mut TestAppContext) {
    let hosts = start("arrows", ["atlas", "harbor", "delta", "echo"]);
    let mut window = open(&hosts, cx).await;
    split(&mut window, SPLIT_RIGHT, "harbor");
    split(&mut window, SPLIT_BELOW, "delta");
    split(&mut window, SPLIT_RIGHT, "echo");
    for (key, name) in [
        ("left", "delta"),
        ("left", "atlas"),
        // Its cursor is at the top.
        ("right", "harbor"),
        ("up", "harbor"),
        ("right", "harbor"),
        ("down", "delta"),
        ("right", "echo"),
        ("down", "echo"),
        ("up", "harbor"),
    ] {
        let (mac, other) = (format!("cmd-alt-{key}"), format!("ctrl-shift-{key}"));
        window.press_keys((&mac, &other));
        assert_eq!(window.active_pane(), name, "after {key}");
        assert_eq!(window.terminal_focused(), Some(true));
    }
}

#[gpui_kit::test]
async fn keeps_nine_terminals_apart_in_the_smallest_window(cx: &mut TestAppContext) {
    let hosts = start("nine", ["atlas"]);
    let mut window = open(&hosts, cx).await;
    window.resize(1600., 900.);
    let split = |window: &mut Window, side| {
        window.sessions(|sessions, window, cx| {
            let target = PaneTarget::Host(Box::new((*hosts[0].1).clone()));
            sessions.split(side, target, window, cx);
        });
        log_in(window);
    };
    // Three rows of three.
    split(&mut window, Side::Below);
    split(&mut window, Side::Below);
    for row in ["atlas", "atlas 2", "atlas 3"] {
        window.click_pane(row);
        split(&mut window, Side::Right);
        split(&mut window, Side::Right);
    }
    window.resize(880., 540.);
    let panes = window.panes();
    assert_eq!(panes.len(), 9);
    for (index, (name, place)) in panes.iter().enumerate() {
        assert!(place.size.height > px(100.) && place.size.width > px(90.));
        for (other, other_place) in &panes[index + 1..] {
            let common = place.intersect(other_place).size;
            let overlap = common.width > px(1.) && common.height > px(1.);
            assert!(!overlap, "{name} and {other}: {place:?} {other_place:?}");
        }
    }
    for (name, _) in &panes {
        window.click_pane(name);
        assert_eq!(window.active_pane(), *name);
        window.click_in_pane(name, "terminal-menu");
        assert!(window.is_there("popup-menu"));
        window.press("escape");
        assert_eq!(window.terminal_focused(), Some(true));
    }
    // There is no room for another.
    window.press_keys(SPLIT_RIGHT);
    assert_eq!(window.palette(), None);
}

#[gpui_kit::test]
async fn asks_about_one_unknown_host_after_the_other(cx: &mut TestAppContext) {
    let hosts = start("questions", ["atlas", "harbor"]);
    let targets = hosts.iter().map(|(_, target)| target.clone());
    let mut window = Window::open_with(targets.collect(), cx).await;
    window.sessions(|sessions, window, cx| sessions.open_another(&hosts[0].1, window, cx));
    window.look_at_shown();
    window.draw();
    window.sessions(|sessions, window, cx| {
        let target = PaneTarget::Host(Box::new((*hosts[1].1).clone()));
        sessions.split(Side::Right, target, window, cx);
    });
    for (index, name) in ["atlas", "harbor"].into_iter().enumerate() {
        window.look_at_pane(index);
        window.wait_for_state(SessionState::AwaitingHostKey);
        assert_eq!(names(&mut window)[index], name);
    }
    let port = |window: &mut Window| window.label("host-key").unwrap();
    let first = port(&mut window);
    window.click("reject-host-key");
    window.wait_until("the other question comes", |window| {
        window.label("host-key").is_some_and(|text| text != first)
    });
    window.click("accept-host-key");
    window.wait_until("both go on", |window| {
        window.tabs()[1].1.as_deref() == Some("Needs an answer") && !window.asks_for_host_key()
    });
    // Only the trusted one asks for a password.
    assert_eq!(hosts[0].0.received().len() + hosts[1].0.received().len(), 0);
    window.input(PASSWORD);
    window.press("enter");
    window.wait_until("one is connected", |window| {
        window.sessions(|sessions, _, cx| sessions.live(cx).count()) == 1
    });
    let received = hosts.each_ref().map(|(host, _)| host.received().len());
    assert_eq!(received.iter().sum::<usize>(), 1);
}

#[gpui_kit::test]
async fn moves_a_terminal_to_a_tab_of_its_own(cx: &mut TestAppContext) {
    let hosts = start("move", ["atlas", "harbor"]);
    let mut window = open(&hosts, cx).await;
    split(&mut window, SPLIT_RIGHT, "harbor");
    window.click_in_pane("atlas", "terminal-menu");
    window.choose_in_menu("Move to new tab");
    assert_eq!(window.titles(), ["Vault", "harbor", "atlas"]);
    assert_eq!(window.shown_tab(), "atlas");
    assert_eq!(
        window.sessions(|sessions, _, cx| sessions.live(cx).count()),
        2
    );
    window.input("to atlas");
    window.wait_until("the host has it", |_| hosts[0].0.typed() == "to atlas");
    assert_eq!(hosts[1].0.typed(), "");
}
