//! What the user sees of Port Forwards that they start, and what programs get from them.

mod support;

use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::{Duration, Instant, SystemTime},
};

use cryterm_app::{SessionState, logging};
use cryterm_ssh::SessionTimings;
use cryterm_vault::{Contents, ForwardRule, HostLogin, KnownHost, PortForward};
use gpui_kit::{Role, TestAppContext};
use support::{
    forwards::{
        LOOPBACK, RUNNING, answers, double_click, echo, echo_on, endpoint, forward, free_port,
        local, open, program, remote, select, state, talk, toggle, wait_for,
    },
    log::Log,
    login_host::{CODE_PROMPT, LoginHost, NAME_PROMPT},
    network::silent_host,
    session::Window,
    test_host::TestHost,
    vault_host::VaultHost,
};
use tracing_subscriber::util::SubscriberInitExt;

const PASSWORD: &str = "a password";

const RECONNECTING: &str = "Reconnecting…";

/// The first Port Forward of the Vault, as another device changes it.
fn change_first(window: &mut Window, change: impl FnOnce(&mut PortForward) + Send + 'static) {
    window.change_elsewhere(|contents| change(&mut contents.port_forwards[0]));
}

/// One to the program at this port.
async fn open_one<'a>(
    test: &str,
    port: u16,
    destination: u16,
    cx: &'a mut TestAppContext,
) -> (LoginHost, Window<'a>) {
    let name = format!("forwards-{test}");
    let host = LoginHost::leading_to(&name, PASSWORD, vec![("db", destination)]);
    let forwards = |atlas: &VaultHost| vec![forward("db", atlas.id, local(port, "db"))];
    let window = open(&host, PASSWORD, forwards, cx).await;
    (host, window)
}

/// What the side panel says about it, line by line.
fn activity(window: &mut Window) -> Vec<String> {
    let text = window.label("port-forward-activity").unwrap_or_default();
    text.lines().map(str::to_owned).collect()
}

/// Whether the navigation calls for the user.
fn is_marked(window: &mut Window) -> bool {
    let items = window.elements(Role::TreeItem);
    let mut labels = items.iter().filter_map(|item| item.label());
    labels.any(|label| label == "Forwarding, a port forward has stopped by itself")
}

/// Speaks to a SOCKS5 server and asks it for port 5432 of this name.
fn through_socks(port: u16, name: &str) -> TcpStream {
    let mut stream = program(port);
    stream.write_all(&[5, 1, 0]).unwrap();
    let mut answer = [0; 2];
    stream.read_exact(&mut answer).unwrap();
    assert_eq!(answer, [5, 0]);
    let mut request = vec![5, 1, 0, 3, name.len() as u8];
    request.extend(name.as_bytes());
    request.extend(5432_u16.to_be_bytes());
    stream.write_all(&request).unwrap();
    let mut answer = [0; 10];
    stream.read_exact(&mut answer).unwrap();
    assert_eq!(answer[..2], [5, 0]);
    stream
}

#[gpui_kit::test]
async fn runs_every_kind_at_once_without_a_tab(cx: &mut TestAppContext) {
    let (own, theirs, socks) = (free_port(), free_port(), free_port());
    let destination = echo();
    let neighbours = vec![("db", destination)];
    let host = LoginHost::leading_to("forwards-kinds", PASSWORD, neighbours);
    let forwards = |atlas: &VaultHost| {
        let bind = endpoint(LOOPBACK, socks);
        vec![
            forward("local", atlas.id, local(own, "db")),
            forward("remote", atlas.id, remote(theirs, destination)),
            forward("socks", atlas.id, ForwardRule::Dynamic { bind }),
        ]
    };
    let mut window = open(&host, PASSWORD, forwards, cx).await;
    assert_eq!(state(&mut window, "local"), "Stopped");

    toggle(&mut window, "local");
    double_click(&mut window, "remote");
    select(&mut window, "socks");
    window.press("enter");
    for name in ["local", "remote", "socks"] {
        wait_for(&mut window, name, RUNNING);
    }
    assert_eq!(window.titles(), ["Vault"]);
    assert_eq!(host.open_connections(), 3);
    assert_eq!(talk(&mut program(own), "to the host"), "to the host");
    assert_eq!(talk(&mut program(theirs), "to us"), "to us");
    assert_eq!(
        talk(&mut through_socks(socks, "db"), "anywhere"),
        "anywhere"
    );

    // A tab with the same Host is of no interest to them.
    let atlas = window.vault(|vault, _| vault.contents().unwrap().hosts[0].clone());
    window.sessions(|sessions, window, cx| sessions.connect(&atlas, window, cx));
    window.look_at_shown();
    window.wait_for_state(SessionState::Connected);
    window.close_tab(1);
    window.wait_until("the session is over", |_| host.open_connections() == 3);
    assert_eq!(talk(&mut program(own), "still here"), "still here");

    toggle(&mut window, "local");
    double_click(&mut window, "remote");
    select(&mut window, "socks");
    window.press("enter");
    for name in ["local", "remote", "socks"] {
        assert_eq!(state(&mut window, name), "Stopped");
    }
    window.wait_until("the host sees their end", |_| host.open_connections() == 0);
    window.wait_until("the ports are free", |_| {
        ![own, theirs, socks].into_iter().any(answers)
    });
}

#[gpui_kit::test]
async fn asks_what_the_host_wants_to_know(cx: &mut TestAppContext) {
    let host = LoginHost::with_code("forwards-asks", PASSWORD, "123456");
    let atlas = host.target("atlas");
    let port = free_port();
    let forwards = vec![forward("db", atlas.id, local(port, "db"))];
    let mut window = Window::open_with(vec![atlas], cx).await;
    window.change_elsewhere(|contents| contents.port_forwards = forwards);
    window.click_area("Forwarding");
    window.connect_screen_reader();

    toggle(&mut window, "db");
    wait_for(&mut window, "db", "Waiting for your answer");
    let purpose = "It is for the port forward db.";
    assert!(window.accessibility_tree().contains(purpose));
    // The user does not trust the Host.
    window.click("reject-host-key");
    let reason = "You did not trust the host, so CryTerm did not log in.";
    wait_for(&mut window, "db", reason);
    assert_eq!(window.last_used(), [None]);

    toggle(&mut window, "db");
    window.wait_until("it asks again", |window| window.is_there("accept-host-key"));
    window.click("accept-host-key");
    window.wait_until("it wants a password", |window| {
        window.is_there("login-password")
    });
    assert!(window.accessibility_tree().contains(purpose));
    window.click("save-password");
    window.focus("login-password");
    window.input(PASSWORD);
    window.press("enter");
    window.wait_until("it wants a code", |window| window.is_there("question-0"));
    assert_eq!(window.label("question-0").unwrap(), CODE_PROMPT);
    assert_eq!(window.label("question-1").unwrap(), NAME_PROMPT);
    assert!(window.accessibility_tree().contains(purpose));
    window.input("123456");
    window.press("enter");
    wait_for(&mut window, "db", RUNNING);
    assert!(window.last_used()[0].is_some());

    // The Session relies on the same answers.
    window.settle();
    let atlas = window.vault(|vault, _| vault.contents().unwrap().hosts[0].clone());
    window.sessions(|sessions, window, cx| sessions.connect(&atlas, window, cx));
    window.look_at_shown();
    window.wait_for_state(SessionState::AwaitingLogin);
    assert_eq!(window.label("question-0").unwrap(), CODE_PROMPT);
}

#[gpui_kit::test]
async fn tells_why_it_cannot_run(cx: &mut TestAppContext) {
    let taken = TcpListener::bind((LOOPBACK, 0)).unwrap();
    let taken_port = taken.local_addr().unwrap().port();
    let shared = free_port();
    let host = LoginHost::new("forwards-reasons", PASSWORD);
    let forwards = |atlas: &VaultHost| {
        // Reserved for documentation, so it belongs to no device.
        let bind = endpoint("192.0.2.1", shared);
        vec![
            forward("first", atlas.id, local(shared, "db")),
            forward("second", atlas.id, local(shared, "db")),
            forward("taken", atlas.id, local(taken_port, "db")),
            forward("elsewhere", atlas.id, ForwardRule::Dynamic { bind }),
            forward("low", atlas.id, local(81, "db")),
            forward("there", atlas.id, remote(taken_port, shared)),
        ]
    };
    let mut window = open(&host, PASSWORD, forwards, cx).await;
    toggle(&mut window, "first");
    wait_for(&mut window, "first", RUNNING);
    let mut reasons = vec![
        (
            "second",
            format!("Port {shared} on this device is already in use by the port forward first."),
        ),
        (
            "taken",
            format!("Port {taken_port} on this device is already in use by another program."),
        ),
        (
            "elsewhere",
            "This device has no address 192.0.2.1.".to_owned(),
        ),
        (
            "there",
            format!(
                "The host did not open port {taken_port}. It may be in use there, or the host \
                 does not allow it."
            ),
        ),
    ];
    // Some systems, and root, may open every port.
    if let Err(error) = TcpListener::bind((LOOPBACK, 81))
        && error.kind() == std::io::ErrorKind::PermissionDenied
    {
        let reason = "The system does not allow CryTerm to open port 81. Ports below 1024 often \
                      need administrator rights.";
        reasons.push(("low", reason.to_owned()));
    }
    for (name, reason) in reasons {
        toggle(&mut window, name);
        wait_for(&mut window, name, &reason);
        select(&mut window, name);
        assert_eq!(window.label("port-forward-state"), Some(reason));
    }
    // The user has just seen them.
    assert!(!is_marked(&mut window));
    window.click("dismiss-port-forward");
    assert_eq!(window.label("port-forward-state").unwrap(), "Stopped");
}

#[gpui_kit::test]
async fn never_tries_again_when_the_first_start_fails(cx: &mut TestAppContext) {
    let (host, mut window) = open_one("first", free_port(), echo(), cx).await;
    host.set_online(false);
    let before = window.last_used();
    toggle(&mut window, "db");
    window.wait_until("it has failed", |window| {
        !["Connecting…", "Stopped"].contains(&state(window, "db").as_str())
    });
    assert_ne!(state(&mut window, "db"), RECONNECTING);
    window.advance_clock(Duration::from_secs(120));
    window.settle();
    assert_eq!(host.connections(), 1);
    assert_eq!(window.last_used(), before);
    assert!(!is_marked(&mut window));
}

#[gpui_kit::test]
async fn takes_the_question_away_when_the_host_hangs_up(cx: &mut TestAppContext) {
    let (host, mut window) = open_one("hangs-up", free_port(), echo(), cx).await;
    forget_password(&mut window);
    toggle(&mut window, "db");
    window.wait_until("it asks", |window| window.form_dialog().is_some());
    host.hang_up();
    window.wait_until("the question is gone", |window| {
        window.form_dialog().is_none()
    });
    window.settle();
    let reason = state(&mut window, "db");
    assert!(reason.ends_with('.'), "{reason}");
    select(&mut window, "db");
    assert_eq!(window.label("port-forward-state"), Some(reason));
}

fn forget_password(window: &mut Window) {
    window.change_elsewhere(|contents| {
        if let HostLogin::Own(login) = &mut contents.hosts[0].login {
            login.password = None;
        }
    });
}

#[gpui_kit::test]
async fn keeps_only_running_ones_while_it_is_locked(cx: &mut TestAppContext) {
    let (running, asking) = (free_port(), free_port());
    let neighbours = vec![("db", echo())];
    let host = LoginHost::leading_to("forwards-lock", PASSWORD, neighbours);
    let forwards = |atlas: &VaultHost| {
        vec![
            forward("asking", atlas.id, local(asking, "db")),
            forward("running", atlas.id, local(running, "db")),
        ]
    };
    let mut window = open(&host, PASSWORD, forwards, cx).await;
    toggle(&mut window, "running");
    wait_for(&mut window, "running", RUNNING);
    let mut stream = program(running);
    assert_eq!(talk(&mut stream, "before"), "before");
    forget_password(&mut window);
    toggle(&mut window, "asking");
    window.wait_until("it asks", |window| window.form_dialog().is_some());

    window.press_lock();
    assert!(window.form_dialog().is_none());
    window.wait_until("the other one is gone", |_| host.open_connections() == 1);
    assert_eq!(talk(&mut stream, "meanwhile"), "meanwhile");
    assert_eq!(talk(&mut program(running), "new"), "new");

    window.unlock();
    window.settle();
    assert!(window.form_dialog().is_none());
    assert_eq!(state(&mut window, "asking"), "Stopped");
    assert!(state(&mut window, "running").starts_with("Live for"));
}

#[gpui_kit::test]
async fn stops_what_is_deleted_elsewhere(cx: &mut TestAppContext) {
    let port = free_port();
    let (host, mut window) = open_one("deleted", port, echo(), cx).await;
    toggle(&mut window, "db");
    wait_for(&mut window, "db", RUNNING);

    window.change_elsewhere(|contents| contents.hosts[0].deleted_at = Some(SystemTime::now()));
    assert!(state(&mut window, "db").starts_with("Live for"));
    assert_eq!(talk(&mut program(port), "goes on"), "goes on");

    change_first(&mut window, |forward| {
        forward.deleted_at = Some(SystemTime::now());
    });
    window.wait_until("the host sees the end", |_| host.open_connections() == 0);
    window.wait_until("the port is free", |_| !answers(port));
    window.change_elsewhere(|contents| {
        contents.hosts[0].deleted_at = None;
        contents.port_forwards[0].deleted_at = None;
    });
    assert_eq!(state(&mut window, "db"), "Stopped");
}

#[gpui_kit::test]
async fn cannot_start_without_its_host(cx: &mut TestAppContext) {
    let (host, mut window) = open_one("obstacle", free_port(), echo(), cx).await;
    window.change_elsewhere(|contents| contents.hosts[0].deleted_at = Some(SystemTime::now()));
    select(&mut window, "db");
    assert_eq!(
        window.label("start-obstacle").unwrap(),
        "The host atlas is in the trash."
    );
    window.press("enter");
    window.click("toggle-port-forward");
    window.settle();
    assert_eq!(host.connections(), 0);

    window.change_elsewhere(|contents| contents.hosts.clear());
    assert_eq!(
        window.label("start-obstacle").unwrap(),
        "The host is no longer in the vault."
    );
}

#[gpui_kit::test]
async fn says_goodbye_when_the_app_quits(cx: &mut TestAppContext) {
    let (host, mut window) = open_one("quits", free_port(), echo(), cx).await;
    toggle(&mut window, "db");
    wait_for(&mut window, "db", RUNNING);
    window.quit();
    // It notices a moment later.
    let started = Instant::now();
    while host.open_connections() > 0 {
        assert!(started.elapsed() < Duration::from_secs(5), "no goodbye");
        thread::sleep(Duration::from_millis(5));
    }
}

#[gpui_kit::test]
async fn connects_again_by_itself(cx: &mut TestAppContext) {
    let port = free_port();
    let (host, mut window) = open_one("again", port, echo(), cx).await;
    toggle(&mut window, "db");
    wait_for(&mut window, "db", RUNNING);
    let last_used = window.last_used();
    let mut stream = program(port);
    assert_eq!(talk(&mut stream, "before"), "before");

    host.set_online(false);
    wait_for(&mut window, "db", RECONNECTING);
    assert!(!answers(port));
    select(&mut window, "db");
    let reason = window.label("port-forward-reason").unwrap();
    assert!(reason.contains("lost"), "{reason}");
    assert!(!is_marked(&mut window));

    host.set_online(true);
    wait_for(&mut window, "db", RUNNING);
    assert_eq!(talk(&mut program(port), "after"), "after");
    window.settle();
    assert_eq!(window.last_used(), last_used);

    // Stopping ends the waiting as well.
    host.set_online(false);
    wait_for(&mut window, "db", RECONNECTING);
    toggle(&mut window, "db");
    assert_eq!(state(&mut window, "db"), "Stopped");
    host.set_online(true);
    let connections = host.connections();
    window.advance_clock(Duration::from_secs(120));
    window.settle();
    assert_eq!(host.connections(), connections);
}

#[gpui_kit::test]
async fn takes_silence_for_an_end(cx: &mut TestAppContext) {
    let port = free_port();
    let (host, mut window) = open_one("silence", port, echo(), cx).await;
    let network = support::network::Network::to(host.port());
    let known = {
        let mut known = host.known();
        known.port = network.port;
        known
    };
    let through = network.port;
    window.change_elsewhere(move |contents| {
        contents.hosts[0].port = through;
        contents.known_hosts.push(known);
    });
    window.port_forwards(|forwards, _, _| {
        forwards.set_timings(SessionTimings {
            keepalive_interval: Duration::from_millis(100),
            ..SessionTimings::default()
        });
    });
    toggle(&mut window, "db");
    wait_for(&mut window, "db", RUNNING);
    network.cut();
    wait_for(&mut window, "db", RECONNECTING);
}

#[gpui_kit::test]
async fn waits_longer_and_longer(cx: &mut TestAppContext) {
    let (host, mut window) = open_one("waits", free_port(), echo(), cx).await;
    toggle(&mut window, "db");
    wait_for(&mut window, "db", RUNNING);
    host.set_online(false);
    wait_for(&mut window, "db", RECONNECTING);
    // Every wait is up to half shorter by chance.
    for wait in [1, 2, 4, 8, 16, 32, 60, 60] {
        let connections = host.connections();
        // Some of it has passed since the last attempt.
        window.advance_clock(Duration::from_millis(wait * 400));
        window.watch(Duration::from_millis(20));
        assert_eq!(host.connections(), connections, "{wait}");
        // In small steps, because the next wait may begin as soon as this one is over.
        for _ in 0..12 {
            if host.connections() == connections {
                window.advance_clock(Duration::from_millis(wait * 50));
                window.watch(Duration::from_millis(20));
            }
        }
        // The attempt itself takes half a second on Windows, to see whether another program
        // has the port.
        let what = format!("the wait of {wait} s is over");
        window.wait_until_within(Duration::from_secs(5), &what, |_| {
            host.connections() > connections
        });
        // The next wait begins when the app learns of the end of this attempt.
        window.watch(Duration::from_millis(20));
    }

    host.set_online(true);
    window.advance_clock(Duration::from_secs(60));
    wait_for(&mut window, "db", RUNNING);
    window.advance_clock(Duration::from_secs(10));
    let connections = host.connections();
    host.set_online(false);
    wait_for(&mut window, "db", RECONNECTING);
    window.advance_clock(Duration::from_secs(1));
    window.wait_until("it begins anew", |_| host.connections() > connections);
}

#[gpui_kit::test]
async fn ends_for_good_without_the_setting(cx: &mut TestAppContext) {
    let (host, mut window) = open_one("setting", free_port(), echo(), cx).await;
    change_first(&mut window, |forward| forward.reconnects = false);
    toggle(&mut window, "db");
    wait_for(&mut window, "db", RUNNING);
    host.hang_up();
    window.wait_until("it has ended", |window| is_marked(window));
    let reason = state(&mut window, "db");
    assert!(reason.contains("lost"), "{reason}");

    select(&mut window, "db");
    window.click("dismiss-port-forward");
    assert!(!is_marked(&mut window));

    toggle(&mut window, "db");
    wait_for(&mut window, "db", RUNNING);
    host.hang_up();
    window.wait_until("it has ended again", |window| is_marked(window));
    toggle(&mut window, "db");
    assert!(!is_marked(&mut window));

    // Turned off while it waits.
    change_first(&mut window, |forward| forward.reconnects = true);
    wait_for(&mut window, "db", RUNNING);
    host.set_online(false);
    wait_for(&mut window, "db", RECONNECTING);
    change_first(&mut window, |forward| forward.reconnects = false);
    window.wait_until("it gives up", |window| is_marked(window));
}

#[gpui_kit::test]
async fn tells_in_the_title_bar_while_a_terminal_is_shown(cx: &mut TestAppContext) {
    let (host, mut window) = open_one("title-bar", free_port(), echo(), cx).await;
    change_first(&mut window, |forward| forward.reconnects = false);
    toggle(&mut window, "db");
    wait_for(&mut window, "db", RUNNING);
    window.click_area("Hosts");
    window.sessions(|sessions, window, cx| sessions.open_shell(window, cx));
    assert_eq!(window.transfers_in_title(), None);
    host.hang_up();
    window.wait_until("the title bar says it", |window| {
        window.is_there("needs-user")
    });
    let text = "1 port forward has stopped";
    assert_eq!(window.transfers_in_title().as_deref(), Some(text));
    window.click("show-transfers");
    assert_eq!(window.shown_tab(), "Vault");
    assert_eq!(
        window.shown_area(),
        "Forwarding, a port forward has stopped by itself"
    );
}

#[gpui_kit::test]
async fn never_asks_when_it_connects_again(cx: &mut TestAppContext) {
    let (host, mut window) = open_one("silent", free_port(), echo(), cx).await;
    toggle(&mut window, "db");
    wait_for(&mut window, "db", RUNNING);
    forget_password(&mut window);
    host.hang_up();
    let reason = "The host asks for a password. Start the port forward again to answer.";
    wait_for(&mut window, "db", reason);
    assert!(window.form_dialog().is_none());
    assert!(is_marked(&mut window));
    let connections = host.connections();
    window.advance_clock(Duration::from_secs(120));
    window.settle();
    assert_eq!(host.connections(), connections);

    toggle(&mut window, "db");
    window.wait_until("it asks", |window| window.form_dialog().is_some());
    assert!(!is_marked(&mut window));
}

#[gpui_kit::test]
async fn gives_up_when_the_host_has_another_key(cx: &mut TestAppContext) {
    let (host, mut window) = open_one("other-key", free_port(), echo(), cx).await;
    toggle(&mut window, "db");
    wait_for(&mut window, "db", RUNNING);
    let other = LoginHost::new("forwards-other-key-too", PASSWORD);
    let keys = other.known().keys;
    window.change_elsewhere(|contents| contents.known_hosts[0].keys = keys);
    host.hang_up();
    window.wait_until("it gives up", |window| is_marked(window));
    select(&mut window, "db");
    assert!(
        !window
            .label("port-forward-state")
            .unwrap()
            .contains("side panel")
    );
    window.click("show-host-keys");
    assert_eq!(window.shown_area(), "Keys");
}

#[gpui_kit::test]
async fn waits_for_a_port_that_the_host_still_holds(cx: &mut TestAppContext) {
    let (there, own) = (free_port(), echo());
    let host = LoginHost::new("forwards-holds", PASSWORD);
    let forwards = |atlas: &VaultHost| vec![forward("web", atlas.id, remote(there, own))];
    let mut window = open(&host, PASSWORD, forwards, cx).await;
    toggle(&mut window, "web");
    wait_for(&mut window, "web", RUNNING);
    host.set_online(false);
    wait_for(&mut window, "web", RECONNECTING);
    let mut holder = None;
    window.wait_until("the port is free", |_| {
        holder = TcpListener::bind((LOOPBACK, there)).ok();
        holder.is_some()
    });
    host.set_online(true);
    select(&mut window, "web");
    window.wait_until("the host refuses the port", |window| {
        let reason = window.label("port-forward-reason").unwrap_or_default();
        reason.starts_with(&format!("The host did not open port {there}."))
    });
    assert_eq!(state(&mut window, "web"), RECONNECTING);
    drop(holder);
    // Nobody knows how many attempts there were, and so how long the next wait is.
    window.wait_until("it runs again", |window| {
        window.advance_clock(Duration::from_secs(1));
        state(window, "web") == RUNNING
    });
    assert_eq!(talk(&mut program(there), "again"), "again");
}

/// As many as may connect at the same time.
#[gpui_kit::test]
async fn leaves_room_for_others_while_it_waits(cx: &mut TestAppContext) {
    let names = ["a", "b", "c", "d"];
    let ports = names.map(|_| free_port());
    let host = LoginHost::new("forwards-room", PASSWORD);
    let forwards = |atlas: &VaultHost| {
        let forwards = names.iter().zip(ports);
        let forwards = forwards.map(|(name, port)| forward(name, atlas.id, remote(port, 1)));
        forwards.collect()
    };
    let mut window = open(&host, PASSWORD, forwards, cx).await;
    for name in names {
        toggle(&mut window, name);
        wait_for(&mut window, name, RUNNING);
    }
    host.set_online(false);
    for name in names {
        wait_for(&mut window, name, RECONNECTING);
    }
    let _holders = ports.map(|port| {
        let mut holder = None;
        window.wait_until("the port is free", |_| {
            holder = TcpListener::bind((LOOPBACK, port)).ok();
            holder.is_some()
        });
        holder
    });
    // The wait after the next attempt is much longer than the test takes.
    for _ in 0..8 {
        window.advance_clock(Duration::from_secs(60));
        window.watch(Duration::from_millis(50));
    }
    host.set_online(true);
    window.advance_clock(Duration::from_secs(60));
    for name in names {
        select(&mut window, name);
        window.wait_until("the host refuses the port", |window| {
            let reason = window.label("port-forward-reason").unwrap_or_default();
            reason.starts_with("The host did not open port")
        });
    }

    let atlas = window.vault(|vault, _| vault.contents().unwrap().hosts[0].clone());
    window.sessions(|sessions, window, cx| sessions.connect(&atlas, window, cx));
    window.look_at_shown();
    let soon = Duration::from_secs(10);
    window.wait_until_within(soon, "it is connected", |window| {
        window.state() == SessionState::Connected
    });
}

#[gpui_kit::test]
async fn connects_again_only_with_an_open_vault(cx: &mut TestAppContext) {
    let port = free_port();
    let (host, mut window) = open_one("locked", port, echo(), cx).await;
    toggle(&mut window, "db");
    wait_for(&mut window, "db", RUNNING);
    window.press_lock();
    host.hang_up();
    window.wait_until("the port is closed", |_| !answers(port));
    window.advance_clock(Duration::from_secs(120));
    window.settle();
    assert_eq!(host.connections(), 1);

    window.unlock();
    wait_for(&mut window, "db", RUNNING);
    assert_eq!(host.connections(), 2);

    // Locked while it waits.
    host.set_online(false);
    wait_for(&mut window, "db", RECONNECTING);
    window.press_lock();
    host.set_online(true);
    let connections = host.connections();
    window.advance_clock(Duration::from_secs(120));
    window.settle();
    assert_eq!(host.connections(), connections);
    window.unlock();
    wait_for(&mut window, "db", RUNNING);
}

#[gpui_kit::test]
async fn takes_changes_with_the_next_connection(cx: &mut TestAppContext) {
    let (before, after) = (free_port(), free_port());
    let (host, mut window) = open_one("changes", before, echo(), cx).await;
    toggle(&mut window, "db");
    wait_for(&mut window, "db", RUNNING);
    select(&mut window, "db");
    assert!(!window.is_there("port-forward-outdated"));
    change_first(&mut window, move |forward| {
        forward.rule = local(after, "db")
    });
    assert_eq!(
        window.label("port-forward-outdated").unwrap(),
        "Changes count from the next start."
    );
    assert!(answers(before) && !answers(after));
    host.hang_up();
    wait_for(&mut window, "db", RECONNECTING);
    window.advance_clock(Duration::from_secs(1));
    wait_for(&mut window, "db", RUNNING);
    assert!(answers(after) && !answers(before));
    assert!(!window.is_there("port-forward-outdated"));
}

#[gpui_kit::test]
async fn counts_what_goes_through(cx: &mut TestAppContext) {
    let log = Log::default();
    let writer = log.clone();
    // Also for the threads of Tokio.
    logging::subscriber("trace,russh=trace", move || writer.clone(), false).init();

    let port = free_port();
    // Nobody is there yet.
    let destination = free_port();
    let (host, mut window) = open_one("activity", port, destination, cx).await;
    select(&mut window, "db");
    assert!(activity(&mut window).is_empty());
    toggle(&mut window, "db");
    wait_for(&mut window, "db", RUNNING);
    let nothing = ["Open connections: 0", "Sent: 0 bytes", "Received: 0 bytes"];
    assert_eq!(activity(&mut window), nothing);

    drop(program(port));
    window.wait_until("it tells what is wrong", |window| {
        activity(window).last().unwrap() == "Last error: Just now: atlas cannot reach db:5432."
    });
    assert!(window.is_there("failure"));
    assert!(state(&mut window, "db").starts_with("Live for"));

    echo_on(TcpListener::bind((LOOPBACK, destination)).unwrap());
    let mut stream = program(port);
    let text = "x".repeat(1500);
    assert_eq!(talk(&mut stream, &text), text);
    let expected = [
        "Open connections: 1",
        "Sent: 1.5 KB",
        "Received: 1.5 KB",
        "Last error: Just now: atlas cannot reach db:5432.",
    ];
    window.wait_until("it counts", |window| activity(window) == expected);
    assert!(!window.is_there("failure"));

    // They count since the user has started it.
    host.hang_up();
    wait_for(&mut window, "db", RECONNECTING);
    assert_eq!(
        activity(&mut window)[..2],
        ["Open connections: 0", "Sent: 1.5 KB"]
    );
    wait_for(&mut window, "db", RUNNING);
    let mut stream = program(port);
    assert_eq!(talk(&mut stream, &text[..500]), text[..500]);
    window.wait_until("it goes on counting", |window| {
        activity(window)[1] == "Sent: 2 KB"
    });

    toggle(&mut window, "db");
    assert!(activity(&mut window).is_empty());
    toggle(&mut window, "db");
    wait_for(&mut window, "db", RUNNING);
    assert_eq!(activity(&mut window), nothing);
    let log = log.text();
    assert!(log.contains("port forward ended"), "{log}");
    // The time at the beginning can have these digits as well.
    let mut entries = log.lines().filter_map(|line| line.split_once(' '));
    assert!(!entries.any(|(_, entry)| entry.contains("5432")), "{log}");
}

#[gpui_kit::test]
async fn names_who_does_not_get_through(cx: &mut TestAppContext) {
    let (forbidden, back) = (free_port(), free_port());
    let closed = free_port();
    let host = LoginHost::new("forwards-forbidden", PASSWORD);
    let forwards = |atlas: &VaultHost| {
        vec![
            forward("back", atlas.id, remote(back, closed)),
            forward("forbidden", atlas.id, local(forbidden, "db")),
        ]
    };
    let mut window = open(&host, PASSWORD, forwards, cx).await;
    let closed = format!("This device cannot reach 127.0.0.1:{closed}.");
    for (name, port, failure) in [
        ("back", back, closed.as_str()),
        (
            "forbidden",
            forbidden,
            "atlas does not allow connections to db:5432.",
        ),
    ] {
        toggle(&mut window, name);
        wait_for(&mut window, name, RUNNING);
        select(&mut window, name);
        drop(program(port));
        let failure = format!("Last error: Just now: {failure}");
        window.wait_until("it tells what is wrong", |window| {
            *activity(window).last().unwrap() == failure
        });
    }
}

#[gpui_kit::test]
async fn leaves_nothing_behind_for_connections_that_wait(cx: &mut TestAppContext) {
    // Never says anything, so that it stays at the login.
    let (listener, silent) = silent_host();
    let (host, mut window) = open_one("silent-host", free_port(), echo(), cx).await;
    window.change_elsewhere(move |contents: &mut Contents| contents.hosts[0].port = silent);
    toggle(&mut window, "db");
    listener.set_nonblocking(true).unwrap();
    let mut connection = None;
    window.wait_until("it connects", |_| {
        connection = listener.accept().ok();
        connection.is_some()
    });
    assert_eq!(state(&mut window, "db"), "Connecting…");
    toggle(&mut window, "db");
    assert_eq!(state(&mut window, "db"), "Stopped");
    let (mut connection, _) = connection.unwrap();
    connection.set_nonblocking(false).unwrap();
    let limit = Some(Duration::from_secs(5));
    connection.set_read_timeout(limit).unwrap();
    // Until it has hung up.
    connection.read_to_end(&mut Vec::new()).unwrap();
    window.settle();
    assert_eq!(state(&mut window, "db"), "Stopped");
    assert_eq!(host.connections(), 0);
}

/// OpenSSH on the other side, which reaches machines that this one does not.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn carries_every_kind_over_the_test_host(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let atlas = host.named("atlas");
    let (hidden, socks, there, back) = (free_port(), free_port(), free_port(), free_port());
    let to = |bind, address, port| ForwardRule::Local {
        bind: endpoint(LOOPBACK, bind),
        destination: endpoint(address, port),
    };
    let bind = endpoint(LOOPBACK, socks);
    let forwards = vec![
        forward("local", atlas.id, to(hidden, "hidden-host", 22)),
        forward("socks", atlas.id, ForwardRule::Dynamic { bind }),
        forward("remote", atlas.id, remote(there, echo())),
        // Back to the same port on the host.
        forward("back", atlas.id, to(back, LOOPBACK, there)),
    ];
    let known = KnownHost {
        address: atlas.address.clone(),
        port: atlas.port,
        jump_host: None,
        keys: vec![host.host_key()],
    };
    let mut window = Window::open_with(vec![atlas], cx).await;
    window.change_elsewhere(|contents| {
        contents.known_hosts.push(known);
        contents.port_forwards = forwards;
    });
    window.click_area("Forwarding");
    let names = ["local", "socks", "remote", "back"];
    for name in names {
        toggle(&mut window, name);
        wait_for(&mut window, name, RUNNING);
    }

    let mut greeting = [0; 8];
    program(hidden).read_exact(&mut greeting).unwrap();
    assert_eq!(&greeting, b"SSH-2.0-");
    // The database says in one letter whether it can encrypt the connection.
    let mut database = through_socks(socks, "postgres");
    database.write_all(&[0, 0, 0, 8, 4, 210, 22, 47]).unwrap();
    let mut answer = [0];
    database.read_exact(&mut answer).unwrap();
    assert!(b"SN".contains(&answer[0]), "{answer:?}");
    assert_eq!(talk(&mut program(back), "there and back"), "there and back");

    for name in names {
        toggle(&mut window, name);
        assert_eq!(state(&mut window, name), "Stopped");
    }
    window.wait_until("the ports are free", |_| {
        ![hidden, socks, back].into_iter().any(answers)
    });
}
