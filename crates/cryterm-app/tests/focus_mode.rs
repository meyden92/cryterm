//! One terminal of a Workspace large, and the others as a list.

mod support;

use std::time::Duration;

use cryterm_app::PaneTarget;
use cryterm_vault::{FontSize, Side};
use gpui_kit::{Role, TestAppContext, point, px};
use support::{
    session::{Keys, Window},
    splits::{
        SPLIT_BELOW, SPLIT_RIGHT, assert_hosts_know_the_sizes, names, open, place, split, start,
    },
    target,
};

const FOCUS_MODE: Keys = ("cmd-shift-m", "ctrl-shift-m");
const UP: Keys = ("cmd-alt-up", "ctrl-shift-up");
const DOWN: Keys = ("cmd-alt-down", "ctrl-shift-down");
const LEFT: Keys = ("cmd-alt-left", "ctrl-shift-left");
const RIGHT: Keys = ("cmd-alt-right", "ctrl-shift-right");
const LIST: &str = "terminal-list";
/// A port without a server.
const CLOSED_PORT: u16 = 1;

#[gpui_kit::test]
async fn shows_one_terminal_large_and_brings_the_splits_back(cx: &mut TestAppContext) {
    let hosts = start("focus-view", ["atlas", "harbor", "delta"]);
    let mut window = open(&hosts, cx).await;
    // A single terminal has nothing to choose from.
    window.press_keys(FOCUS_MODE);
    assert!(!window.is_there(LIST));

    split(&mut window, SPLIT_RIGHT, "harbor");
    split(&mut window, SPLIT_BELOW, "delta");
    let atlas = place(&mut window, "atlas");
    let divider = point(atlas.right(), atlas.center().y);
    window.drag(divider, divider + point(px(-120.), px(0.)));
    let splits = window.panes();

    window.press_keys(FOCUS_MODE);
    assert_eq!(names(&mut window), ["delta"]);
    assert_eq!(window.terminal_focused(), Some(true));
    let large = place(&mut window, "delta");
    let list = window.bounds(LIST);
    assert!(list.right() <= large.left());
    assert!((list.size.width - px(200.)).abs() < px(2.));
    assert!(large.size.width > splits[2].1.size.width);
    assert_eq!(large.size.height, splits[0].1.size.height);

    window.press_keys(FOCUS_MODE);
    assert_eq!(window.panes(), splits);
    assert_hosts_know_the_sizes(&mut window, &hosts);
}

#[gpui_kit::test]
async fn leads_to_every_terminal_and_tells_their_states(cx: &mut TestAppContext) {
    let mut hosts = start("focus-list", ["atlas", "harbor", "delta"]);
    hosts[1].1.host.is_production = true;
    let mut window = open(&hosts, cx).await;
    split(&mut window, SPLIT_RIGHT, "harbor");
    split(&mut window, SPLIT_BELOW, "delta");
    window.press_keys(FOCUS_MODE);
    assert_eq!(
        window.tile_labels(LIST),
        [
            "atlas, Connected",
            "harbor, production, Connected",
            "delta, Connected"
        ]
    );

    window.click_tile(LIST, 0);
    assert_eq!(names(&mut window), ["atlas"]);
    window.input("to atlas");
    window.wait_until("the host has it", |_| hosts[0].0.typed() == "to atlas");

    for (keys, name) in [
        (UP, "atlas"),
        (LEFT, "atlas"),
        (RIGHT, "atlas"),
        (DOWN, "harbor"),
        (DOWN, "delta"),
        (DOWN, "delta"),
        (UP, "harbor"),
    ] {
        window.press_keys(keys);
        assert_eq!(names(&mut window), [name], "after {keys:?}");
        assert_eq!(window.terminal_focused(), Some(true));
    }

    // The arrow keys stay in the list, and Enter gives the terminal the keyboard.
    window.focus_list(LIST);
    for (key, name) in [("up", "atlas"), ("down", "harbor"), ("down", "delta")] {
        window.press(key);
        assert_eq!(names(&mut window), [name], "after {key}");
        assert_eq!(window.terminal_focused(), Some(false));
    }
    window.press("enter");
    assert_eq!(window.terminal_focused(), Some(true));

    hosts[0].0.hang_up();
    window.wait_until("the list tells it", |window| {
        window.tile_labels(LIST)[0] != "atlas, Connected"
    });
}

#[gpui_kit::test]
async fn shows_which_of_them_needs_an_answer(cx: &mut TestAppContext) {
    let hosts = start("focus-questions", ["atlas", "harbor"]);
    let mut window = open(&hosts, cx).await;
    window.press_keys(SPLIT_RIGHT);
    window.choose("harbor");
    window.wait_until("the host asks", |window| window.asks_for_host_key());
    window.click("accept-host-key");
    window.wait_until("it asks for the password", |window| {
        window.is_there("login-password")
    });
    window.press_keys(FOCUS_MODE);
    let labels = window.tile_labels(LIST);
    assert_eq!(
        labels[1],
        "harbor, Waiting for your answer, needs an answer"
    );
}

#[gpui_kit::test]
async fn gives_every_host_the_size_of_the_large_terminal(cx: &mut TestAppContext) {
    let mut hosts = start("focus-size", ["atlas", "harbor", "delta"]);
    hosts[1].1.host.terminal.font_size = FontSize::new(22);
    let mut window = open(&hosts, cx).await;
    split(&mut window, SPLIT_RIGHT, "harbor");
    split(&mut window, SPLIT_BELOW, "delta");
    let small = hosts[0].0.size();
    window.press_keys(FOCUS_MODE);
    assert_hosts_know_the_sizes(&mut window, &hosts);
    let sizes = || hosts.each_ref().map(|(host, _)| host.size());
    let before = sizes();
    assert_eq!(before[0], before[2]);
    assert!(before[0].0 > small.0);
    assert!(before[1].0 < before[0].0 && before[1].1 < before[0].1);

    for (keys, name) in [(UP, "harbor"), (UP, "atlas"), (DOWN, "harbor")] {
        window.press_keys(keys);
        assert_eq!(names(&mut window), [name]);
        window.watch(Duration::from_millis(200));
        assert_eq!(sizes(), before);
    }

    window.resize(1000., 600.);
    assert_hosts_know_the_sizes(&mut window, &hosts);
    assert!(sizes()[0].0 < before[0].0);

    let id = hosts[0].1.id;
    window.change_elsewhere(move |contents| {
        let mut hosts = contents.hosts.iter_mut();
        let host = hosts.find(|host| host.id == id).unwrap();
        host.terminal.font_size = FontSize::new(22);
    });
    window.wait_until("the hidden terminal has its new size", |_| {
        sizes()[0] == sizes()[1]
    });
}

#[gpui_kit::test]
async fn splits_and_closes_as_before(cx: &mut TestAppContext) {
    let hosts = start("focus-splits", ["atlas", "harbor", "delta"]);
    let mut window = open(&hosts, cx).await;
    split(&mut window, SPLIT_RIGHT, "harbor");
    window.press_keys(FOCUS_MODE);
    split(&mut window, SPLIT_BELOW, "delta");
    assert_eq!(names(&mut window), ["delta"]);
    window.press_keys(FOCUS_MODE);
    let [atlas, harbor, delta] = ["atlas", "harbor", "delta"].map(|name| place(&mut window, name));
    assert_eq!(harbor.left(), delta.left());
    assert_eq!(harbor.bottom(), delta.top());
    assert_eq!(atlas.right(), harbor.left());

    window.press_keys(FOCUS_MODE);
    window.press_shortcut("w");
    assert_eq!(names(&mut window), ["harbor"]);
    assert!(window.is_there(LIST));
    window.press_shortcut("w");
    assert_eq!(names(&mut window), ["atlas"]);
    assert!(!window.is_there(LIST));
    // It does not come back with the next one.
    split(&mut window, SPLIT_RIGHT, "harbor");
    assert_eq!(names(&mut window), ["atlas", "harbor"]);
}

#[gpui_kit::test]
async fn scrolls_to_the_active_one_of_many(cx: &mut TestAppContext) {
    let nowhere = target("focus-nowhere", CLOSED_PORT);
    let mut window = Window::open_with(vec![nowhere.clone()], cx).await;
    window.resize(4000., 4000.);
    window.sessions(|sessions, window, cx| sessions.open_another(&nowhere, window, cx));
    // Halves every terminal five times.
    for round in 0..5 {
        window.draw();
        let ids = window.sessions(|sessions, _, cx| {
            let ids = sessions.terminals(cx).map(|terminal| terminal.id());
            ids.collect::<Vec<_>>()
        });
        let side = [Side::Right, Side::Below][round % 2];
        for id in ids {
            window.draw();
            window.sessions(|sessions, window, cx| {
                sessions.show_terminal(id, window, cx);
                let target = PaneTarget::Host(Box::new((*nowhere).clone()));
                sessions.split(side, target, window, cx);
            });
        }
    }
    window.press_keys(FOCUS_MODE);
    window.resize(880., 540.);
    let rows = |window: &mut Window| window.tiles(LIST);
    assert_eq!(rows(&mut window).len(), 32);
    for keys in [UP, DOWN] {
        for _ in 0..31 {
            window.press_keys(keys);
            window.draw();
            let list = window.bounds(LIST);
            let rows = rows(&mut window);
            let active = rows.iter().find(|row| row.selected() == Some(true));
            let active = active.unwrap().bounds();
            assert!(active.top() >= list.top() && active.bottom() <= list.bottom());
        }
    }
    let options = window.elements(Role::ListBoxOption);
    assert_eq!(options.last().unwrap().selected(), Some(true));
}
