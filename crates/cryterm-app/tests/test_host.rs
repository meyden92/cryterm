//! The app against the test host. `just test-e2e` starts it and runs these.

mod support;

use std::{cell::Cell, fs, process::Command, rc::Rc, time::Duration};

use cryterm_app::{Host, SessionState, logging};
use cryterm_ssh::EndReason;
use gpui_kit::{ElementId, TestAppContext, test::TestWindowExt};
use support::{generate_key, log::Log, network::Network, session::Window, test_host::TestHost};
use tracing_subscriber::util::SubscriberInitExt;

/// How long Ctrl+C may take during a flood. A debug build needs up to 3 s to show
/// what is still on its way; a slow machine gets several times that. More output
/// on its way than intended takes longer.
const INTERRUPT_LIMIT: Duration = Duration::from_secs(20);

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn runs_commands_after_the_host_key_is_confirmed(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::open(host.target(), cx).await;
    window.wait_for_state(SessionState::AwaitingHostKey);
    let details = window.label("host-key").expect("a dialog");
    assert_eq!(
        details,
        format!(
            "Address: 127.0.0.1\nPort: 52222\nKey type: ssh-ed25519\nFingerprint: {}",
            host.fingerprint()
        )
    );

    window.click("accept-host-key");
    window.wait_for_state(SessionState::Connected);
    window.wait_until("the dialog is closed", |window| {
        window.label("host-key").is_none()
    });
    window.wait_for_prompt();
    window.run_command("echo $((6 * 7)) $TERM");
    window.wait_until("the output is on the screen", |window| {
        window.screen().contains("\n42 xterm-256color\n")
    });
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn does_not_log_in_unless_the_host_key_is_accepted(cx: &mut TestAppContext) {
    let host = TestHost::exclusive();
    let before = host.log().len();
    let mut window = Window::open(host.target(), cx).await;
    let reject: [fn(&mut Window); 3] = [
        // The preselected button.
        |window| window.press("enter"),
        |window| window.press("escape"),
        |window| window.click("reject-host-key"),
    ];
    for reject in reject {
        window.wait_for_state(SessionState::AwaitingHostKey);
        reject(&mut window);
        window.wait_for_end(EndReason::HostKeyRejected);
        window.wait_until("the dialog is closed", |window| {
            window.label("host-key").is_none()
        });
        window.click("reconnect");
    }
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.close();

    let log = host.wait_for_log(before, "Connection closed by", 4);
    assert!(!log.contains("Accepted publickey"), "{log}");
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn tells_when_the_host_rejects_the_key(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let target = host.target_with_key(&generate_key("stranger", ""));
    let mut window = Window::open(target, cx).await;
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.click("accept-host-key");
    window.wait_for_end(EndReason::AuthenticationRejected);
    let notice = "The host rejected the login as dev with this key.".to_owned();
    assert_eq!(window.label("session-notice"), Some(notice));
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn insists_on_the_host_key_it_has_accepted(cx: &mut TestAppContext) {
    let host = TestHost::exclusive();
    let mut window = Window::connected(&host, cx).await;
    window.run_command("exit 3");
    window.wait_for_end(EndReason::ClosedByHost {
        exit_status: Some(3),
    });

    // The same key again: no question.
    window.click("reconnect");
    window.wait_for_state(SessionState::Connected);
    window.wait_for_prompt();
    window.run_command("exit");
    window.wait_for_end(EndReason::ClosedByHost {
        exit_status: Some(0),
    });

    let _replaced = host.replace_host_key();
    let before = host.log().len();
    window.click("reconnect");
    window.wait_for_end(EndReason::HostKeyChanged);
    let notice = window.label("session-notice").expect("a notice");
    assert!(notice.contains("another key"), "{notice}");
    let log = host.wait_for_log(before, "Connection closed by", 1);
    assert!(!log.contains("Accepted publickey"), "{log}");
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn keeps_the_output_when_a_new_session_is_connected(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    // Leaves a charset behind that has no letters.
    window.run_command("echo last words; printf '\\033(0'; exit");
    window.wait_for_end(EndReason::ClosedByHost {
        exit_status: Some(0),
    });
    let screen = window.screen();
    assert!(screen.contains("\nlast words\n"), "{screen}");

    window.click("reconnect");
    window.wait_for_state(SessionState::Connected);
    window.wait_for_prompt();
    let kept = window.screen();
    assert!(kept.contains("\nlast words\n"), "{kept}");
    window.run_command("echo $((6 * 7))");
    window.wait_until("the new session answers", |window| {
        window.screen().contains("\n42\n")
    });
    window.wait_for_size_on_host();
}

/// The notice above the terminal takes away rows until the user reconnects.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn tells_a_new_session_the_size_after_the_notice_is_gone(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    // Long enough for the first session to be told the size.
    window.watch(Duration::from_millis(500));
    window.run_command("exit");
    window.wait_for_end(EndReason::ClosedByHost {
        exit_status: Some(0),
    });

    window.click("reconnect");
    window.wait_for_state(SessionState::Connected);
    window.wait_for_prompt();
    window.wait_for_size_on_host();
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn tells_the_host_the_size_of_the_terminal(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    window.wait_for_size_on_host();
    let first = window.size();
    window.resize(700., 400.);
    assert_ne!(window.size(), first);
    window.wait_for_size_on_host();

    // Many changes in a row, down to almost nothing: the last one counts.
    for step in 0..100 {
        window.resize(1000. - 9. * step as f32, 650. - 6. * step as f32);
        window.watch(Duration::from_millis(1));
    }
    window.resize(900., 500.);
    window.wait_for_size_on_host();
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn interrupts_a_flood_of_output(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    window.run_command("yes");
    // More than the history holds, so that it does not grow any more.
    window.watch(Duration::from_secs(3));
    assert!(window.screen().contains("\ny\ny\n"));
    let before = memory_in_kib();
    window.watch(Duration::from_secs(5));
    let growth = memory_in_kib().saturating_sub(before);

    assert!(growth < 32 * 1024, "grew by {growth} KiB");

    window.press("ctrl-c");
    window.wait_until_within(INTERRUPT_LIMIT, "the shell is back", |window| {
        window.screen().trim_end().ends_with("dev@test-host:~$")
    });
    window.run_command("clear; echo $((6 * 7))");
    window.wait_until("the shell answers", |window| {
        window.screen().contains("42\n")
    });
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn answers_the_requests_of_a_program_in_order(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    window.run_command(
        "stty raw -echo; printf '\\033[5n\\033[c'; \
         answer=$(head -c 9 | od -An -c | tr -d ' '); stty sane; echo $answer",
    );
    window.wait_until("the program has its answers", |window| {
        window.screen().contains("\n033[0n033[?6c\n")
    });
}

/// The answers must neither displace nor delay what the user types.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn interrupts_a_flood_of_requests(cx: &mut TestAppContext) {
    let log = Log::default();
    let writer = log.clone();
    logging::subscriber("", move || writer.clone(), false).init();

    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    let before = log.text().len();
    window.run_command("yes $'\\e[c'");
    window.watch(Duration::from_secs(3));
    assert!(!window.screen().contains("dev@test-host:~$"));

    window.press("ctrl-c");
    // Late answers end up behind the prompt.
    window.wait_until_within(INTERRUPT_LIMIT, "the shell is back", |window| {
        window.screen().contains("dev@test-host:~$")
    });
    assert_eq!(&log.text()[before..], "");
}

/// How much memory this process occupies.
fn memory_in_kib() -> u64 {
    let output = Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .expect("ps runs");
    let output = String::from_utf8(output.stdout).unwrap();
    output.trim().parse().expect("a number")
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn notices_that_the_host_is_gone(cx: &mut TestAppContext) {
    let host = TestHost::exclusive();
    let mut target = host.target();
    target.timings.keepalive_interval = Duration::from_millis(300);
    let mut window = Window::connected_to(target, cx).await;
    // An idle session stays open for longer than it takes to give up.
    window.watch(Duration::from_secs(3));
    assert_eq!(window.state(), SessionState::Connected);

    let _paused = host.pause();
    window.wait_for_end(EndReason::ConnectionLost);
    let notice = "The connection to the host was lost.".to_owned();
    assert_eq!(window.label("session-notice"), Some(notice));
}

/// The network swallows everything from one moment on, even what is left of a
/// large paste. russh sends no keepalives while it cannot write.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn notices_that_the_network_is_gone_in_the_middle_of_a_paste(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut target = host.target();
    let network = Network::to(target.port);
    target.port = network.port;
    target.timings.keepalive_interval = Duration::from_millis(300);
    let mut window = Window::connected_to(target, cx).await;

    network.cut();
    window.paste("x".repeat(2_000_000));
    window.wait_for_end(EndReason::ConnectionLost);
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn takes_no_time_away_while_the_user_decides(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut target = host.target();
    target.timings.connect_timeout = Duration::from_secs(3);
    let mut window = Window::open(target, cx).await;
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.watch(Duration::from_secs(4));
    window.click("accept-host-key");
    window.wait_for_state(SessionState::Connected);
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn says_goodbye_when_the_window_is_closed(cx: &mut TestAppContext) {
    let host = TestHost::exclusive();
    let before = host.log().len();
    let window = Window::connected(&host, cx).await;
    window.close();
    host.wait_for_log(before, "Received disconnect from", 1);
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn keeps_the_session_out_of_the_log(cx: &mut TestAppContext) {
    let log = Log::default();
    let writer = log.clone();
    logging::subscriber("trace,russh=trace", move || writer.clone(), false).init();

    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    window.run_command("echo top-$((6 * 7))-secret; exit");
    window.wait_for_end(EndReason::ClosedByHost {
        exit_status: Some(0),
    });
    assert!(window.screen().contains("top-42-secret"));

    let log = log.text();
    assert!(log.contains("session ended"), "{log}");
    let key = fs::read_to_string(host.key_path()).unwrap();
    let key = key.lines().nth(1).unwrap();
    for secret in ["secret", key, "DEBUG russh", "TRACE russh"] {
        assert!(!log.contains(secret), "{secret:?} is in the log:\n{log}");
    }
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn marks_only_a_connected_session_as_live(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::open(host.target(), cx).await;
    let live = Some("Live".to_owned());
    window.wait_for_state(SessionState::AwaitingHostKey);
    assert_ne!(window.tabs()[1].1, live);

    window.click("accept-host-key");
    window.wait_for_state(SessionState::Connected);
    assert_eq!(window.tabs()[1].1, live);

    window.wait_for_prompt();
    window.run_command("exit");
    window.wait_for_end(EndReason::ClosedByHost {
        exit_status: Some(0),
    });
    assert_eq!(window.tabs()[1].1, Some("Ended".to_owned()));
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn goes_on_while_the_vault_is_shown(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    window.wait_for_size_on_host();
    let before = window.size();
    window.run_command("sleep 1; echo $((6 * 7))");

    window.click_tab(0);
    window.resize(900., 600.);
    window.wait_until("the output is there", |window| {
        window.screen().contains("\n42\n")
    });

    window.click_tab(1);
    assert!(window.screen().contains("\n42\n"));
    assert_ne!(window.size(), before);
    window.wait_for_size_on_host();
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn leaves_the_keyboard_alone_while_its_tab_is_not_shown(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    // It has the same address, so nobody asks for its key again.
    let second = Host::from(host.target());
    window.tab = window.sessions(|sessions, window, cx| {
        sessions.connect(&second, window, cx);
        let tab = sessions.active().cloned();
        sessions.show(None, window, cx);
        tab
    });
    // Nothing arrives from the network before the click.
    window.click_area("Keys");
    window.wait_for_state(SessionState::Connected);
    assert_eq!(window.shown_tab(), "Vault");
    assert!(window.navigation_focused());

    window.click_tab(2);
    assert_eq!(window.terminal_focused(), Some(true));
    window.wait_for_prompt();
    window.run_command("echo $((6 * 7))");
    window.wait_until("the shell answers", |window| {
        window.screen().contains("\n42\n")
    });
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn leads_to_a_live_session_and_ends_it(cx: &mut TestAppContext) {
    let test_host = TestHost::shared();
    let atlas = Host {
        name: "atlas".to_owned(),
        ..test_host.target().into()
    };
    let mut window = Window::open_with(vec![atlas.clone()], None, cx).await;
    let card = ElementId::from(atlas.id);
    let live = |window: &mut Window| {
        window.draw();
        let id = ElementId::from(atlas.id);
        window.update(|window, _| {
            let mark = window.within(id).try_find("live")?;
            mark.label().map(str::to_owned)
        })
    };
    window.update(|window, cx| window.double_click(card, cx));
    window.tab = window.sessions(|sessions, _, _| sessions.active().cloned());
    window.wait_for_state(SessionState::AwaitingHostKey);
    assert_eq!(window.label("running-time"), None);
    window.click("accept-host-key");
    window.wait_for_state(SessionState::Connected);

    // Its own tab does not lead to itself.
    assert_eq!(window.label("open-terminal"), None);
    assert_eq!(window.label("connect"), None);
    window.click_tab(0);
    assert_eq!(live(&mut window), Some("Live".to_owned()));
    window.click("open-terminal");
    assert_eq!(window.shown_tab(), "atlas");
    assert_eq!(window.terminal_focused(), Some(true));

    window.click("disconnect");
    window.wait_for_end(EndReason::ClosedByUser);
    let notice = "You closed the session.".to_owned();
    assert_eq!(window.label("session-notice"), Some(notice));
    assert_eq!(window.tabs().len(), 2);
    assert_eq!(window.label("running-time"), None);
    assert_eq!(window.label("disconnect"), None);
    window.click_tab(0);
    assert_eq!(live(&mut window), None);
    assert_eq!(window.label("connect"), Some("Connect".to_owned()));
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn tells_for_how_long_a_session_has_been_running(cx: &mut TestAppContext) {
    const MINUTE: Duration = Duration::from_secs(60);
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    let mut running_time = |later: Duration| {
        window.advance_clock(later);
        window.label("running-time").unwrap()
    };
    assert_eq!(running_time(Duration::ZERO), "Live for less than 1 min");
    assert_eq!(running_time(MINUTE), "Live for 1 min");
    assert_eq!(running_time(MINUTE * 58), "Live for 59 min");
    assert_eq!(running_time(MINUTE), "Live for 1 h 0 min");
    assert_eq!(running_time(MINUTE * 74), "Live for 2 h 14 min");

    // Nothing else redraws the window while the Session is idle.
    let changes = Rc::new(Cell::new(0));
    let counter = Rc::clone(&changes);
    let tab = window.tab.clone().unwrap();
    let _changes =
        window.update(|_, cx| cx.observe(&tab, move |_, _| counter.set(counter.get() + 1)));
    window.advance_clock(MINUTE);
    assert_eq!(changes.get(), 1);
}
