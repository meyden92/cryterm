//! Shells on this computer.

mod support;

use std::time::{Duration, Instant};

use cryterm_app::SessionState;
use cryterm_terminal::{TerminalViewEvent, UserInput};
use gpui_kit::TestAppContext;
use support::{
    login_host::LoginHost,
    session::{Keys, Window},
    splits::SPLIT_RIGHT,
};

const NEW_SHELL: Keys = ("cmd-t", "ctrl-shift-t");
const PASSWORD: &str = "secret";

/// A shell that reads no startup files.
fn program() -> Vec<std::ffi::OsString> {
    match cfg!(windows) {
        true => vec!["cmd.exe".into(), "/D".into()],
        false => vec!["/bin/sh".into()],
    }
}

/// The variable with this name, as the shell writes it.
fn variable(windows: &str, other: &str) -> String {
    match cfg!(windows) {
        true => format!("%{windows}%"),
        false => format!("${other}"),
    }
}

async fn open(cx: &mut TestAppContext) -> Window<'_> {
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.sessions(|sessions, _, _| sessions.set_local_shell(program()));
    window
}

async fn open_shell(cx: &mut TestAppContext) -> Window<'_> {
    let mut window = open(cx).await;
    window.press_keys(NEW_SHELL);
    wait_until_running(&mut window);
    window
}

fn wait_until_running(window: &mut Window) {
    window.wait_until("the shell runs", |window| state(window) == "Running");
}

/// What the head of the only terminal says.
fn state(window: &mut Window) -> String {
    window.label("terminal-state").unwrap()
}

/// Runs a command and waits until the screen shows this.
fn run(window: &mut Window, command: &str, expected: &str) {
    window.run_command(command);
    window.wait_until(&format!("{command:?} shows {expected:?}"), |window| {
        window.active_screen().contains(expected)
    });
}

/// The number that the shell has written behind this word.
#[cfg(unix)]
fn number(window: &mut Window, word: &str) -> u32 {
    let screen = window.active_screen();
    let mut numbers = screen.split(word).skip(1).filter_map(|rest| {
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        digits.parse().ok()
    });
    numbers
        .next()
        .unwrap_or_else(|| panic!("no {word} in {screen}"))
}

#[cfg(unix)]
fn is_alive(process: u32) -> bool {
    let mut check = std::process::Command::new("/bin/sh");
    check.args(["-c", &format!("kill -0 {process} 2> /dev/null")]);
    check.status().unwrap().success()
}

#[gpui_kit::test]
async fn runs_commands_in_the_home_folder(cx: &mut TestAppContext) {
    let mut window = open_shell(cx).await;
    assert_eq!(window.titles(), ["Vault", "Local shell"]);
    let home = std::env::home_dir().unwrap();
    let folder = variable("CD", "PWD");
    run(
        &mut window,
        &format!("echo in={folder}"),
        &format!("in={}", home.display()),
    );
    let program = variable("TERM_PROGRAM", "TERM_PROGRAM");
    run(&mut window, &format!("echo by={program}"), "by=CryTerm");

    window.press_keys(NEW_SHELL);
    assert_eq!(window.titles(), ["Vault", "Local shell", "Local shell 2"]);
}

#[cfg(unix)]
#[gpui_kit::test]
async fn knows_the_size_and_what_backspace_sends(cx: &mut TestAppContext) {
    let mut window = open_shell(cx).await;
    let size = |window: &mut Window| {
        window.sessions(|sessions, _, cx| {
            let terminal = sessions.active_terminal(cx).unwrap().terminal(cx);
            let size = terminal.read(cx).reported_size();
            format!("size={} {}.", size.rows, size.columns)
        })
    };
    let expected = size(&mut window);
    run(&mut window, "echo \"size=$(stty size).\"", &expected);
    window.resize(1000., 600.);
    window.wait_until("the terminal has its new size", |window| {
        size(window) != expected
    });
    let expected = size(&mut window);
    run(&mut window, "echo \"size=$(stty size).\"", &expected);
    run(&mut window, "stty -a", "erase = ^?;");
    window.input("echo typoX");
    window.press("backspace");
    window.press("enter");
    window.wait_until("the letter is gone", |window| {
        window.active_screen().contains("\ntypo\n")
    });
}

#[gpui_kit::test]
async fn takes_and_shows_letters_of_all_kinds(cx: &mut TestAppContext) {
    let mut window = open_shell(cx).await;
    window.run_command("echo größe-🦀");
    window.wait_until("the text comes back", |window| {
        window.active_screen().matches("größe-🦀").count() == 2
    });
}

#[gpui_kit::test]
async fn tells_how_it_has_ended_and_starts_again_below(cx: &mut TestAppContext) {
    let mut window = open_shell(cx).await;
    run(&mut window, "echo before-the-end", "\nbefore-the-end");
    window.run_command("exit 3");
    window.wait_until("the shell has ended", |window| state(window) == "Ended");
    assert_eq!(
        window.label("shell-notice").unwrap(),
        "The shell has ended with status 3."
    );
    window.click("start-again");
    wait_until_running(&mut window);
    assert_eq!(window.label("shell-notice"), None);
    assert!(window.active_screen().contains("before-the-end"));
    run(&mut window, "echo again", "\nagain");
    window.run_command("exit");
    window.wait_until("the shell has ended", |window| state(window) == "Ended");
    assert_eq!(
        window.label("shell-notice").unwrap(),
        "The shell has ended."
    );
}

#[gpui_kit::test]
async fn tells_why_it_does_not_start(cx: &mut TestAppContext) {
    let mut window = open(cx).await;
    let missing = vec!["/missing/shell".into()];
    window.sessions(|sessions, _, _| sessions.set_local_shell(missing));
    window.press_keys(NEW_SHELL);
    window.wait_until("the shell has ended", |window| state(window) == "Ended");
    let notice = window.label("shell-notice").unwrap();
    assert!(notice.starts_with("The shell could not be started."));
    assert!(notice.contains("/missing/shell"), "{notice}");
}

/// A shell that ignores the hangup, and one of its programs in a group of its own.
#[cfg(unix)]
#[gpui_kit::test]
async fn closing_ends_a_stubborn_shell_with_its_program(cx: &mut TestAppContext) {
    let mut window = open_shell(cx).await;
    run(&mut window, "trap '' HUP; echo shell=$$", "\nshell=");
    let shell = number(&mut window, "\nshell=");
    window.run_command("sh -c 'echo child=$$; exec sleep 600'");
    window.wait_until("the program runs", |window| {
        window.active_screen().contains("\nchild=")
    });
    let child = number(&mut window, "\nchild=");
    assert!(is_alive(shell) && is_alive(child));
    let started = Instant::now();
    window.press_close_tab();
    assert_eq!(window.titles(), ["Vault"]);
    assert!(started.elapsed() < Duration::from_millis(500));
    window.wait_until("both are gone", |_| !is_alive(shell) && !is_alive(child));
    assert!(started.elapsed() < Duration::from_secs(3));
}

/// The shell ends right away, but what runs in it does not.
#[cfg(unix)]
#[gpui_kit::test]
async fn closing_ends_a_stubborn_program(cx: &mut TestAppContext) {
    let mut window = open_shell(cx).await;
    window.run_command("sh -c 'trap \"\" HUP; echo child=$$; exec sleep 600'");
    window.wait_until("the program runs", |window| {
        window.active_screen().contains("\nchild=")
    });
    let child = number(&mut window, "\nchild=");
    window.press_close_tab();
    window.wait_until("it is gone", |_| !is_alive(child));
}

#[cfg(unix)]
#[gpui_kit::test]
async fn quitting_leaves_no_process_behind(cx: &mut TestAppContext) {
    let mut window = open_shell(cx).await;
    run(&mut window, "trap '' HUP; echo shell=$$", "\nshell=");
    let shell = number(&mut window, "\nshell=");
    window.press_quit();
    assert_eq!(window.dialogs(), ["Close 1 local shell?"]);
    window.click("keep-sessions");
    assert!(is_alive(shell));
    window.quit();
    assert!(!is_alive(shell));
}

#[gpui_kit::test]
async fn goes_on_unseen_while_the_vault_is_locked(cx: &mut TestAppContext) {
    let mut window = open_shell(cx).await;
    run(&mut window, "echo before", "\nbefore");
    let terminal = window.sessions(|sessions, _, cx| {
        let terminal = sessions.active_terminal(cx).unwrap();
        terminal.terminal(cx)
    });
    let folder = tempfile::tempdir().unwrap();
    let go_on = folder.path().join("go-on");
    if cfg!(unix) {
        let wait = format!("until [ -e {} ]; do sleep 0.05; done", go_on.display());
        window.run_command(&format!("{wait}; echo mean''while"));
    }
    window.press_lock();
    window.assert_only_the_lock_screen_is_there();
    std::fs::write(&go_on, "").unwrap();
    if cfg!(unix) {
        window.wait_until("the program goes on", |window| {
            let history = window.update(|_, cx| terminal.update(cx, |it, _| it.history()));
            String::from_utf8_lossy(&history).contains("meanwhile")
        });
    }
    window.update(|_, cx| {
        terminal.update(cx, |_, cx| {
            cx.emit(TerminalViewEvent::Input(UserInput::Text(
                "echo un''seen\r".into(),
            )));
        });
    });
    window.settle();
    window.unlock();
    assert_eq!(state(&mut window), "Running");
    run(&mut window, "echo after", "\nafter");
    let screen = window.active_screen();
    assert!(
        screen.contains("\nbefore") && !screen.contains("unseen"),
        "{screen}"
    );
}

/// With an SSH Session on its left.
#[gpui_kit::test]
async fn stands_beside_a_session(cx: &mut TestAppContext) {
    let host = LoginHost::new("local-shells-beside", PASSWORD);
    let atlas = host.target("atlas");
    let mut window = Window::open_with(vec![atlas.clone()], cx).await;
    window.sessions(|sessions, window, cx| {
        sessions.set_local_shell(program());
        sessions.open_another(&atlas, window, cx);
    });
    window.look_at_shown();
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.click("accept-host-key");
    window.wait_for_state(SessionState::AwaitingLogin);
    window.input(PASSWORD);
    window.press("enter");
    window.wait_for_state(SessionState::Connected);

    window.press_keys(SPLIT_RIGHT);
    assert_eq!(window.palette().unwrap(), ["atlas", "Local shell"]);
    window.choose("local shell");
    assert_eq!(window.titles(), ["Vault", "atlas · Local shell"]);
    assert_eq!(window.active_pane(), "Local shell");
    window.wait_until("the shell runs", |window| {
        window.sessions(|sessions, _, cx| {
            let shells = sessions.shells(cx);
            shells[0].read(cx).is_running()
        })
    });
    // The panel is about the active terminal.
    assert_eq!(window.label("side-panel-shell").unwrap(), "Local shell");
    assert_eq!(window.tiles("also-live").len(), 1);
    run(&mut window, "echo only-here", "\nonly-here");
    assert!(!host.typed().contains("only-here"));

    window.press_quit();
    assert_eq!(window.dialogs(), ["Close 1 session and 1 local shell?"]);
    window.press("escape");
    window.sessions(|sessions, window, cx| {
        let tab = sessions.active().unwrap().entity_id();
        sessions.ask_to_close(tab, window, cx);
    });
    assert_eq!(window.dialogs(), ["Close 1 session and 1 local shell?"]);
    window.click("answer-yes");
    assert_eq!(window.titles(), ["Vault"]);
}

#[cfg(unix)]
#[gpui_kit::test]
async fn interrupts_one_of_four_floods(cx: &mut TestAppContext) {
    let mut window = open_shell(cx).await;
    for count in 1..=4 {
        window.run_command("yes flood");
        window.wait_until("the flood runs", |window| {
            window.active_screen().matches("flood").count() > 10
        });
        if count < 4 {
            window.press_keys(SPLIT_RIGHT);
            window.choose("local shell");
            window.wait_until("the shell runs", |window| {
                window.sessions(|sessions, _, cx| {
                    let shells = sessions.shells(cx);
                    shells.iter().all(|shell| shell.read(cx).is_running())
                })
            });
        }
    }
    let mut turns = window.time_turns(100);
    turns.sort();
    let median = turns[turns.len() / 2];
    assert!(
        median < Duration::from_millis(50),
        "a turn takes {median:?}"
    );
    window.press("ctrl-c");
    run(&mut window, "echo it-is-over", "\nit-is-over");
}
