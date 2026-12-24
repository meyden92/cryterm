//! What CryTerm asks about before it goes to a production Host.

mod support;

use cryterm_app::{SessionState, logging};
use cryterm_vault::HostId;
use gpui_kit::{
    KeyDownEvent, Keystroke, ModifiersChangedEvent, OperatingSystem, PlatformInput, TestAppContext,
};
use support::{
    log::Log,
    login_host::LoginHost,
    session::{PASSWORD as VAULT_PASSWORD, Window, run_on},
    splits::SPLIT_RIGHT,
    test_host::TestHost,
    vault_host::VaultHost,
};
use tracing_subscriber::util::SubscriberInitExt;

const PASSWORD: &str = "secret";
const CONFIRM: &str = "secondary-enter";
const TIME_TO_READ: std::time::Duration = std::time::Duration::from_millis(500);

fn production(mut host: VaultHost) -> VaultHost {
    host.is_production = true;
    host
}

/// Opens a session with this Host that is ready for input.
async fn connected<'a>(target: VaultHost, cx: &'a mut TestAppContext) -> Window<'a> {
    let mut window = Window::open_with(vec![target.clone()], cx).await;
    connect(&mut window, &target);
    window
}

fn connect(window: &mut Window, target: &VaultHost) {
    window.sessions(|sessions, window, cx| sessions.open_another(target, window, cx));
    log_in(window);
}

fn log_in(window: &mut Window) {
    window.look_at_shown();
    window.wait_until("the host answers", |window| {
        window.state() != SessionState::Connecting
    });
    if window.state() == SessionState::AwaitingHostKey {
        window.click("accept-host-key");
        window.wait_until("the login goes on", |window| {
            !matches!(
                window.state(),
                SessionState::AwaitingHostKey | SessionState::Connecting
            )
        });
    }
    if window.state() == SessionState::AwaitingLogin {
        window.input(PASSWORD);
        window.press("enter");
        window.wait_for_state(SessionState::Connected);
    }
}

/// What the bar says, one part on each line.
fn question(window: &mut Window) -> Option<String> {
    window.label("risky-input")
}

#[track_caller]
fn assert_asks(window: &mut Window) {
    assert!(question(window).is_some(), "nothing holds the input back");
}

/// Shows this as the line with the cursor.
#[track_caller]
fn show_line(window: &mut Window, host: &LoginHost, line: &str) {
    host.write(&format!("\x1b[H\x1b[2J{line}"));
    window.wait_until("the host shows the line", |window| {
        window.screen().trim_end() == line.trim_end()
    });
}

/// Waits until this has come in, and nothing else.
#[track_caller]
fn assert_typed(window: &mut Window, host: &LoginHost, typed: &str) {
    window.wait_until("the host gets the input", |_| {
        host.typed().len() >= typed.len()
    });
    window.settle();
    assert_eq!(host.typed(), typed);
}

/// Presses a key as the system repeats it.
fn hold(window: &mut Window, key: &'static str) {
    window.draw();
    window.update(|window, cx| {
        let event = KeyDownEvent {
            keystroke: Keystroke::parse_with_os(key, cx.platform_info().os).unwrap(),
            is_held: true,
            prefer_character_input: false,
        };
        window.dispatch_event(PlatformInput::KeyDown(event), cx);
    });
    window.settle();
}

#[gpui_kit::test]
async fn asks_about_risky_commands_only(cx: &mut TestAppContext) {
    let host = LoginHost::new("risky-table", PASSWORD);
    let mut window = connected(production(host.target("atlas")), cx).await;
    let risky = [
        ("rm -rf /srv", "rm with -r, -R, -f, --recursive, --force"),
        ("rm -vR old", "rm with -r, -R, -f, --recursive, --force"),
        ("rm old --force", "rm with -r, -R, -f, --recursive, --force"),
        ("\\rm -f x", "rm with -r, -R, -f, --recursive, --force"),
        ("dd if=/dev/zero of=/dev/sda bs=1M", "dd * of=*"),
        ("mkfs.ext4 /dev/sda1", "mkfs*"),
        ("chmod -R 777 /", "chmod with -R, --recursive"),
        ("chown --recursive root: .", "chown with -R, --recursive"),
        ("reboot", "reboot"),
        ("sudo /sbin/reboot", "reboot"),
        ("sudo -u root shutdown -h now", "shutdown"),
        ("poweroff", "poweroff"),
        ("halt", "halt"),
        ("killall nginx", "killall"),
        ("systemctl stop nginx", "systemctl * stop"),
        ("systemctl --user restart x", "systemctl * restart"),
        ("systemctl disable x", "systemctl * disable"),
        ("cd /srv && docker compose down", "docker compose * down"),
        ("docker compose -f a.yml down -v", "docker compose * down"),
        ("true;docker-compose down", "docker-compose * down"),
        ("docker container stop db", "docker * stop"),
        ("docker rm db", "docker * rm"),
        ("docker system prune -a", "docker * prune"),
        ("kubectl -n web delete pod x", "kubectl * delete"),
        ("psql -c 'DROP TABLE users'", "drop"),
        ("mysql> truncate logs;", "truncate"),
        ("psql -c \"Delete  FROM users\"", "delete from"),
        ("ssh db \"sudo systemctl stop x\"", "systemctl * stop"),
        ("echo $(reboot)", "reboot"),
    ];
    for (command, pattern) in risky {
        let line = format!("alice@atlas:~$ {command}");
        show_line(&mut window, &host, &line);
        window.press("enter");
        let expected = format!("Production\nSend this to atlas?\n{line}\nIt matches “{pattern}”.");
        assert_eq!(question(&mut window), Some(expected));
        window.press("escape");
        assert_eq!(question(&mut window), None);
    }
    assert_typed(&mut window, &host, "");

    let harmless = [
        "ls",
        "docker run --rm x",
        "rm file",
        "git restore .",
        "chmod -r file",
        "docker ps | grep stop",
        "cat reboot.log",
        "systemctl status x; echo stop",
        "rm file; ls -rf",
    ];
    for command in harmless {
        show_line(&mut window, &host, &format!("alice@atlas:~$ {command}"));
        window.press("enter");
        assert_eq!(question(&mut window), None, "{command}");
    }
    assert_typed(&mut window, &host, &"\r".repeat(harmless.len()));

    // What a full screen program shows is no command.
    host.write("\x1b[?1049h\x1b[H\x1b[2Jreboot");
    window.wait_until("the program has started", |window| {
        window.screen().trim_end() == "reboot"
    });
    window.press("enter");
    window.paste("one\ntwo\n".to_owned());
    assert_eq!(question(&mut window), None);
}

#[gpui_kit::test]
async fn sends_a_command_once_and_only_when_confirmed(cx: &mut TestAppContext) {
    let host = LoginHost::new("risky-confirm", PASSWORD);
    let mut window = connected(production(host.target("atlas")), cx).await;
    show_line(&mut window, &host, "$ reboot");
    window.press("enter");
    for _ in 0..3 {
        hold(&mut window, "enter");
        window.press("enter");
    }
    window.press("a");
    window.press_shortcut("v");
    assert_asks(&mut window);
    assert_typed(&mut window, &host, "");
    assert_eq!(window.terminal_focused(), Some(false));

    window.press(CONFIRM);
    assert_eq!(question(&mut window), None);
    assert_eq!(window.terminal_focused(), Some(true));
    // The user still holds the keys down.
    hold(&mut window, CONFIRM);
    hold(&mut window, "enter");
    assert_typed(&mut window, &host, "\r");

    // The command still stands there, so it can be changed.
    window.press("enter");
    window.press("escape");
    assert_eq!(window.terminal_focused(), Some(true));
    window.input("x");
    assert_typed(&mut window, &host, "\rx");

    // A click that may be meant for something else does nothing.
    window.press("enter");
    window.click("run-risky");
    assert_asks(&mut window);
    window.advance_clock(TIME_TO_READ);
    window.click("run-risky");
    assert_eq!(question(&mut window), None);
    assert_typed(&mut window, &host, "\rx\r");
}

/// Not every system tells which keys are repeated.
#[gpui_kit::test]
async fn takes_keys_that_stay_down_for_no_answer(cx: &mut TestAppContext) {
    run_on(OperatingSystem::Linux, cx);
    let host = LoginHost::new("risky-held", PASSWORD);
    let mut window = connected(production(host.target("atlas")), cx).await;
    show_line(&mut window, &host, "$ reboot");
    for _ in 0..4 {
        window.key_down(CONFIRM);
    }
    assert_asks(&mut window);
    window.key_up(CONFIRM);
    for _ in 0..4 {
        window.key_down(CONFIRM);
        window.key_down("enter");
    }
    assert_eq!(question(&mut window), None);
    assert_typed(&mut window, &host, "\r");
    window.key_up("enter");

    window.press("enter");
    for _ in 0..4 {
        window.key_down("escape");
    }
    assert_eq!(question(&mut window), None);
    window.key_up("escape");
    assert_typed(&mut window, &host, "\r");
    // From now on, they are keys like any other.
    window.press("escape");
    assert_typed(&mut window, &host, "\r\x1b");
}

/// X11 can lose that Enter is let go when Ctrl goes at the same moment.
#[gpui_kit::test]
async fn takes_enter_after_other_keys_when_its_release_got_lost(cx: &mut TestAppContext) {
    run_on(OperatingSystem::Linux, cx);
    let host = LoginHost::new("risky-lost-release", PASSWORD);
    let mut window = connected(production(host.target("atlas")), cx).await;
    show_line(&mut window, &host, "$ reboot");
    window.press("enter");
    window.key_down(CONFIRM);
    assert_eq!(question(&mut window), None);
    assert_typed(&mut window, &host, "\r");
    show_line(&mut window, &host, "$ ");
    window.press("w");
    window.press("enter");
    assert_typed(&mut window, &host, "\rw\r");
}

/// macOS does not tell that Enter is let go while Cmd is down.
#[gpui_kit::test]
async fn tells_a_held_enter_from_the_next_one_on_macos(cx: &mut TestAppContext) {
    run_on(OperatingSystem::Mac, cx);
    let host = LoginHost::new("risky-macos", PASSWORD);
    let mut window = connected(production(host.target("atlas")), cx).await;
    show_line(&mut window, &host, "$ reboot");
    window.press("enter");
    window.key_down(CONFIRM);
    assert_eq!(question(&mut window), None);
    hold(&mut window, "enter");
    assert_typed(&mut window, &host, "\r");
    show_line(&mut window, &host, "$ ");
    window.key_down("enter");
    assert_typed(&mut window, &host, "\r\r");
    window.key_up("enter");

    show_line(&mut window, &host, "$ reboot");
    window.key_down("enter");
    // Shift may have been down with it, and Cmd follows while it is repeated.
    window.dispatch(ModifiersChangedEvent::default());
    hold(&mut window, CONFIRM);
    window.key_down("cmd-shift-enter");
    assert!(question(&mut window).is_some());
    window.key_down(CONFIRM);
    assert_eq!(question(&mut window), None);
    assert_typed(&mut window, &host, "\r\r\r");
}

#[gpui_kit::test]
async fn asks_about_typed_text_that_the_host_has_not_shown(cx: &mut TestAppContext) {
    let log = Log::default();
    let writer = log.clone();
    let subscriber = logging::subscriber("trace", move || writer.clone(), false);
    let _logging = subscriber.set_default();
    let host = LoginHost::new("risky-typed", PASSWORD);
    let mut window = connected(production(host.target("atlas")), cx).await;
    show_line(&mut window, &host, "Password:");

    // It may be a password, so the question does not show it.
    window.input("my reboot-7 reboot halt9");
    window.press("enter");
    let expected = "Production\nSend this to atlas?\nWhat you have typed matches “reboot”.";
    assert_eq!(question(&mut window).as_deref(), Some(expected));
    window.press(CONFIRM);
    // The next line begins with nothing typed.
    window.press("enter");
    assert_eq!(question(&mut window), None);

    window.input("rebooo");
    window.press("backspace");
    window.input("t");
    window.press("enter");
    assert_asks(&mut window);
    window.press("escape");
    // Now nothing of it is left on the Host, or nobody knows what is.
    for key in ["ctrl-c", "ctrl-u", "up", "down", "escape"] {
        window.press(key);
        window.press("enter");
        assert_eq!(question(&mut window), None, "after {key}");
        window.input("reboot");
    }
    // Some shells run the line with this one.
    window.press("ctrl-u");
    window.input("reboot");
    window.press("ctrl-o");
    assert_asks(&mut window);
    window.press("escape");
    // A pasted word counts as well.
    window.press("ctrl-u");
    window.paste("reboot".to_owned());
    window.press("enter");
    assert_asks(&mut window);
    assert!(!log.text().contains("reboot"));
}

#[gpui_kit::test]
async fn asks_about_pasted_lines(cx: &mut TestAppContext) {
    let host = LoginHost::new("risky-paste", PASSWORD);
    let mut window = connected(production(host.target("atlas")), cx).await;
    window.paste("ls".to_owned());
    assert_eq!(question(&mut window), None);
    assert_typed(&mut window, &host, "ls");

    window.paste("ls -l\n".to_owned());
    let expected = "Production\nSend this to atlas?\nls -l\n\
                    The pasted text ends with a line break, so it runs at once.";
    assert_eq!(question(&mut window).as_deref(), Some(expected));
    window.press("escape");
    assert_typed(&mut window, &host, "ls");

    let lines: Vec<_> = (1..=8).map(|number| format!("echo {number}")).collect();
    window.paste(lines.join("\r\n"));
    let shown = lines[..5].join("\n");
    let expected = format!(
        "Production\nSend this to atlas?\n{shown}\nand 3 more lines\n\
         The pasted text has several lines, and each of them can run at once."
    );
    assert_eq!(question(&mut window), Some(expected));
    window.press(CONFIRM);
    assert_typed(&mut window, &host, &format!("ls{}", lines.join("\r")));
}

#[gpui_kit::test]
async fn forgets_the_question_when_something_else_comes(cx: &mut TestAppContext) {
    let host = LoginHost::new("risky-forget", PASSWORD);
    let target = production(host.target("atlas"));
    let mut window = connected(target.clone(), cx).await;
    let ask = |window: &mut Window| {
        show_line(window, &host, "$ reboot");
        window.press("enter");
        assert_asks(window);
    };

    ask(&mut window);
    window.press_lock();
    window.press(CONFIRM);
    window.input(VAULT_PASSWORD);
    window.press("enter");
    window.wait_until("the vault is open", |window| !window.is_locked());
    assert_eq!(question(&mut window), None);
    window.press("enter");
    // That one asks again.
    assert_asks(&mut window);

    window.click_tab(0);
    window.click_tab(1);
    assert_eq!(question(&mut window), None);
    assert_eq!(window.terminal_focused(), Some(true));

    // Another terminal of the same tab.
    ask(&mut window);
    window.press_keys(SPLIT_RIGHT);
    window.choose("atlas");
    log_in(&mut window);
    assert_eq!(question(&mut window), None);
    assert_typed(&mut window, &host, "");

    ask(&mut window);
    host.hang_up();
    window.wait_until("the session is over", |window| {
        window.state() != SessionState::Connected
    });
    assert_eq!(question(&mut window), None);
}

#[gpui_kit::test]
async fn follows_the_mark_and_the_own_patterns(cx: &mut TestAppContext) {
    let host = LoginHost::new("risky-own", PASSWORD);
    let mut window = connected(host.target("atlas"), cx).await;
    show_line(&mut window, &host, "$ reboot");
    window.press("enter");
    window.paste("one\ntwo\n".to_owned());
    assert_eq!(question(&mut window), None);
    // As a sync would, while the session goes on.
    window.change_elsewhere(|contents| contents.hosts[0].is_production = true);
    window.press("enter");
    assert_asks(&mut window);
    window.press("escape");

    show_line(&mut window, &host, "$ ./Deploy-all now --force");
    window.press("enter");
    assert_eq!(question(&mut window), None);
    window.change_elsewhere(|contents| {
        contents.risky_patterns = vec!["deploy* * --force".to_owned()];
    });
    window.press("enter");
    let question = question(&mut window).unwrap();
    assert!(
        question.ends_with("It matches “deploy* * --force”."),
        "{question}"
    );
    window.press("escape");

    // The session of a Host that is gone keeps its protection, also if there is another
    // one for the same machine.
    window.change_elsewhere(|contents| {
        let mut twin = contents.hosts[0].clone();
        twin.id = HostId::random();
        twin.is_production = false;
        contents.hosts.push(twin);
        contents.purge_host(contents.hosts[0].id);
    });
    show_line(&mut window, &host, "$ reboot");
    window.press("enter");
    assert_asks(&mut window);
}

#[gpui_kit::test]
async fn changes_the_own_patterns_in_the_settings(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click_area("Settings");
    let built_in = window.label("Containers").unwrap();
    assert!(built_in.contains("docker compose * down"), "{built_in}");
    let own = |window: &mut Window| {
        window.vault(|vault, _| vault.contents().unwrap().risky_patterns.clone())
    };
    let add = |window: &mut Window, pattern: &str| {
        window.focus("risky-pattern");
        window.press("secondary-a");
        window.input(pattern);
        window.press("enter");
        window.label("pattern-problem")
    };
    assert_eq!(add(&mut window, "  git push   --force "), None);
    assert_eq!(own(&mut window), ["git push --force"]);
    let there = "This pattern is there already.";
    let refused = [
        (" ", "The pattern is missing."),
        ("* **", "This would match every command."),
        ("Git Push --force", there),
        ("reboot", there),
        (&"x".repeat(201), "A pattern can have up to 200 characters."),
        (
            "ls | tee",
            "A pattern is about the words of one command, without quotes and ; | & ( ).",
        ),
    ];
    for (pattern, reason) in refused {
        assert_eq!(
            add(&mut window, pattern).as_deref(),
            Some(reason),
            "{pattern}"
        );
    }
    assert_eq!(own(&mut window), ["git push --force"]);
    window.click("remove-pattern");
    assert!(own(&mut window).is_empty());
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn sees_what_a_real_shell_has_in_its_line(cx: &mut TestAppContext) {
    let test_host = TestHost::shared();
    let mut window = connected(production(test_host.named("atlas")), cx).await;
    window.wait_for_prompt();
    window.wait_for_size_on_host();

    // From the history, and longer than the terminal is wide.
    let long = "x".repeat(400);
    window.run_command(&format!(
        "clear; history -s 'echo {long} && docker com''pose down'"
    ));
    assert_eq!(question(&mut window), None);
    window.wait_for_prompt();
    window.press("up");
    window.wait_until("the shell shows the old command", |window| {
        window.screen().contains("docker compose down")
    });
    window.press("enter");
    let text = question(&mut window).unwrap();
    assert!(
        text.contains(&format!("echo {long} && docker compose down\n")),
        "{text}"
    );
    window.press("escape");
    window.press("ctrl-u");
    window.wait_for_prompt();

    // Completed by the shell.
    window.run_command("clear; echo echo do''ne > deploy-all; chmod +x deploy-all");
    window.wait_for_prompt();
    window.change_elsewhere(|contents| {
        contents.risky_patterns = vec!["deploy-*".to_owned()];
    });
    window.input("./dep");
    window.press("tab");
    window.wait_until("the shell completes the name", |window| {
        window.screen().contains("./deploy-all")
    });
    window.press("enter");
    assert_asks(&mut window);
    window.press(CONFIRM);
    window.wait_until("the command runs", |window| {
        window.screen().contains("\ndone\n")
    });
    window.wait_for_prompt();

    // Without -N, vim turns bracketed paste off only after it has drawn its start screen.
    window.run_command("vim -N -u NONE -c startinsert");
    window.wait_until("vim takes text", |window| {
        window.screen().contains("-- INSERT --")
    });
    window.paste("first\nreboot".to_owned());
    window.wait_until("vim shows the text", |window| {
        window.screen().starts_with("first\nreboot\n")
    });
    window.press("enter");
    assert_eq!(question(&mut window), None);
}
