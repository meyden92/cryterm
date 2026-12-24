//! Many connections at once, of which only a few are set up at the same time.

mod support;

use std::time::Duration;

use cryterm_app::{ConnectionQueue, Place, SessionState, Start};
use cryterm_ssh::{EndReason, SessionTimings};
use gpui_kit::{Task, TestAppContext};
use support::{login_host::LoginHost, session::Window, vault_host::VaultHost};

const PASSWORD: &str = "invented password of the host";

/// Nothing listens there.
const CLOSED_PORT: u16 = 1;

/// Long enough for a connection that should not come.
const WHILE: Duration = Duration::from_millis(300);

fn open(window: &mut Window, host: &VaultHost) {
    window.sessions(|sessions, window, cx| sessions.open_another(host, window, cx));
    window.look_at_shown();
}

fn wait_in_queue(window: &mut Window, start: Start) -> Task<Place> {
    window.update(|_, cx| ConnectionQueue::wait(start, cx))
}

/// Takes all places for other connections.
async fn take_all_places(window: &mut Window<'_>) -> Vec<Place> {
    let mut places = Vec::new();
    for _ in 0..4 {
        places.push(wait_in_queue(window, Start::ByHand).await);
    }
    places
}

fn states(window: &mut Window) -> Vec<SessionState> {
    window.sessions(|sessions, _, cx| {
        let panes = sessions.terminals(cx);
        let sessions = panes.filter_map(|pane| pane.session());
        sessions.map(|session| session.read(cx).state()).collect()
    })
}

fn wait_for_all(window: &mut Window, count: usize, state: SessionState) {
    window.wait_until("all sessions get there", |window| {
        states(window) == vec![state; count]
    });
}

#[gpui_kit::test]
async fn sets_up_at_most_four_of_twelve_sessions_at_once(cx: &mut TestAppContext) {
    let host = LoginHost::new("queue-twelve", PASSWORD);
    let atlas = host.target("atlas");
    let mut window = Window::open_with(vec![atlas.clone()], cx).await;
    open(&mut window, &atlas);
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.click("accept-host-key");
    window.wait_for_state(SessionState::AwaitingLogin);
    window.click("save-password");
    window.focus("login-password");
    window.input(PASSWORD);
    window.press("enter");
    window.wait_for_state(SessionState::Connected);

    host.set_answers(false);
    for _ in 0..12 {
        open(&mut window, &atlas);
    }
    window.wait_until("four of them reach the host", |_| {
        host.unfinished_logins() == 4
    });
    window.watch(WHILE);
    assert_eq!(host.unfinished_logins(), 4);
    assert_eq!(states(&mut window)[1..], [SessionState::Connecting; 12]);

    host.set_answers(true);
    wait_for_all(&mut window, 13, SessionState::Connected);
    assert_eq!(host.connections(), 13);
    assert_eq!(host.most_unfinished_logins(), 4);
}

#[gpui_kit::test]
async fn lets_others_go_ahead_while_a_host_waits_for_an_answer(cx: &mut TestAppContext) {
    let host = LoginHost::new("queue-answers", PASSWORD);
    let atlas = host.target("atlas");
    let mut window = Window::open_with(vec![atlas.clone()], cx).await;
    for _ in 0..6 {
        open(&mut window, &atlas);
    }
    wait_for_all(&mut window, 6, SessionState::AwaitingHostKey);
    window.click("accept-host-key");
    // None of them queues again.
    let _places = take_all_places(&mut window).await;
    wait_for_all(&mut window, 6, SessionState::AwaitingLogin);
}

#[gpui_kit::test]
async fn prefers_what_the_user_begins_to_automatic_attempts(cx: &mut TestAppContext) {
    let host = LoginHost::new("queue-order", PASSWORD);
    let atlas = host.target("atlas");
    let mut window = Window::open_with(vec![atlas.clone()], cx).await;
    let mut places = take_all_places(&mut window).await;
    let _automatic = wait_in_queue(&mut window, Start::Automatic);
    open(&mut window, &atlas);
    window.watch(WHILE);
    assert_eq!(window.state(), SessionState::Connecting);
    assert_eq!(host.connections(), 0);

    // An automatic attempt would keep it.
    places.pop();
    window.wait_for_state(SessionState::AwaitingHostKey);
}

#[gpui_kit::test]
async fn never_connects_what_was_closed_or_locked_while_it_waited(cx: &mut TestAppContext) {
    let host = LoginHost::new("queue-leaving", PASSWORD);
    let atlas = host.target("atlas");
    let mut window = Window::open_with(vec![atlas.clone()], cx).await;
    let places = take_all_places(&mut window).await;
    for _ in 0..2 {
        open(&mut window, &atlas);
    }
    window.close_tab(1);
    window.look_at_shown();
    drop(places);
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.watch(WHILE);
    assert_eq!(host.connections(), 1);

    let places = take_all_places(&mut window).await;
    for _ in 0..3 {
        open(&mut window, &atlas);
    }
    window.press_lock();
    drop(places);
    window.unlock();
    window.watch(WHILE);
    assert_eq!(host.connections(), 1);
    let ended = SessionState::Ended(EndReason::ClosedByUser);
    assert_eq!(states(&mut window)[1..], [ended; 3]);
    window.click("reconnect");
    window.look_at_shown();
    window.wait_for_state(SessionState::AwaitingHostKey);
}

#[gpui_kit::test]
async fn connects_to_the_host_as_it_is_after_the_queue(cx: &mut TestAppContext) {
    let host = LoginHost::new("queue-moved", PASSWORD);
    let atlas = host.target("atlas");
    let (id, port) = (atlas.id, atlas.port);
    let mut moved = atlas.clone();
    moved.host.port = CLOSED_PORT;
    let mut window = Window::open_with(vec![moved.clone()], cx).await;
    let places = take_all_places(&mut window).await;
    open(&mut window, &moved);
    window.change_elsewhere(move |contents| {
        let mut hosts = contents.hosts.iter_mut();
        hosts.find(|host| host.id == id).unwrap().port = port;
    });
    drop(places);
    window.wait_for_state(SessionState::AwaitingHostKey);
    let shown = window.sessions(|sessions, _, cx| {
        let pane = sessions.terminals(cx).next().unwrap();
        pane.session().unwrap().read(cx).host().port
    });
    assert_eq!(shown, port);
}

#[gpui_kit::test]
async fn goes_on_after_connections_that_fail(cx: &mut TestAppContext) {
    let nowhere = support::target("nowhere", CLOSED_PORT);
    let mut window = Window::open_with(vec![nowhere.clone()], cx).await;
    for _ in 0..6 {
        open(&mut window, &nowhere);
    }
    wait_for_all(&mut window, 6, SessionState::Ended(EndReason::Unreachable));
}

#[gpui_kit::test]
async fn does_not_count_the_time_in_the_queue_as_connecting(cx: &mut TestAppContext) {
    let host = LoginHost::new("queue-time", PASSWORD);
    let atlas = host.target("atlas");
    let mut window = Window::open_with(vec![atlas.clone()], cx).await;
    let connect_timeout = Duration::from_secs(2);
    window.sessions(|sessions, _, _| {
        sessions.set_timings(SessionTimings {
            connect_timeout,
            ..SessionTimings::default()
        });
    });
    let places = take_all_places(&mut window).await;
    open(&mut window, &atlas);
    window.watch(connect_timeout + WHILE);
    assert_eq!(window.state(), SessionState::Connecting);
    drop(places);
    window.wait_for_state(SessionState::AwaitingHostKey);
}
