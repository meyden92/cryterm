//! What happens before a Host has answered, against ports on this machine.

mod support;

use std::{
    io::Read,
    net::{TcpListener, TcpStream},
    thread,
    time::{Duration, Instant},
};

use cryterm_app::{Host, LaunchTarget, SessionState};
use cryterm_ssh::{EndReason, SessionTimings, load_private_key};
use gpui_kit::TestAppContext;
use support::{generate_key, session::Window};

fn target(name: &str, port: u16) -> LaunchTarget {
    LaunchTarget {
        host: "127.0.0.1".to_owned(),
        port,
        user: "dev".to_owned(),
        key: load_private_key(&generate_key(name, "")).unwrap(),
        timings: SessionTimings::default(),
    }
}

/// Accepts connections, but never says anything.
fn silent_host() -> (TcpListener, u16) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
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
    let host = |name: &str| Host {
        name: name.to_owned(),
        ..target(name, port).into()
    };
    // Both have the same address.
    let hosts = [host("atlas"), host("harbor")];
    let mut window = Window::open_with(hosts.to_vec(), None, cx).await;
    for (host, shown) in [(0, "atlas"), (1, "harbor"), (0, "atlas")] {
        window.sessions(|sessions, window, cx| sessions.connect(&hosts[host], window, cx));
        assert_eq!(window.shown_tab(), shown);
    }
    let names = window.tabs().into_iter().map(|(name, _)| name);
    assert_eq!(names.collect::<Vec<_>>(), ["Vault", "atlas", "harbor"]);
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
