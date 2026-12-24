//! The app against the test host. `just test-e2e` starts it and runs these.

mod support;

use std::{
    cell::Cell,
    collections::BTreeMap,
    fs,
    process::Command,
    rc::Rc,
    time::{Duration, Instant},
};

use cryterm_app::{SessionState, host_element_id, logging};
use cryterm_ssh::EndReason;
use cryterm_terminal::UserInput;
use cryterm_vault::{
    AutoLock, Backspace, Contents, FontSize, HostLogin, Identity, IdentityId, KeyId, Login,
    Snippet, SnippetId,
};
use gpui_kit::{
    Bounds, Hsla, MouseButton, OperatingSystem, Pixels, Role, TestAppContext, px, rgb,
    test::{ClickOptions, TestWindowExt},
};
use support::{
    generate_key,
    log::Log,
    network::Network,
    session::{Window, run_on},
    test_host::{GUEST_PASSWORD, TestHost},
    vault_host::{VaultHost, VaultKey},
};
use tracing_subscriber::util::SubscriberInitExt;

/// How long Ctrl+C may take during a flood. A debug build needs up to 2 s to show
/// what is still on its way; a slow machine gets several times that. More output
/// on its way than intended takes longer.
const INTERRUPT_LIMIT: Duration = Duration::from_secs(20);

/// The way of a user who starts with an empty Vault.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn connects_to_a_new_host_with_an_imported_key(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click("new-host");
    window.input("atlas");
    for (field, text) in [("host-address", "127.0.0.1"), ("host-user", "dev")] {
        window.click(field);
        window.input(text);
    }
    window.click("host-port");
    for _ in 0..2 {
        window.press("backspace");
    }
    window.input("52222");
    // There is no key yet, so the menu leads to the import.
    window.focus("choose-key");
    for key in ["enter", "down", "down", "enter"] {
        window.press(key);
    }
    window.click("import-files");
    window.choose_files(Some(vec![host.key_path()]));
    window.toggle_palette();
    window.choose("hosts");
    window.focus("choose-key");
    for key in ["enter", "down", "down", "enter"] {
        window.press(key);
    }
    window.click("save-host");
    window.click("connect");
    window.look_at_shown();
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.click("accept-host-key");
    window.wait_for_state(SessionState::Connected);
    window.wait_for_prompt();
    window.run_command("echo $((6 * 7))");
    window.wait_until("the shell answers", |window| {
        window.screen().contains("\n42\n")
    });

    // Deleting the Host does not end its session.
    window.click_tab(0);
    window.click("delete-host");
    assert!(window.is_there("no-hosts"));
    assert_eq!(window.tiles("live-sessions").len(), 1);
    window.click_tab(1);
    window.run_command("echo $((7 * 7))");
    window.wait_until("the shell answers", |window| {
        window.screen().contains("\n49\n")
    });
}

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

/// The first line would otherwise get the second one as the answer.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn runs_the_lines_of_a_snippet_after_the_answer_to_the_first(cx: &mut TestAppContext) {
    let mut window = Window::connected(&TestHost::shared(), cx).await;
    let snippet = "read answer\necho \"got $answer\"\ntr a-z A-Z <<'END'\nÄpfel 🍏\nEND\n";
    // Only bash wants pasted text framed.
    for (shell, prompt) in [("clear", "-host:~$"), ("clear; PS1='dash> ' dash", "dash>")] {
        window.run_command(shell);
        window.wait_until("the shell is ready", |window| {
            let screen = window.screen();
            screen.trim_end().ends_with(prompt) && !screen.contains("clear")
        });
        window.enter(UserInput::Run(snippet.to_owned()));
        // What comes too early would be a part of the answer.
        window.watch(Duration::from_millis(300));
        assert!(!window.screen().contains("\ngot"), "{}", window.screen());
        window.run_command("blue");
        window.wait_until("the other lines have run", |window| {
            window.screen().contains("\ngot blue\nÄPFEL 🍏\n")
        });
    }
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn inserts_a_snippet_into_the_line_of_the_shell(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    window.change_elsewhere(|contents| {
        contents.snippets.push(Snippet {
            id: SnippetId::random(),
            name: "greet".to_owned(),
            command: "echo first-$((1 + 1))\necho second-$((1 + 1))\n".to_owned(),
            group: None,
            defaults: BTreeMap::new(),
            deleted_at: None,
        });
    });
    window.wait_for_prompt();
    window.toggle_palette();
    window.input("greet");
    window.hold_enter();
    window.wait_until("bash shows both lines", |window| {
        window.screen().contains("echo second-$((1 + 1))")
    });
    window.watch(Duration::from_millis(300));
    assert!(!window.screen().contains("first-2"));
    window.press("enter");
    window.wait_until("both have run", |window| {
        window.screen().contains("\nfirst-2\nsecond-2\n")
    });
}

/// Its lines arrive before the shell has shown its first prompt.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn runs_a_snippet_on_new_sessions_also_behind_a_jump_host(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let atlas = host.named("atlas");
    let cellar = host.hidden("cellar", &atlas);
    let mut window = Window::open_with(vec![atlas, cellar], cx).await;
    window.change_elsewhere(|contents| {
        contents.snippets.push(Snippet {
            id: SnippetId::random(),
            name: "greet".to_owned(),
            command: "read answer\necho \"got $answer\"\nhostname".to_owned(),
            group: None,
            defaults: BTreeMap::new(),
            deleted_at: None,
        });
    });
    window.click_area("Snippets");
    let row = window.elements(Role::ListBoxOption).remove(0);
    let row = row.path().last().unwrap().clone();
    window.update(|window, cx| window.click(row, cx));
    window.click("run-on-hosts");
    for name in ["atlas", "cellar"] {
        let mut boxes = window.elements(Role::CheckBox).into_iter();
        let host = boxes.find(|it| it.label().is_some_and(|label| label.starts_with(name)));
        let host = host.unwrap().path().last().unwrap().clone();
        window.update(|window, cx| window.click(host, cx));
        window.settle();
    }
    window.click("submit-form");
    assert_eq!(window.titles(), ["Vault", "atlas", "cellar"]);
    for (tab, name) in [(1, "test-host"), (2, "hidden-host")] {
        window.click_tab(tab);
        window.look_at_shown();
        while window.state() != SessionState::Connected {
            window.wait_until("the host goes on", |window| {
                window.state() != SessionState::Connecting
            });
            if window.state() == SessionState::AwaitingHostKey {
                window.click("accept-host-key");
            }
        }
        window.input("blue");
        window.press("enter");
        window.wait_until("the other lines have run", |window| {
            window.screen().contains(&format!("\ngot blue\n{name}\n"))
        });
    }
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
    let notice = "The host rejected the login as dev.".to_owned();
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

/// Two Hosts with one Identity, whose key changes while a session is running.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn logs_in_to_several_hosts_with_one_identity(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let other = VaultKey::generate("identity-other");
    let mut hosts = vec![
        host.named("atlas"),
        host.named("harbor"),
        host.named("owner of the other key").with_key(other.clone()),
    ];
    let right = hosts[0].key.clone();
    let admin = Identity {
        id: IdentityId::random(),
        name: "admin".to_owned(),
        login: Login {
            user: "dev".to_owned(),
            key: Some(other.id),
            password: None,
        },
        deleted_at: None,
    };
    for host in &mut hosts[..2] {
        host.key = right.clone();
        host.login = HostLogin::Identity(admin.id);
    }
    let mut window = Window::open_with(hosts.clone(), cx).await;
    let change = |window: &mut Window, key: KeyId| {
        let mut admin = admin.clone();
        admin.login.key = Some(key);
        window.vault(|vault, cx| {
            let change = |contents: &mut Contents| contents.identities = vec![admin];
            vault.change(change, cx).detach();
        });
        window.advance_clock(Duration::ZERO);
    };
    let connect = |window: &mut Window, host: &VaultHost, state: SessionState| {
        window.sessions(|sessions, window, cx| sessions.open_another(host, window, cx));
        window.look_at_shown();
        window.wait_until("the host has answered", |window| {
            if window.asks_for_host_key() {
                window.click("accept-host-key");
            }
            window.state() == state
        });
    };
    change(&mut window, right.id);
    for host in &hosts[..2] {
        connect(&mut window, host, SessionState::Connected);
        window.wait_for_prompt();
    }

    // The new key counts for both, but not for a session that is running.
    change(&mut window, other.id);
    window.run_command("echo still-$((40 + 2))");
    window.wait_until("the shell answers", |window| {
        window.screen().contains("still-42")
    });
    let rejected = SessionState::Ended(EndReason::AuthenticationRejected);
    for host in &hosts[..2] {
        connect(&mut window, host, rejected);
    }
    change(&mut window, right.id);
    for host in &hosts[..2] {
        connect(&mut window, host, SessionState::Connected);
    }
}

/// A Host with nothing but a user, over a wrong password to a saved one.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn asks_for_the_password_until_it_is_saved(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let guest = host.guest();
    let mut window = Window::open(guest.clone(), cx).await;
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.click("accept-host-key");
    window.wait_for_state(SessionState::AwaitingLogin);
    window.input("wrong");
    window.press("enter");
    window.wait_until("the host rejects it", |window| {
        window.label("password-reason").as_deref()
            == Some("The host has rejected the password. Try again.")
    });
    window.click("save-password");
    window.focus("login-password");
    window.input(GUEST_PASSWORD);
    window.press("enter");
    window.wait_for_state(SessionState::Connected);
    window.wait_for_prompt();

    window.sessions(|sessions, window, cx| sessions.open_another(&guest, window, cx));
    window.look_at_shown();
    window.wait_until("the session goes on", |window| {
        window.state() != SessionState::Connecting
    });
    assert_eq!(window.state(), SessionState::Connected);
    window.wait_for_prompt();
    window.run_command("whoami");
    window.wait_until("the shell answers", |window| {
        window.screen().contains("\nguest\n")
    });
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

/// Every step has a cost of its own, however little it shows. In a test that is
/// a whole frame, so many steps keep Ctrl+C waiting.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn shows_much_output_in_few_steps(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    let session = window.session.clone().expect("a session");
    let steps = Rc::new(Cell::new(0));
    let _subscription = window.update(|_, cx| {
        let terminal = session.read(cx).terminal().clone();
        let steps = steps.clone();
        cx.observe(&terminal, move |_, _| steps.set(steps.get() + 1))
    });
    // More than 100 KiB in tiny packets.
    window.run_command("for i in $(seq 20000); do echo $i; done");
    window.wait_until("the last line is on the screen", |window| {
        window.screen().contains("\n20000\n")
    });
    assert!(steps.get() < 300, "{} steps", steps.get());
}

/// The tests that skip minutes rely on it. A pause in the time of GPUI would stop
/// the clock 2500 times here, each time for a whole frame.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn does_not_hold_up_the_clock_while_the_host_writes(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    window.run_command("yes");
    window.wait_until("the flood is on the screen", |window| {
        window.screen().contains("\ny\ny\n")
    });
    let started = Instant::now();
    window.advance_clock(Duration::from_secs(10));
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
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

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn leaves_tab_to_the_program_while_connected(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    window.run_command("stty raw -echo; echo ready; head -c 4 | od -An -c; stty sane");
    window.wait_until("the program reads", |window| {
        window.screen().contains("\nready")
    });
    window.press("tab");
    window.press("shift-tab");
    window.wait_until("the program has got both keys", |window| {
        window.screen().contains("\\t 033   [   Z")
    });
    assert_eq!(window.terminal_focused(), Some(true));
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
    window.wait_for_state(SessionState::WaitingToReconnect);
    let notice = "The connection to the host was lost. CryTerm tries again by itself.".to_owned();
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
    window.wait_for_state(SessionState::WaitingToReconnect);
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
    let second = window.add(host.target()).await;
    window.session = window.sessions(|sessions, window, cx| {
        sessions.connect(&second, window, cx);
        let session = sessions.active_terminal(cx)?.session().cloned();
        sessions.show(None, window, cx);
        session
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

/// The form lies above the tab, for example because the files for an import were
/// chosen late.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn asks_about_the_host_key_once_a_form_is_closed(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click_area("Keys");
    window.click("new-key");
    let target = window.add(host.target()).await;
    window.sessions(|sessions, window, cx| sessions.connect(&target, window, cx));
    window.look_at_shown();
    window.wait_for_state(SessionState::AwaitingHostKey);
    assert!(!window.asks_for_host_key());
    window.click("cancel-form");
    assert!(window.asks_for_host_key());
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn asks_for_a_passphrase_after_the_question_about_a_host_key(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click_area("Keys");
    window.click("import-files");
    let target = window.add(host.target()).await;
    window.sessions(|sessions, window, cx| sessions.connect(&target, window, cx));
    window.look_at_shown();
    window.wait_for_state(SessionState::AwaitingHostKey);
    let key = generate_key("late-import", "an invented passphrase");
    window.choose_files(Some(vec![key]));
    assert!(window.asks_for_host_key());
    assert!(!window.is_there("submit-form"));
    window.click("accept-host-key");
    assert!(window.is_there("submit-form"));
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn asks_about_the_host_key_only_while_its_tab_is_shown(cx: &mut TestAppContext) {
    let host = TestHost::exclusive();
    let before = host.log().len();
    let mut window = Window::open(host.target(), cx).await;
    // Nothing arrives from the network before the click.
    window.click_tab(0);
    window.wait_for_state(SessionState::AwaitingHostKey);
    let waiting = Some("Needs an answer".to_owned());
    assert_eq!(window.tabs()[1].1, waiting);
    assert!(!window.asks_for_host_key());

    window.click_tab(1);
    assert!(window.asks_for_host_key());
    let dialog = window.update(|window, _| window.find("surface").bounds());
    assert_eq!(dialog.size.width, px(660.));

    // Goes away at once and comes back, however often the user looks elsewhere.
    for _ in 0..3 {
        window.click_tab(0);
        assert!(!window.asks_for_host_key());
        window.press("enter");
        window.press("escape");
        assert_eq!(window.state(), SessionState::AwaitingHostKey);
        assert_eq!(window.tabs()[1].1, waiting);
        window.click_tab(1);
        assert!(window.asks_for_host_key());
    }
    window.watch(Duration::from_millis(500));
    assert_eq!(window.state(), SessionState::AwaitingHostKey);
    assert!(!host.log()[before..].contains("Accepted publickey"));

    window.click("accept-host-key");
    window.wait_for_state(SessionState::Connected);
    assert!(!window.asks_for_host_key());
    assert_eq!(window.terminal_focused(), Some(true));
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn forgets_the_question_when_its_session_is_over(cx: &mut TestAppContext) {
    let host = TestHost::exclusive();
    let before = host.log().len();
    let mut window = Window::open(host.target(), cx).await;
    window.wait_for_state(SessionState::AwaitingHostKey);
    assert!(window.asks_for_host_key());
    window.close_tab(1);
    assert!(!window.asks_for_host_key());
    assert_eq!(window.titles(), ["Vault"]);
    host.wait_for_log(before, "Connection closed by", 1);

    let second = window.add(host.target()).await;
    window.sessions(|sessions, window, cx| sessions.connect(&second, window, cx));
    window.look_at(1);
    window.wait_for_state(SessionState::AwaitingHostKey);
    assert!(window.asks_for_host_key());
    host.hang_up();
    window.wait_for_end(EndReason::ConnectionLost);
    assert!(!window.asks_for_host_key());
    assert!(!host.log()[before..].contains("Accepted publickey"));
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn asks_once_for_two_tabs_of_a_host(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let target = host.target();
    let mut window = Window::open_with(vec![target.clone()], cx).await;
    for position in [1, 2] {
        window.sessions(|sessions, window, cx| sessions.open_another(&target, window, cx));
        window.look_at(position);
        window.wait_for_state(SessionState::AwaitingHostKey);
    }
    window.click("accept-host-key");
    window.wait_for_state(SessionState::Connected);
    window.look_at(1);
    window.wait_for_state(SessionState::Connected);
    window.click_tab(1);
    assert!(!window.asks_for_host_key());
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn trusts_one_key_of_a_host_even_if_two_were_asked_about(cx: &mut TestAppContext) {
    let host = TestHost::exclusive();
    let before = host.log().len();
    let target = host.target();
    let mut window = Window::open_with(vec![target.clone()], cx).await;
    window.sessions(|sessions, window, cx| sessions.open_another(&target, window, cx));
    window.look_at(1);
    window.wait_for_state(SessionState::AwaitingHostKey);

    let _replaced = host.replace_host_key();
    window.sessions(|sessions, window, cx| sessions.open_another(&target, window, cx));
    window.look_at(2);
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.click("accept-host-key");
    window.wait_for_state(SessionState::Connected);

    window.look_at(1);
    window.wait_for_end(EndReason::HostKeyChanged);
    window.click_tab(1);
    assert!(!window.asks_for_host_key());
    window.watch(Duration::from_millis(500));
    assert_eq!(
        window.state(),
        SessionState::Ended(EndReason::HostKeyChanged)
    );
    let log = host.log().split_off(before);
    assert_eq!(log.matches("Accepted publickey").count(), 1, "{log}");
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn types_into_the_shown_terminal_while_another_session_connects(cx: &mut TestAppContext) {
    let host = TestHost::exclusive();
    let mut window = Window::connected(&host, cx).await;
    let second = window.add(host.target()).await;
    // The other session cannot get any further before something is typed.
    let paused = host.pause();
    window.sessions(|sessions, window, cx| sessions.connect(&second, window, cx));
    window.click_tab(1);
    window.look_at(2);
    assert_eq!(window.state(), SessionState::Connecting);

    let mut typed = String::from("echo ");
    window.input(&typed);
    drop(paused);
    let mut letters = ('a'..='z').cycle();
    // Goes on for a while after the other session is connected.
    let mut left = 20;
    window.wait_until("enough is typed", |window| {
        let letter = letters.next().unwrap().to_string();
        window.input(&letter);
        typed.push_str(&letter);
        if window.state() == SessionState::Connected {
            left -= 1;
        }
        left == 0
    });
    assert_eq!(window.shown_tab(), "127.0.0.1");
    assert_eq!(window.terminal_focused(), Some(true));
    window.wait_for_prompt();

    window.look_at(1);
    window.press("enter");
    let output = typed.strip_prefix("echo ").unwrap().to_owned();
    window.wait_until("the command has run", |window| {
        // Once as the command and once as its output, wrapped or not.
        let screen = window.screen().replace('\n', "");
        screen.matches(&output).count() == 2
    });
}

/// Every session prints as fast as it can.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn stays_usable_while_two_sessions_flood_it(cx: &mut TestAppContext) {
    let host = TestHost::exclusive();
    let before = host.log().len();
    let mut window = Window::connected(&host, cx).await;
    window.run_command("yes");
    let target = window.add(host.target()).await;
    window.sessions(|sessions, window, cx| sessions.connect(&target, window, cx));
    window.look_at(2);
    window.wait_for_state(SessionState::Connected);
    window.wait_for_prompt();
    window.run_command("yes");
    for position in [1, 2, 0, 1] {
        window.look_at(position.max(1));
        window.wait_until("the flood is on the screen", |window| {
            window.screen().contains("\ny\ny\n")
        });
        let started = Instant::now();
        window.click_tab(position);
        assert_eq!(window.terminal_focused(), (position > 0).then_some(true));
        window.watch(Duration::from_millis(100));
        let elapsed = started.elapsed();
        assert!(elapsed < Duration::from_secs(1), "took {elapsed:?}");
    }

    window.close_tab(1);
    window.close_tab(1);
    assert_eq!(window.titles(), ["Vault"]);
    host.wait_for_log(before, "Received disconnect from", 2);
}

/// All sessions together get as much time as one, so that a turn of the event
/// loop takes no longer with more of them.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn shares_the_time_for_output_among_all_sessions(cx: &mut TestAppContext) {
    const SESSIONS: usize = 6;
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    window.run_command("yes");
    let target = window.add(host.target()).await;
    for position in 2..=SESSIONS {
        window.sessions(|sessions, window, cx| sessions.open_another(&target, window, cx));
        window.look_at(position);
        window.wait_for_state(SessionState::Connected);
        window.wait_for_prompt();
        window.run_command("yes");
    }
    window.click_tab(0);
    window.watch(Duration::from_secs(1));

    let mut turns = window.time_turns(100);
    turns.sort();
    // All of them together may take 4 ms, and a turn has some more to do.
    let median = turns[turns.len() / 2];
    assert!(
        median < Duration::from_millis(12),
        "a turn takes {median:?}"
    );
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn resizes_a_full_screen_program_when_its_tab_is_shown_again(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    // vim loses its start screen when the size changes.
    window.wait_for_size_on_host();
    window.run_command("vim -u NONE");
    window.wait_until("vim is there", |window| {
        window.screen().contains("VIM - Vi IMproved")
    });
    let before = window.size();
    window.click_tab(0);
    window.resize(900., 600.);
    window.watch(Duration::from_millis(200));
    assert_eq!(window.size(), before);

    window.click_tab(1);
    let after = window.size();
    assert!(after.columns < before.columns && after.rows < before.rows);
    window.watch(Duration::from_millis(500));
    window.run_command(":echo &lines 'x' &columns");
    let size = format!("{} x {}", after.rows, after.columns);
    window.wait_until("vim knows the size", |window| {
        window.screen().ends_with(&size)
    });
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn says_goodbye_in_every_session_when_the_app_quits(cx: &mut TestAppContext) {
    let host = TestHost::exclusive();
    let before = host.log().len();
    let mut window = Window::connected(&host, cx).await;
    let target = window.add(host.target()).await;
    for position in [2, 3] {
        window.sessions(|sessions, window, cx| sessions.open_another(&target, window, cx));
        window.look_at(position);
        window.wait_for_state(SessionState::Connected);
    }
    // One is over by then.
    window.wait_for_prompt();
    window.run_command("exit");
    window.wait_for_end(EndReason::ClosedByHost {
        exit_status: Some(0),
    });
    let ended = host
        .wait_for_log(before, "Received disconnect from", 1)
        .len();
    window.quit();
    host.wait_for_log(before + ended, "Received disconnect from", 2);
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn stays_in_view_whatever_the_hosts_are_filtered_by(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    window.click_tab(0);
    window.click("filter");
    window.input("no host is called like this");
    assert!(window.is_there("no-match"));
    assert_eq!(window.tiles("live-sessions").len(), 1);
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn leads_to_a_live_session_and_ends_it(cx: &mut TestAppContext) {
    let test_host = TestHost::shared();
    let atlas = test_host.named("atlas");
    let mut window = Window::open_with(vec![atlas.clone()], cx).await;
    let card = host_element_id(atlas.id);
    let live = |window: &mut Window| {
        window.draw();
        let id = host_element_id(atlas.id);
        window.update(|window, _| {
            let mark = window.within(id).try_find("live")?;
            mark.label().map(str::to_owned)
        })
    };
    window.update(|window, cx| window.double_click(card, cx));
    window.look_at_shown();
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
async fn shows_in_the_list_which_host_is_live(cx: &mut TestAppContext) {
    let test_host = TestHost::shared();
    let atlas = test_host.target();
    let mut window = Window::open_with(vec![atlas.clone()], cx).await;
    window.click("show-list");
    let last_used = |window: &mut Window| {
        window.draw();
        window.update(|window, _| {
            let row = window.within(host_element_id(atlas.id));
            let text = row.find("last-used").label().unwrap().to_owned();
            (text, row.try_find("live").is_some())
        })
    };
    assert_eq!(last_used(&mut window), ("Never".to_owned(), false));
    window.update(|window, cx| window.double_click(host_element_id(atlas.id), cx));
    window.look_at_shown();
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.click_tab(0);
    assert_eq!(last_used(&mut window), ("Just now".to_owned(), false));
    window.click_tab(1);
    window.click("accept-host-key");
    window.wait_for_state(SessionState::Connected);
    window.click_tab(0);
    assert_eq!(last_used(&mut window), ("Live".to_owned(), true));

    window.click("disconnect");
    window.wait_for_end(EndReason::ClosedByUser);
    assert_eq!(last_used(&mut window), ("Just now".to_owned(), false));
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn tells_for_how_long_a_session_has_been_running(cx: &mut TestAppContext) {
    const MINUTE: Duration = Duration::from_secs(60);
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    // The clock goes on for hours without any input.
    window
        .vault(|vault, cx| {
            vault.change(
                |contents| contents.settings.auto_lock = AutoLock::WhenQuitting,
                cx,
            )
        })
        .await
        .unwrap();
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
    let session = window.session.clone().unwrap();
    let _changes =
        window.update(|_, cx| cx.observe(&session, move |_, _| counter.set(counter.get() + 1)));
    window.advance_clock(MINUTE);
    assert_eq!(changes.get(), 1);
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn keeps_the_shortcuts_from_the_host(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    window.input("echo ");
    window.toggle_palette();
    window.input("nothing of this");
    window.toggle_palette();
    assert_eq!(window.palette(), None);
    window.input("$((6 * 7))");
    window.press("enter");
    window.wait_until("the output is on the screen", |window| {
        window.screen().contains("\n42\n")
    });
    let screen = window.screen();
    assert!(screen.contains("$ echo $((6 * 7))\n"), "{screen}");
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn leaves_ctrl_and_altgr_to_the_host(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    run_on(OperatingSystem::Linux, cx);
    let mut window = Window::connected(&host, cx).await;
    window.run_command("stty raw -echo; head -c 3 | od -An -c | tr -d ' '; stty sane");
    window.watch(Duration::from_millis(500));
    for keys in ["ctrl-k", "ctrl-w", "ctrl-q"] {
        window.press(keys);
    }
    window.wait_until("the program has all three", |window| {
        window.screen().contains("\\v027021")
    });
    window.wait_for_prompt();

    // Linux reports only the character.
    window.input("echo 'l\\@{");
    window.run_on(OperatingSystem::Windows);
    for (key, character) in [
        ("ctrl-alt-ß->\\", "\\"),
        ("ctrl-alt-q->@", "@"),
        ("ctrl-alt-7->{", "{"),
    ] {
        window.press_altgr_on_windows(key, character);
    }
    window.input("w'");
    window.press("enter");
    window.wait_until("the characters are back", |window| {
        window.screen().contains("\nl\\@{\\@{w\n")
    });
    assert_eq!(window.palette(), None);
    assert_eq!(window.titles(), ["Vault", "127.0.0.1"]);
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn opens_the_palette_above_the_question_about_the_host_key(cx: &mut TestAppContext) {
    let host = TestHost::exclusive();
    let before = host.log().len();
    let mut window = Window::open(host.target(), cx).await;
    window.add(host.named("harbor")).await;
    window.look_at(1);
    window.wait_for_state(SessionState::AwaitingHostKey);

    window.toggle_palette();
    window.choose("no such thing");
    window.press("tab");
    window.press("enter");
    window.press("space");
    assert!(window.palette().is_some());
    window.press("escape");
    assert_eq!(window.palette(), None);
    assert!(window.asks_for_host_key());

    // Goes to another tab, whose question replaces this one.
    window.toggle_palette();
    window.choose("harbor");
    assert_eq!(window.shown_tab(), "harbor");
    assert_eq!(window.state(), SessionState::AwaitingHostKey);
    window.toggle_palette();
    window.choose("127");
    assert_eq!(window.shown_tab(), "127.0.0.1");
    assert!(window.asks_for_host_key());
    // The tabs are above the question, but below the palette.
    window.toggle_palette();
    window.click_tab(0);
    assert!(window.palette().is_some());
    assert_eq!(window.shown_tab(), "127.0.0.1");
    window.press("escape");
    assert!(window.asks_for_host_key());

    assert_eq!(window.state(), SessionState::AwaitingHostKey);
    assert!(!host.log()[before..].contains("Accepted publickey"));
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn asks_about_the_host_key_after_a_click_beside_the_palette(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::open(host.target(), cx).await;
    window.toggle_palette();
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.click_tab(0);
    window.choose("127");
    assert_eq!(window.palette(), None);
    assert!(window.asks_for_host_key());

    // The question is below the palette now.
    window.toggle_palette();
    window.click_tab(0);
    window.choose("127");
    assert!(window.asks_for_host_key());
    window.click_tab(0);
    assert_eq!(window.shown_tab(), "Vault");
    assert_eq!(window.state(), SessionState::AwaitingHostKey);
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn gives_the_terminal_the_keyboard_of_a_button_that_is_gone(cx: &mut TestAppContext) {
    let host = TestHost::exclusive();
    let mut window = Window::connected(&host, cx).await;
    let second = window.add(host.target()).await;
    let mut connect_from = |button, while_paused: fn(&mut Window)| {
        let paused = host.pause();
        window.sessions(|sessions, window, cx| sessions.open_another(&second, window, cx));
        window.look_at_shown();
        window.focus(button);
        while_paused(&mut window);
        assert_eq!(window.state(), SessionState::Connecting);
        drop(paused);
        window.wait_for_state(SessionState::Connected);
        let palette_is_open = window.palette().is_some();
        if palette_is_open {
            assert_eq!(window.terminal_focused(), Some(false));
            window.press("escape");
        }
        window.terminal_focused()
    };
    assert_eq!(connect_from("cancel-connecting", |_| {}), Some(true));
    let with_palette = connect_from("cancel-connecting", |window| window.toggle_palette());
    assert_eq!(with_palette, Some(true));
    // This one stays.
    assert_eq!(connect_from("toggle-side-panel", |_| {}), Some(false));
}

/// The keys that the user presses are meant for the palette.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn leaves_the_keyboard_to_the_palette(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::open(host.target(), cx).await;
    window.toggle_palette();
    window.wait_for_state(SessionState::AwaitingHostKey);
    assert!(!window.asks_for_host_key());
    window.input("vault");
    window.press("escape");
    assert_eq!(window.palette(), None);
    assert!(window.asks_for_host_key());
    window.click("accept-host-key");
    window.wait_for_state(SessionState::Connected);
    window.wait_for_prompt();
    window.run_command("exit");
    window.wait_for_end(EndReason::ClosedByHost {
        exit_status: Some(0),
    });

    window.click("reconnect");
    window.toggle_palette();
    window.wait_for_state(SessionState::Connected);
    window.choose("snippets");
    assert_eq!(window.shown_area(), "Snippets");
    window.click_tab(1);
    window.wait_for_prompt();
    assert!(!window.screen().contains("snippets"));

    window.run_command("exit 0");
    window.wait_for_end(EndReason::ClosedByHost {
        exit_status: Some(0),
    });
    // By keyboard, so that the button has it, which is gone after that.
    window.focus("reconnect");
    window.press("enter");
    window.toggle_palette();
    window.wait_for_state(SessionState::Connected);
    window.press("escape");
    assert_eq!(window.terminal_focused(), Some(true));
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn survives_the_end_of_the_session_that_the_palette_has_selected(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    window.run_command("sleep 1; exit");
    window.click_tab(0);
    window.toggle_palette();
    window.input("127");
    window.wait_for_end(EndReason::ClosedByHost {
        exit_status: Some(0),
    });
    window.press("enter");
    assert_eq!(window.shown_tab(), "127.0.0.1");
    assert!(window.label("session-notice").is_some());

    // Now even its tab is gone.
    window.click_tab(0);
    window.toggle_palette();
    window.input("127");
    window.sessions(|sessions, window, cx| {
        let tab = sessions.tabs()[0].entity_id();
        sessions.close(tab, window, cx);
    });
    window.press("enter");
    assert_eq!(window.palette(), None);
    assert_eq!(window.titles(), ["Vault"]);
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn finds_everything_while_two_sessions_flood_it(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    window.run_command("yes");
    let target = window.add(host.named("second")).await;
    window.sessions(|sessions, window, cx| sessions.connect(&target, window, cx));
    window.look_at(2);
    window.wait_for_state(SessionState::Connected);
    window.wait_for_prompt();
    window.run_command("yes");
    window.wait_until("the flood is on the screen", |window| {
        window.screen().contains("\ny\ny\n")
    });

    let started = Instant::now();
    for (search, title) in [("127", "127.0.0.1"), ("second", "second")] {
        window.toggle_palette();
        window.watch(Duration::from_millis(50));
        window.choose(search);
        assert_eq!(window.shown_tab(), title);
        assert_eq!(window.terminal_focused(), Some(true));
        window.watch(Duration::from_millis(50));
    }
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(2), "took {elapsed:?}");
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn shows_a_monitor_of_every_connected_session(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::open(host.target(), cx).await;
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.click_tab(0);
    assert_eq!(window.tile_labels("live-sessions"), [""; 0]);
    assert_eq!(window.label("live-heading"), None);

    window.click_tab(1);
    window.click("accept-host-key");
    window.wait_for_state(SessionState::Connected);
    window.wait_for_prompt();
    window.click_tab(0);
    let first = "127.0.0.1, Live for less than 1 min";
    assert_eq!(window.tile_labels("live-sessions"), [first]);
    assert_eq!(window.label("live-heading"), Some("Live".to_owned()));

    window.advance_clock(Duration::from_secs(120));
    let atlas = window.add(host.named("atlas")).await;
    window.sessions(|sessions, window, cx| {
        sessions.connect(&atlas, window, cx);
        sessions.show(None, window, cx);
    });
    let first = "127.0.0.1, Live for 2 min";
    window.look_at(2);
    assert_eq!(window.state(), SessionState::Connecting);
    assert_eq!(window.tile_labels("live-sessions"), [first]);
    window.wait_for_state(SessionState::Connected);
    let second = "atlas, Live for less than 1 min";
    assert_eq!(window.tile_labels("live-sessions"), [first, second]);
    window.sessions(|sessions, _, cx| sessions.reorder(1, 2, cx));
    assert_eq!(window.tile_labels("live-sessions"), [second, first]);

    window.look_at(2);
    window.click_tab(2);
    window.run_command("exit");
    window.wait_for_end(EndReason::ClosedByHost {
        exit_status: Some(0),
    });
    window.click_tab(0);
    assert_eq!(window.tile_labels("live-sessions"), [second]);
    window.close_tab(1);
    assert_eq!(window.tile_labels("live-sessions"), [""; 0]);
    assert_eq!(window.label("live-heading"), None);
}

/// Opens this many sessions with the test host, one after the other. Their tabs
/// are named "atlas", "atlas 2" and so on. The last one is shown.
async fn open_sessions<'a>(
    count: usize,
    host: &TestHost,
    cx: &'a mut TestAppContext,
) -> Window<'a> {
    let atlas = host.named("atlas");
    let mut window = Window::open_with(vec![atlas.clone()], cx).await;
    for position in 1..=count {
        window.sessions(|sessions, window, cx| sessions.open_another(&atlas, window, cx));
        window.look_at(position);
        if position == 1 {
            window.wait_for_state(SessionState::AwaitingHostKey);
            window.click("accept-host-key");
        }
        window.wait_for_state(SessionState::Connected);
        window.wait_for_prompt();
    }
    window
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn shows_the_other_live_sessions_beside_a_terminal(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = open_sessions(1, &host, cx).await;
    assert_eq!(window.label("also-live-heading"), None);
    let atlas = window.sessions(|sessions, _, cx| {
        let session = sessions.active_terminal(cx).unwrap().session().unwrap();
        session.read(cx).host().clone()
    });
    for position in [2, 3] {
        window.sessions(|sessions, window, cx| sessions.open_another(&atlas, window, cx));
        window.look_at(position);
        window.wait_for_state(SessionState::Connected);
        window.wait_for_prompt();
    }
    let label = |name: &str| format!("{name}, Live for less than 1 min");
    assert_eq!(
        window.label("also-live-heading"),
        Some("Also live".to_owned())
    );
    assert_eq!(
        window.tile_labels("also-live"),
        [label("atlas"), label("atlas 2")]
    );

    window.click_tile("also-live", 1);
    assert_eq!(window.shown_tab(), "atlas 2");
    assert_eq!(window.terminal_focused(), Some(true));
    assert_eq!(
        window.tile_labels("also-live"),
        [label("atlas"), label("atlas 3")]
    );

    // Its own end changes nothing for the others.
    window.look_at(2);
    window.run_command("exit");
    window.wait_for_end(EndReason::ClosedByHost {
        exit_status: Some(0),
    });
    assert_eq!(
        window.tile_labels("also-live"),
        [label("atlas"), label("atlas 3")]
    );
    window.click_tab(1);
    assert_eq!(window.tile_labels("also-live"), [label("atlas 3")]);

    // The panel for a Host is not about a Session.
    window.click_tab(0);
    assert_eq!(window.tile_labels("also-live"), [""; 0]);
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn leads_from_a_monitor_to_its_tab(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = open_sessions(2, &host, cx).await;
    for view in ["show-cards", "show-list"] {
        window.click_tab(0);
        window.click(view);
        window.click_tile("live-sessions", 1);
        assert_eq!(window.shown_tab(), "atlas 2");
        assert_eq!(window.terminal_focused(), Some(true));

        window.click_tab(0);
        window.wait_until("a tile has the keyboard", |window| {
            window.press("tab");
            window.tiles("live-sessions")[0].focused() == Some(true)
        });
        window.press("enter");
        assert_eq!(window.shown_tab(), "atlas");
        assert_eq!(window.terminal_focused(), Some(true));
    }
    // The key was not meant for the terminal.
    window.look_at(1);
    window.watch(Duration::from_millis(500));
    assert_eq!(window.screen().matches("dev@test-host:~$").count(), 1);
}

/// The first click already puts another tile below the pointer.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn stays_with_the_session_whose_monitor_is_double_clicked(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = open_sessions(3, &host, cx).await;
    window.click_tab(1);
    window.double_click_tile("also-live", 0);
    assert_eq!(window.shown_tab(), "atlas 2");
    assert_eq!(window.terminal_focused(), Some(true));
}

/// The areas filled with this color in the current frame.
fn filled(window: &mut Window, color: u32) -> Vec<Bounds<Pixels>> {
    window.draw();
    window.update(|window, _| {
        let color = Hsla::from(rgb(color)).into();
        let scale = window.scale_factor();
        let quads = window.painted_quads().into_iter();
        let filled = quads.filter(|quad| quad.background == color);
        filled
            .map(|quad| {
                let bounds = quad.bounds.intersect(&quad.content_mask.bounds);
                bounds.map(|length| px(length.as_f32() / scale))
            })
            .collect()
    })
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn shows_a_full_screen_of_200_columns_as_a_monitor_without_resizing_it(
    cx: &mut TestAppContext,
) {
    let host = TestHost::shared();
    let mut window = open_sessions(2, &host, cx).await;
    window.click_tab(1);
    window.look_at(1);
    window.resize(2200., 900.);
    window.wait_for_size_on_host();
    let size = window.size();
    assert!(size.columns > 200, "{size:?}");
    // Tells every new size, so that not even a passing one goes unnoticed.
    window.run_command(
        "trap 'echo resized' WINCH; printf '\\033[?1049h\\033[48;2;1;2;3m\\033[2J\\033[H'; \
         while :; do sleep 0.1; done",
    );
    let shown_in = |window: &mut Window, list: &'static str| {
        // Longer than a monitor waits before it shows what is new.
        window.watch(Duration::from_millis(500));
        let tile = window.tiles(list)[0].bounds();
        let areas = filled(window, 0x010203);
        assert!(!areas.is_empty());
        for area in areas {
            assert_eq!(area.intersect(&tile), area, "not in {tile:?}");
        }
    };
    window.watch(Duration::from_millis(500));
    window.click_tab(0);
    window.resize(1280., 800.);
    shown_in(&mut window, "live-sessions");
    window.click("show-list");
    shown_in(&mut window, "live-sessions");
    window.click_tab(2);
    shown_in(&mut window, "also-live");
    window.click_tab(0);
    window.resize(2200., 900.);

    window.look_at(1);
    assert_eq!(window.size(), size);
    assert!(!window.screen().contains("resized"));
    window.click_tab(1);
    window.press("ctrl-c");
    window.run_command("printf '\\033[?1049l\\033[m'; clear; stty size");
    let expected = format!("{} {}\n", size.rows, size.columns);
    window.wait_until("the host tells its size", |window| {
        window.screen().starts_with(&expected)
    });
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn keeps_the_content_of_monitors_out_of_the_log_and_labels(cx: &mut TestAppContext) {
    let log = Log::default();
    let writer = log.clone();
    logging::subscriber("trace", move || writer.clone(), false).init();

    let host = TestHost::shared();
    let mut window = open_sessions(2, &host, cx).await;
    window.run_command("clear; echo top-$((6 * 7))-secret; printf '\\033]0;top-secret\\007'");
    window.wait_until("the output is there", |window| {
        window.screen().contains("top-42-secret")
    });
    // Longer than a monitor waits before it shows what is new.
    window.watch(Duration::from_millis(500));
    let assert_hidden = |window: &mut Window, view: &str| {
        let roles = [Role::ListBoxOption, Role::Label, Role::Image, Role::Tooltip];
        let elements = roles.map(|role| window.elements(role)).into_iter();
        let labels: Vec<_> = elements
            .flatten()
            // The headings in the palette are rows without a label.
            .filter_map(|element| element.label().map(str::to_owned))
            .collect();
        let tile = "atlas 2, Live for less than 1 min".to_owned();
        assert!(labels.contains(&tile), "{view}: {labels:?}");
        for label in labels {
            assert!(!label.contains("secret"), "{view}: {label}");
        }
    };
    window.click_tab(0);
    assert_hidden(&mut window, "cards");
    window.click("show-list");
    assert_hidden(&mut window, "list");
    window.click_tab(1);
    assert_hidden(&mut window, "side panel");

    let running_time = "Live for less than 1 min";
    for (text, full_text) in [("title", "atlas 2"), ("running-time", running_time)] {
        let tile = window.tiles("also-live").remove(0);
        let tile = tile.path().last().unwrap().clone();
        window.update(|window, cx| window.within(tile).hover(text, cx));
        window.wait_until("the tooltip is there", |window| {
            window.label("full-text").as_deref() == Some(full_text)
        });
        assert_hidden(&mut window, "tooltip");
    }
    window.toggle_palette();
    window.input("atlas 2");
    assert_eq!(window.palette(), Some(vec!["atlas 2".to_owned()]));
    assert_hidden(&mut window, "palette");
    window.press("escape");

    window.look_at(1);
    window.click("disconnect");
    window.wait_for_end(EndReason::ClosedByUser);
    let log = log.text();
    assert!(log.contains("session ended"), "{log}");
    assert!(!log.contains("secret"), "{log}");
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn shows_the_monitors_of_live_sessions_in_the_palette(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = open_sessions(2, &host, cx).await;
    window.run_command("exit");
    window.wait_for_end(EndReason::ClosedByHost {
        exit_status: Some(0),
    });
    window.click_tab(1);
    window.look_at(1);
    window.run_command("printf '\\033[48;2;1;2;3m\\033[2J'; read; exit");
    // Longer than a monitor waits before it shows what is new.
    window.watch(Duration::from_millis(500));
    // The palette is the only place with a monitor there.
    window.click_tab(0);
    window.click_area("Keys");
    assert_eq!(filled(&mut window, 0x010203), []);

    window.toggle_palette();
    window.input("atlas");
    let sessions = window.tiles("command-palette");
    let sessions: Vec<_> = sessions
        .iter()
        .filter(|entry| {
            entry
                .label()
                .is_some_and(|label| label.starts_with("atlas"))
        })
        .map(|entry| entry.bounds())
        .collect();
    // Two Sessions and the Host, all of them equally high.
    assert_eq!(sessions.len(), 3);
    let height = sessions[1].size.height;
    assert!(sessions.iter().all(|entry| entry.size.height == height));
    let areas = filled(&mut window, 0x010203);
    assert!(!areas.is_empty());
    for area in areas {
        assert_eq!(area.intersect(&sessions[0]), area);
    }

    // The content goes with the Session, although the entry stays.
    window.disconnect(1);
    window.wait_for_end(EndReason::ClosedByUser);
    assert_eq!(filled(&mut window, 0x010203), []);
    assert_eq!(window.palette().map(|entries| entries.len()), Some(4));
}

/// All of them are shown as monitors, and two print as fast as they can.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn stays_usable_with_monitors_of_ten_sessions(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = open_sessions(10, &host, cx).await;
    for position in 1..=10 {
        window.look_at(position);
        window.sessions(|sessions, window, cx| {
            let tab = sessions.tabs()[position - 1].entity_id();
            sessions.show(Some(tab), window, cx);
        });
        // The others have a full screen to draw.
        window.run_command(if position <= 2 {
            "yes"
        } else {
            "seq -s ' ' 5000"
        });
        window.wait_until("the output is on the screen", |window| {
            let screen = window.screen();
            screen.contains("\ny\ny\n") || screen.contains(" 5000\n")
        });
    }
    let actions: [fn(&mut Window); 6] = [
        |window| {
            window.click_tab(0);
            assert_eq!(window.tiles("live-sessions").len(), 10);
        },
        |window| {
            window.click("show-list");
            assert_eq!(window.tiles("live-sessions").len(), 10);
        },
        // A flooded one.
        |window| {
            window.click_tile("live-sessions", 0);
            assert_eq!(window.shown_tab(), "atlas");
            assert_eq!(window.tiles("also-live").len(), 9);
        },
        |window| {
            window.toggle_palette();
            assert!(window.palette().is_some());
        },
        // Few keys, because the palette is drawn after each of them.
        |window| {
            window.choose("10");
            assert_eq!(window.shown_tab(), "atlas 10");
        },
        // An idle one.
        |window| {
            window.click_tile("also-live", 2);
            assert_eq!(window.shown_tab(), "atlas 3");
        },
    ];
    for (index, action) in actions.into_iter().enumerate() {
        let started = Instant::now();
        action(&mut window);
        let elapsed = started.elapsed();
        assert!(elapsed < Duration::from_secs(1), "{index} took {elapsed:?}");

        let frames = (0..20).map(|_| {
            window.watch(Duration::from_millis(5));
            let started = Instant::now();
            window.draw();
            started.elapsed()
        });
        let mut frames: Vec<_> = frames.collect();
        frames.sort();
        let median = frames[frames.len() / 2];
        assert!(
            median < Duration::from_millis(100),
            "a frame after {index} takes {median:?}"
        );
    }
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn keeps_the_session_whose_terminal_is_opened_with_a_double_click(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = open_sessions(1, &host, cx).await;
    window.click_tab(0);
    window.click_tile("hosts", 0);
    window.draw();
    window.update(|window, cx| window.double_click("open-terminal", cx));
    assert_eq!(window.shown_tab(), "atlas");
    assert_eq!(window.terminal_focused(), Some(true));
    window.watch(Duration::from_millis(500));
    assert_eq!(window.state(), SessionState::Connected);
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn names_the_session_that_the_side_panel_acts_on(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = open_sessions(3, &host, cx).await;
    window.click_tab(2);
    window.click_tab(0);
    window.click_tile("hosts", 0);
    let named = |window: &mut Window| window.label("live-session");
    assert_eq!(named(&mut window), Some("atlas 2".to_owned()));
    window.click("open-terminal");
    assert_eq!(window.shown_tab(), "atlas 2");

    window.click_tab(0);
    window.click("disconnect");
    window.look_at(2);
    window.wait_for_end(EndReason::ClosedByUser);
    assert_eq!(named(&mut window), Some("atlas 3".to_owned()));
    window.click("disconnect");
    window.look_at(3);
    window.wait_for_end(EndReason::ClosedByUser);

    // There is only one left.
    assert_eq!(named(&mut window), None);
    window.click("open-terminal");
    assert_eq!(window.shown_tab(), "atlas");
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn leaves_the_keyboard_to_the_terminal_when_a_monitor_is_not_clicked_left(
    cx: &mut TestAppContext,
) {
    let host = TestHost::shared();
    let mut window = open_sessions(2, &host, cx).await;
    let tile = window.tiles("also-live")[0].path().last().unwrap().clone();
    for button in [MouseButton::Right, MouseButton::Middle] {
        let options = ClickOptions::new().with_button(button);
        window.update(|window, cx| window.click_with_options(tile.clone(), options, cx));
        assert_eq!(window.terminal_focused(), Some(true), "after {button:?}");
        assert_eq!(window.shown_tab(), "atlas 2");
    }
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn keeps_the_keyboard_in_the_side_panel_after_disconnecting(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = open_sessions(1, &host, cx).await;
    window.click_tab(0);
    window.click_tile("hosts", 0);
    window.focus("disconnect");
    window.press("enter");
    window.wait_for_end(EndReason::ClosedByUser);
    window.draw();
    let focused = window.update(|window, _| window.find("connect").focused());
    assert_eq!(focused, Some(true));
}

/// The user pressed Enter for the button that was there a moment ago.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn leads_to_the_session_that_connects_while_its_button_has_the_keyboard(
    cx: &mut TestAppContext,
) {
    let host = TestHost::exclusive();
    let mut window = open_sessions(1, &host, cx).await;
    window.click("disconnect");
    window.wait_for_end(EndReason::ClosedByUser);
    window.click_tab(0);
    window.click_tile("hosts", 0);
    let paused = host.pause();
    window.click("connect");
    window.click_tab(0);
    window.focus("connect");
    assert_eq!(window.state(), SessionState::Connecting);
    drop(paused);
    window.wait_for_state(SessionState::Connected);
    window.press("enter");
    assert_eq!(window.shown_tab(), "atlas");
    window.watch(Duration::from_millis(500));
    assert_eq!(window.state(), SessionState::Connected);
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn keeps_the_keyboard_in_the_side_panel_when_the_session_ends_by_itself(
    cx: &mut TestAppContext,
) {
    let host = TestHost::shared();
    let mut window = open_sessions(1, &host, cx).await;
    window.run_command("sleep 1; exit");
    window.click_tab(0);
    window.click_tile("hosts", 0);
    window.focus("open-terminal");
    window.wait_for_end(EndReason::ClosedByHost {
        exit_status: Some(0),
    });
    let focused = window.update(|window, _| window.find("connect").focused());
    assert_eq!(focused, Some(true));
}

/// Nobody else tells the shell, which then erases with that character.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn tells_the_host_at_every_connection_what_backspace_sends(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    let erases_with = |window: &mut Window, character: &str| {
        window.run_command("stty -a | grep -o 'erase = [^;]*'");
        let expected = format!("\nerase = {character}\n");
        window.wait_until("the shell answers", |window| {
            window.screen().contains(&expected)
        });
        window.wait_for_prompt();
    };
    let reconnect = |window: &mut Window| {
        window.run_command("exit");
        window.wait_for_end(EndReason::ClosedByHost {
            exit_status: Some(0),
        });
        window.click("reconnect");
        window.wait_for_state(SessionState::Connected);
        window.wait_for_prompt();
    };
    erases_with(&mut window, "^?");

    window.change_elsewhere(|contents| contents.terminal.backspace = Backspace::ControlH);
    reconnect(&mut window);
    erases_with(&mut window, "^H");
    // `cat` leaves erasing to the terminal line of the Host.
    window.run_command("cat");
    window.input("wrong");
    for _ in 0..5 {
        window.press("backspace");
    }
    window.input("right");
    window.press("enter");
    window.wait_until("the line comes back", |window| {
        window.screen().contains("\nright\nright\n")
    });
    window.press("ctrl-d");
    window.wait_for_prompt();

    window.change_elsewhere(|contents| {
        contents.hosts[0].terminal.backspace = Some(Backspace::Delete);
    });
    reconnect(&mut window);
    erases_with(&mut window, "^?");
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn resizes_a_full_screen_program_for_a_new_font_size(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    window.wait_for_size_on_host();
    window.run_command("vim -u NONE");
    window.wait_until("vim is there", |window| {
        window.screen().contains("VIM - Vi IMproved")
    });
    let before = window.size();
    window.change_elsewhere(|contents| contents.terminal.font_size = FontSize::new(28).unwrap());
    window.draw();
    let after = window.size();
    assert!(after.columns < before.columns && after.rows < before.rows);
    window.watch(Duration::from_millis(500));
    window.run_command(":echo &lines 'x' &columns");
    let size = format!("{} x {}", after.rows, after.columns);
    window.wait_until("vim knows the size", |window| {
        window.screen().ends_with(&size)
    });
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn uses_the_shortcuts_of_the_user_in_the_terminal(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    run_on(OperatingSystem::Linux, cx);
    let mut window = Window::connected(&host, cx).await;
    window.change_elsewhere(|contents| {
        let own = &mut contents.shortcuts.other;
        own.insert("open-command-palette".to_owned(), None);
        own.insert("terminal-paste".to_owned(), Some("f7".to_owned()));
    });
    window.run_command("stty raw -echo; head -c 5 | od -An -c | tr -d ' '; stty sane");
    window.watch(Duration::from_millis(500));
    window.press("ctrl-shift-k");
    assert_eq!(window.palette(), None);
    // No longer pastes.
    window.paste("not pasted".to_owned());
    window.press("f7");
    window.wait_until("the program has them all", |window| {
        window.screen().contains("\\v026not")
    });
}
