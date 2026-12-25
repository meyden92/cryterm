//! Several terminals in one tab.

mod support;

use cryterm_app::{PaneTarget, SessionState};
use cryterm_vault::Side;
use gpui_kit::{InputEvent, MouseButton, MouseMoveEvent, Pixels, TestAppContext, point, px};
use support::{
    session::Window,
    splits::{
        PASSWORD, SPLIT_BELOW, SPLIT_RIGHT, assert_hosts_know_the_sizes, log_in, names, open,
        place, split, start,
    },
    test_host::TestHost,
};

#[gpui_kit::test]
async fn splits_a_tab_and_types_only_into_the_active_terminal(cx: &mut TestAppContext) {
    let hosts = start("splits-typing", ["atlas", "harbor", "delta"]);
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
    let hosts = start("splits-offer", ["atlas"]);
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
    let hosts = start("splits-divider", ["atlas", "harbor"]);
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

#[gpui_kit::test]
async fn survives_that_a_dragged_divider_goes_away(cx: &mut TestAppContext) {
    let hosts = start("splits-divider-gone", ["atlas", "harbor", "delta"]);
    let mut window = open(&hosts, cx).await;
    split(&mut window, SPLIT_RIGHT, "harbor");
    split(&mut window, SPLIT_RIGHT, "delta");
    let harbor = place(&mut window, "harbor");
    window.start_dragging(point(harbor.right(), harbor.center().y));
    // Its shell may end just now.
    window.press_shortcut("w");
    window.move_dragged(harbor.center());
    window.release_mouse();
    assert_eq!(names(&mut window), ["atlas", "harbor"]);
}

/// ```text
/// atlas | harbor | delta
///                |======
///                | gamma
/// ```
#[gpui_kit::test]
async fn survives_a_moved_divider_right_after_a_terminal_goes(cx: &mut TestAppContext) {
    let hosts = start("splits-divider-late", ["atlas", "harbor", "delta", "gamma"]);
    let mut window = open(&hosts, cx).await;
    split(&mut window, SPLIT_RIGHT, "harbor");
    split(&mut window, SPLIT_RIGHT, "delta");
    split(&mut window, SPLIT_BELOW, "gamma");
    let delta = place(&mut window, "delta");
    window.start_dragging(point(delta.center().x, delta.bottom()));
    // Nothing is drawn in between.
    window.sessions(|sessions, window, cx| {
        let first = sessions.terminals(cx).next().unwrap().id();
        sessions.close_terminal(first, window, cx);
        let moved = MouseMoveEvent {
            position: delta.center(),
            pressed_button: Some(MouseButton::Left),
            ..Default::default()
        };
        window.dispatch_event(moved.to_platform_input(), cx);
    });
    window.release_mouse();
    assert_eq!(names(&mut window), ["harbor", "delta", "gamma"]);
}

#[gpui_kit::test]
async fn drops_a_tab_beside_a_terminal(cx: &mut TestAppContext) {
    let hosts = start("splits-drop", ["atlas", "harbor", "delta"]);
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
async fn puts_a_tab_and_the_one_it_is_dropped_on_together(cx: &mut TestAppContext) {
    let hosts = start("splits-onto", ["atlas", "harbor", "delta"]);
    let mut window = open(&hosts, cx).await;
    for (_, target) in &hosts[1..] {
        window.sessions(|sessions, window, cx| sessions.open_another(target, window, cx));
        log_in(&mut window);
    }

    // The shown one, and one that is not shown. A mark shows where it will go.
    let atlas = window.tab_bounds(1);
    window.start_dragging_tab(3);
    window.move_dragged(atlas.center());
    let is_near = |a: Pixels, b: Pixels| (a - b).abs() < px(1.);
    let mark = window.bounds("tab-drop-place");
    assert!(is_near(mark.left(), atlas.left()) && is_near(mark.right(), atlas.right()));
    window.move_dragged(point(atlas.left() + px(4.), atlas.center().y));
    let mark = window.bounds("tab-drop-place");
    assert!(is_near(mark.left(), atlas.left()) && mark.size.width == px(2.));
    window.move_dragged(atlas.center() + point(px(0.), px(200.)));
    assert!(!window.is_there("tab-drop-place"));
    window.release_mouse();
    window.drag_tab_to(3, 1, 0.3);
    assert_eq!(window.titles(), ["Vault", "atlas · delta", "harbor"]);
    let (atlas, delta) = (place(&mut window, "atlas"), place(&mut window, "delta"));
    assert_eq!(atlas.right(), delta.left());
    assert_eq!(atlas.size, delta.size);
    window.click_tab(0);
    window.drag_tab_to(1, 2, 0.7);
    assert_eq!(window.titles(), ["Vault", "harbor · atlas · delta"]);
    let live = window.sessions(|sessions, _, cx| sessions.live(cx).count());
    assert_eq!(live, 3);

    // The one that was active in the dragged tab is active now.
    window.input("to delta");
    window.wait_until("the host has it", |_| hosts[2].0.typed() == "to delta");
}

/// The hand often moves a little during a click, which is a drag that ends at once.
#[gpui_kit::test]
async fn keeps_a_tab_that_the_user_only_nudges(cx: &mut TestAppContext) {
    let hosts = start("splits-nudge", ["atlas", "harbor"]);
    let mut window = open(&hosts, cx).await;
    window.sessions(|sessions, window, cx| sessions.open_another(&hosts[1].1, window, cx));
    log_in(&mut window);
    let center = window.tab_bounds(1).center();
    // Another tab was above it, but went nowhere.
    window.start_dragging_tab(2);
    window.move_dragged(center);
    window.press_lock();
    window.release_mouse();
    window.unlock();
    assert!(!window.is_there("tab-drop-place"));
    window.press_mouse();
    window.move_dragged(center + point(px(5.), px(0.)));
    assert!(window.is_dragging());
    window.release_mouse();
    assert_eq!(window.titles(), ["Vault", "atlas", "harbor"]);
}

/// The settings have no side panel, but the terminals will have one beside them.
#[gpui_kit::test]
async fn puts_a_tab_below_where_the_right_has_no_room(cx: &mut TestAppContext) {
    let hosts = start("splits-onto-below", ["atlas", "harbor", "delta"]);
    let mut window = open(&hosts, cx).await;
    split(&mut window, SPLIT_RIGHT, "harbor");
    window.sessions(|sessions, window, cx| sessions.open_another(&hosts[2].1, window, cx));
    log_in(&mut window);
    window.click_tab(0);
    window.click_area("Settings");
    window.resize(1000., 700.);
    assert!(!window.is_there("side-panel"));
    window.drag_tab_to(2, 1, 0.5);
    assert_eq!(window.titles(), ["Vault", "atlas · harbor · delta"]);
    let (harbor, delta) = (place(&mut window, "harbor"), place(&mut window, "delta"));
    assert_eq!(harbor.bottom(), delta.top());
    assert_eq!(harbor.size, delta.size);
}

#[gpui_kit::test]
async fn marks_no_tab_that_moves_below_the_pointer(cx: &mut TestAppContext) {
    let hosts = start("splits-moved", ["atlas", "harbor", "delta"]);
    let mut window = open(&hosts, cx).await;
    for (_, target) in &hosts[1..] {
        window.sessions(|sessions, window, cx| sessions.open_another(target, window, cx));
        log_in(&mut window);
    }
    window.click_tab(1);
    let atlas = window.tab_bounds(1).center();
    window.start_dragging_tab(3);
    window.move_dragged(atlas);
    assert!(window.is_there("tab-drop-place"));
    // Its shell may end just now.
    window.press_shortcut("w");
    assert_eq!(window.titles(), ["Vault", "harbor", "delta"]);
    assert!(!window.is_there("tab-drop-place"));
    window.release_mouse();
    assert_eq!(window.titles(), ["Vault", "harbor", "delta"]);
}

#[gpui_kit::test]
async fn sorts_tabs_that_are_dropped_on_an_edge_or_on_themselves(cx: &mut TestAppContext) {
    let hosts = start("splits-edge", ["atlas", "harbor"]);
    let mut window = open(&hosts, cx).await;
    window.sessions(|sessions, window, cx| sessions.open_another(&hosts[1].1, window, cx));
    log_in(&mut window);
    window.drag_tab_to(2, 1, 0.2);
    assert_eq!(window.titles(), ["Vault", "harbor", "atlas"]);
    window.drag_tab_to(1, 2, 0.8);
    assert_eq!(window.titles(), ["Vault", "atlas", "harbor"]);
    window.drag_tab_to(1, 1, 0.6);
    assert_eq!(window.titles(), ["Vault", "atlas", "harbor"]);
}

#[gpui_kit::test]
async fn forgets_a_dragged_tab_when_the_vault_locks(cx: &mut TestAppContext) {
    let hosts = start("splits-lock", ["atlas", "harbor"]);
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
    window.start_dragging_tab(1);
    assert!(!window.is_there("drop-place"));
    window.release_mouse();
}

/// The dialog of the terminal that leaves was in the way of the other question.
#[gpui_kit::test]
async fn asks_the_next_question_when_the_asking_terminal_goes(cx: &mut TestAppContext) {
    let hosts = start("splits-next-question", ["atlas", "harbor"]);
    let targets = hosts.iter().map(|(_, target)| target.clone());
    let mut window = Window::open_with(targets.collect(), cx).await;
    window.sessions(|sessions, window, cx| sessions.open_another(&hosts[0].1, window, cx));
    window.look_at_shown();
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.sessions(|sessions, window, cx| {
        let target = PaneTarget::Host(Box::new((*hosts[1].1).clone()));
        sessions.split(Side::Right, target, window, cx);
    });
    window.look_at_pane(1);
    window.wait_for_state(SessionState::AwaitingHostKey);
    let asked = window.label("host-key").unwrap();
    // Whatever closes it: nobody can click beside the dialog.
    window.sessions(|sessions, window, cx| {
        let tab = sessions.active().unwrap().read(cx);
        let first = tab.terminals().next().unwrap().id();
        sessions.close_terminal(first, window, cx);
    });
    window.wait_until("the other one asks", |window| {
        window.label("host-key").is_some_and(|text| text != asked)
    });
}

#[gpui_kit::test]
async fn closes_one_terminal_after_the_other(cx: &mut TestAppContext) {
    let hosts = start("splits-close", ["atlas", "harbor", "delta"]);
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
    let hosts = start("splits-ask", ["atlas", "harbor"]);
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
    let hosts = start("splits-arrows", ["atlas", "harbor", "delta", "echo"]);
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
    let hosts = start("splits-nine", ["atlas"]);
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
    window.sessions(|sessions, window, cx| sessions.open_another(&hosts[0].1, window, cx));
    log_in(&mut window);
    let titles = window.titles();
    window.drag_tab_to(2, 1, 0.4);
    assert_eq!(
        window.titles(),
        [&titles[0], &titles[2], &titles[1]].map(String::as_str)
    );
}

#[gpui_kit::test]
async fn asks_about_one_unknown_host_after_the_other(cx: &mut TestAppContext) {
    let hosts = start("splits-questions", ["atlas", "harbor"]);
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
    let hosts = start("splits-move", ["atlas", "harbor"]);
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

/// The keyboard opens the menu of any terminal without going there first.
#[gpui_kit::test]
async fn the_menu_is_about_its_own_terminal(cx: &mut TestAppContext) {
    let hosts = start("splits-menu", ["atlas", "harbor"]);
    let mut window = open(&hosts, cx).await;
    split(&mut window, SPLIT_RIGHT, "harbor");
    window.focus_in_pane("atlas", "terminal-menu");
    window.press("enter");
    window.choose_in_menu("Close");
    assert_eq!(names(&mut window), ["harbor"]);
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn tells_two_real_shells_their_sizes(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let target = host.named("atlas");
    let mut window = Window::connected_to(target, cx).await;
    window.wait_for_size_on_host();
    let alone = window.size();
    window.press_keys(SPLIT_RIGHT);
    window.choose("atlas");
    window.look_at_shown();
    window.wait_for_state(SessionState::Connected);
    window.wait_for_prompt();
    let both = |window: &mut Window| {
        for name in ["atlas", "atlas 2"] {
            window.click_pane(name);
            window.look_at_shown();
            assert!(window.size().columns < alone.columns);
            window.wait_for_size_on_host();
        }
    };
    both(&mut window);
    window.resize(1000., 600.);
    both(&mut window);
    window.press_shortcut("w");
    window.look_at_shown();
    window.wait_for_size_on_host();
    assert!(window.size().columns > alone.columns / 2);
}
