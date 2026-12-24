//! The ways to end the app. `just test-e2e` runs those that need the test host.

mod support;

use std::{fs, time::Duration};

use cryterm_app::SessionState;
use cryterm_ssh::EndReason;
use cryterm_vault::{AutoLock, Contents, Password, Vault};
use gpui_kit::{
    KeyBinding, OperatingSystem, OwnedMenuItem, TestAppContext, point, px, test::TestWindowExt,
};
use support::{
    forwards::{self, RUNNING, forward, free_port, local, toggle, wait_for},
    login_host::LoginHost,
    network::silent_host,
    session::{PASSWORD, Window, data_dir_with_vault, run_on},
    target,
    test_host::TestHost,
    vault_host::VaultHost,
};

const WAYS_TO_END: [fn(&mut Window); 2] = [
    |window| window.press_close_button(),
    |window| window.press_quit(),
];

/// The test host by another address, so that its key is not trusted yet.
fn unknown_host(host: &TestHost) -> VaultHost {
    let mut target = host.target();
    target.address = "localhost".to_owned();
    target.named("localhost")
}

#[gpui_kit::test]
async fn closes_without_a_question_when_nothing_is_connected(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let target = target("quit-connecting", port);
    for end in WAYS_TO_END {
        let mut window = Window::open(target.clone(), cx).await;
        assert_eq!(window.state(), SessionState::Connecting);
        end(&mut window);
        assert!(!window.is_open());
        cx.update(|cx| cx.clear_key_bindings());
    }
}

/// A form that somebody has begun to fill in.
fn begin_new_host(window: &mut Window) {
    window.toggle_palette();
    window.choose("new host");
    window.input("half a name");
}

const UNSAVED_HOST: &str = "What you have typed about the host is not saved.";

#[gpui_kit::test]
async fn asks_before_it_discards_a_half_filled_form(cx: &mut TestAppContext) {
    for end in WAYS_TO_END {
        let mut window = Window::open_with(Vec::new(), cx).await;
        window.connect_screen_reader();
        begin_new_host(&mut window);
        // Also if the form is out of sight.
        window.click_area("Keys");
        end(&mut window);
        assert_eq!(window.dialogs(), ["Quit CryTerm?"]);
        assert!(window.accessibility_tree().contains(UNSAVED_HOST));
        window.press("escape");
        assert!(window.dialogs().is_empty());
        window.toggle_palette();
        window.choose("hosts");
        assert!(window.is_there("host-form-title"));
        window.press_quit();
        window.click("close-sessions");
        assert!(!window.is_open());
        cx.update(|cx| cx.clear_key_bindings());
    }

    // Nothing has been typed, or it is given up.
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click("new-host");
    window.input("x");
    window.press("escape");
    window.click("new-host");
    window.press_quit();
    assert!(!window.is_open());
}

/// The Host is still being written when the user quits.
#[gpui_kit::test]
async fn takes_the_question_back_when_the_form_is_saved(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    begin_new_host(&mut window);
    window.press("tab");
    window.input("192.0.2.7");
    window.focus("host-user");
    window.input("alice");
    window.draw();
    let is_mac = cfg!(target_os = "macos");
    // Nothing in the background gets its turn in between.
    window.update(|window, cx| {
        window.click("save-host", cx);
        window.press(if is_mac { "cmd-q" } else { "ctrl-shift-q" }, cx);
    });
    window.advance_clock(Duration::ZERO);
    assert!(window.dialogs().is_empty());
    assert!(window.is_open() && !window.is_there("host-form-title"));
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn asks_about_sessions_and_a_form_at_once(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    window.connect_screen_reader();
    begin_new_host(&mut window);
    window.press_quit();
    assert_eq!(window.dialogs(), ["Close 1 session?"]);
    assert!(window.accessibility_tree().contains(UNSAVED_HOST));
    // The form is left to ask about when the session has ended.
    window.disconnect(1);
    window.wait_for_end(EndReason::ClosedByUser);
    assert_eq!(window.dialogs(), ["Quit CryTerm?"]);
    window.click("close-sessions");
    assert!(!window.is_open());
}

/// The system may end the app while the window is open, or the window is gone
/// first.
#[gpui_kit::test]
async fn writes_the_changes_it_has_accepted_before_it_ends(cx: &mut TestAppContext) {
    for closes_first in [false, true] {
        let dir = data_dir_with_vault();
        let mut window = Window::start(dir.path(), cx).await;
        window.unlock();
        window.vault(|vault, cx| {
            for minutes in [3, 5, 7] {
                let change = move |contents: &mut Contents| {
                    contents.settings.auto_lock = AutoLock::AfterMinutes(minutes);
                };
                drop(vault.change(change, cx));
            }
        });
        match closes_first {
            false => window.quit(),
            true => window.close_and_quit(),
        }
        // What the file is like when the process is gone.
        let left = tempfile::tempdir().unwrap();
        let file = "vault.cryterm";
        fs::copy(dir.path().join(file), left.path().join(file)).unwrap();
        cx.update(|cx| cx.clear_key_bindings());
        let password = Password::new(PASSWORD).unwrap();
        let vault = Vault::unlock(left.path(), &password).unwrap();
        let written = vault.contents().settings.auto_lock;
        assert_eq!(written, AutoLock::AfterMinutes(7));
    }
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn asks_once_before_it_ends_connected_sessions(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    for end in WAYS_TO_END {
        end(&mut window);
        assert_eq!(window.dialogs(), ["Close 1 session?"]);
        window.press_close_button();
        window.press_quit();
        assert_eq!(window.dialogs(), ["Close 1 session?"]);
        // Escape and the preselected button both leave everything as it is.
        for key in ["escape", "enter"] {
            window.press(key);
            assert!(window.dialogs().is_empty());
            assert_eq!(window.state(), SessionState::Connected);
            assert_eq!(window.terminal_focused(), Some(true));
            end(&mut window);
        }
        window.click("keep-sessions");
        assert!(window.dialogs().is_empty());
    }

    let (_listener, port) = silent_host();
    let silent = window.add(target("quit-uncounted", port)).await;
    let target = window.add(host.target()).await;
    window.sessions(|sessions, window, cx| {
        sessions.open_another(&target, window, cx);
        sessions.open_another(&silent, window, cx);
    });
    window.look_at(2);
    window.wait_for_state(SessionState::Connected);
    window.press_quit();
    // The third one is still connecting.
    assert_eq!(window.dialogs(), ["Close 2 sessions?"]);
    window.press("escape");
    window.wait_for_prompt();
    window.click_tab(2);
    window.run_command("echo $((6 * 7))");
    window.wait_until("the shell answers", |window| {
        window.screen().contains("\n42\n")
    });
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn says_goodbye_in_every_session_after_the_confirmation(cx: &mut TestAppContext) {
    let host = TestHost::exclusive();
    let before = host.log().len();
    let mut window = Window::connected(&host, cx).await;
    let target = window.add(host.target()).await;
    window.sessions(|sessions, window, cx| sessions.open_another(&target, window, cx));
    window.look_at(2);
    window.wait_for_state(SessionState::Connected);
    window.press_close_button();
    assert_eq!(window.dialogs(), ["Close 2 sessions?"]);
    window.session = None;
    window.click("close-sessions");
    assert!(!window.is_open());
    host.wait_for_log(before, "Received disconnect from", 2);
}

/// Whether there is a question about a host key as well or not.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn keeps_everything_behind_the_question_out_of_reach(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    let second = window.add(unknown_host(&host)).await;
    window.sessions(|sessions, window, cx| sessions.open_another(&second, window, cx));
    window.look_at(2);
    window.wait_for_state(SessionState::AwaitingHostKey);

    for (shown, asked) in [(2, true), (1, false)] {
        window.click_tab(shown);
        assert_eq!(window.asks_for_host_key(), asked);
        let title = window.shown_tab();
        window.press_quit();
        for position in 0..=2 {
            window.click_tab(position);
            window.middle_click_tab(position);
        }
        window.close_tab(1);
        window.click("new-session");
        window.click("toggle-side-panel");
        window.toggle_palette();
        window.press_close_tab();
        assert_eq!(window.palette(), None);
        assert!(window.is_there("side-panel"));
        assert_eq!(window.titles(), ["Vault", "127.0.0.1", "localhost"]);
        assert_eq!(window.shown_tab(), title);
        assert!(window.dialogs().contains(&"Close 1 session?".to_owned()));
        window.press("escape");
        assert_eq!(window.asks_for_host_key(), asked);
        assert_eq!(window.state(), SessionState::AwaitingHostKey);
    }
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn never_answers_a_question_about_a_host_key(cx: &mut TestAppContext) {
    let host = TestHost::exclusive();
    let mut window = Window::connected(&host, cx).await;
    let second = window.add(unknown_host(&host)).await;
    // The other session cannot get any further before the question is open.
    let paused = host.pause();
    window.sessions(|sessions, window, cx| sessions.connect(&second, window, cx));
    window.look_at(2);
    window.press_quit();
    drop(paused);
    window.wait_for_state(SessionState::AwaitingHostKey);
    assert_eq!(window.dialogs(), ["Close 1 session?"]);
    for key in ["enter", "escape"] {
        window.press(key);
        assert_eq!(window.dialogs(), ["Trust this host?"]);
        assert_eq!(window.state(), SessionState::AwaitingHostKey);
        // From now on, the question about the host key is below.
        window.press_quit();
        assert_eq!(window.dialogs().len(), 2);
    }
}

/// A click on the title bar takes the keyboard away from the buttons.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn stays_in_charge_after_a_click_on_the_title_bar(cx: &mut TestAppContext) {
    let host = TestHost::exclusive();
    let mut window = Window::connected(&host, cx).await;
    let second = window.add(unknown_host(&host)).await;
    let paused = host.pause();
    window.sessions(|sessions, window, cx| sessions.connect(&second, window, cx));
    window.look_at(2);
    window.press_quit();
    drop(paused);
    window.wait_for_state(SessionState::AwaitingHostKey);

    window.click_tab(0);
    window.press("enter");
    // The other question has not been forgotten, and neither is this one stuck.
    assert_eq!(window.dialogs(), ["Trust this host?"]);
    assert_eq!(window.state(), SessionState::AwaitingHostKey);
    window.press_quit();
    assert_eq!(window.dialogs().len(), 2);
    window.look_at(1);
    assert_eq!(window.state(), SessionState::Connected);
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn takes_the_place_of_the_command_palette(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    let ways: [fn(&mut Window); 3] = [WAYS_TO_END[0], WAYS_TO_END[1], |window| {
        window.choose("quit")
    }];
    for end in ways {
        for key in ["escape", "enter"] {
            window.toggle_palette();
            end(&mut window);
            assert_eq!(window.palette(), None);
            assert_eq!(window.dialogs(), ["Close 1 session?"]);
            // It has the keyboard, not an entry of the palette.
            window.press(key);
            assert!(window.dialogs().is_empty());
            assert_eq!(window.shown_tab(), "127.0.0.1");
            assert_eq!(window.terminal_focused(), Some(true));
        }
    }
}

/// A session may end or be connected while the user thinks about it.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn counts_the_sessions_that_are_connected_now(cx: &mut TestAppContext) {
    let host = TestHost::exclusive();
    let mut window = Window::connected(&host, cx).await;
    let target = window.add(host.target()).await;
    let paused = host.pause();
    window.sessions(|sessions, window, cx| sessions.open_another(&target, window, cx));
    window.press_quit();
    assert_eq!(window.dialogs(), ["Close 1 session?"]);
    drop(paused);
    window.look_at(2);
    window.wait_for_state(SessionState::Connected);
    assert_eq!(window.dialogs(), ["Close 2 sessions?"]);
    window.disconnect(2);
    window.wait_for_end(EndReason::ClosedByUser);
    assert_eq!(window.dialogs(), ["Close 1 session?"]);
}

/// Nothing is left to ask about, and nobody has agreed to quit.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn takes_the_question_back_when_no_session_is_left(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    window.press_quit();
    window.disconnect(1);
    window.wait_for_end(EndReason::ClosedByUser);
    assert!(window.dialogs().is_empty());
    assert!(window.is_open());
    window.press_quit();
    assert!(!window.is_open());
}

/// The keys that confirm quitting would accept the host key if the question
/// about it took the place of this one.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn trusts_no_host_when_the_last_session_ends(cx: &mut TestAppContext) {
    let host = TestHost::exclusive();
    let mut window = Window::connected(&host, cx).await;
    let before = host.log().len();
    let second = window.add(unknown_host(&host)).await;
    let paused = host.pause();
    window.sessions(|sessions, window, cx| sessions.connect(&second, window, cx));
    window.press_quit();
    drop(paused);
    window.look_at(2);
    window.wait_for_state(SessionState::AwaitingHostKey);

    window.look_at(1);
    window.disconnect(1);
    window.wait_for_end(EndReason::ClosedByUser);
    window.session = None;
    window.press("tab");
    window.press("enter");
    assert!(!window.is_open());
    let log = host.wait_for_log(before, "Connection closed by", 1);
    assert!(!log.contains("Accepted publickey"), "{log}");
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn asks_about_quitting_before_the_host_key(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    let second = window.add(unknown_host(&host)).await;
    window.sessions(|sessions, window, cx| sessions.connect(&second, window, cx));
    window.look_at(2);
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.press_quit();
    window.look_at(1);
    window.disconnect(1);
    window.wait_for_end(EndReason::ClosedByUser);
    assert_eq!(window.dialogs(), ["Trust this host?", "Quit CryTerm?"]);

    window.press("tab");
    window.press("escape");
    assert_eq!(window.dialogs(), ["Trust this host?"]);
    window.look_at(2);
    assert_eq!(window.state(), SessionState::AwaitingHostKey);
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn can_be_confirmed_by_keyboard(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    window.press_quit();
    window.press("tab");
    assert_eq!(window.dialogs(), ["Close 1 session?"]);
    window.press("enter");
    assert!(!window.is_open());
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn brings_the_window_to_the_front_to_ask(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    window.deactivate();
    assert!(!window.is_active());
    window.press_close_button();
    assert!(window.is_active());
}

/// Otherwise Windows would not find the buttons of the window there.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn keeps_presses_on_the_title_bar_from_the_question_about_a_host_key(
    cx: &mut TestAppContext,
) {
    let host = TestHost::shared();
    let mut window = Window::open(host.target(), cx).await;
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.draw();
    window.update(|window, cx| {
        // Beside the tabs.
        window.click_at("title-bar", point(px(900.), px(10.)), cx);
        window.render_frame(cx);
        assert_eq!(window.find("reject-host-key").focused(), Some(true));
    });
}

#[cfg(target_os = "linux")]
#[gpui_kit::test]
async fn closes_with_the_drawn_button_while_the_palette_is_open(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.draw_frame();
    window.draw();
    let button = window.update(|window, _| {
        let button = window.within("window-controls").find("close");
        button.bounds().center()
    });
    window.toggle_palette();
    window.draw();
    window.update(|window, cx| {
        let origin = window.find("dialog").bounds().origin;
        window.click_at("dialog", button - origin, cx);
    });
    window.advance_clock(Duration::ZERO);
    assert!(!window.is_open());
}

#[gpui_kit::test]
async fn shows_the_commands_in_the_menu_of_macos(cx: &mut TestAppContext) {
    run_on(OperatingSystem::Mac, cx);
    let mut window = Window::open_with(Vec::new(), cx).await;
    let menus = window.update(|window, cx| {
        let menus = cx.get_menus().unwrap().into_iter();
        let menus = menus.map(|menu| {
            let items = menu.items.iter().map(|item| {
                let OwnedMenuItem::Action {
                    name,
                    action,
                    disabled: false,
                    ..
                } = item
                else {
                    panic!("an item without a command in {}", menu.name);
                };
                let bindings = window.bindings_for_action(action.as_ref());
                let keys = bindings.iter().flat_map(KeyBinding::keystrokes);
                let keys: Vec<_> = keys
                    .map(|keys| keys.inner().unparse(OperatingSystem::Mac))
                    .collect();
                format!("{name} {}", keys.join(" ")).trim().to_owned()
            });
            (menu.name.to_string(), items.collect::<Vec<_>>())
        });
        menus.collect::<Vec<_>>()
    });
    let commands = [
        "Open command palette cmd-k",
        "New session",
        "New local shell cmd-t",
        "Open another session",
        "New host",
        "Import hosts",
        "New snippet",
        "New port forward",
        "Answer key request",
        "Split right cmd-d",
        "Split below cmd-shift-d",
        "Go to terminal left alt-cmd-left",
        "Go to terminal right alt-cmd-right",
        "Go to terminal above alt-cmd-up",
        "Go to terminal below alt-cmd-down",
        "Toggle focus mode cmd-shift-m",
        "Toggle broadcast cmd-shift-i",
        "Save workspace cmd-s",
        "Close terminal cmd-w",
        "Close tab",
        "Toggle side panel cmd-b",
        "Lock vault cmd-l",
    ];
    let expected = [
        ("CryTerm".to_owned(), vec!["Quit CryTerm cmd-q".to_owned()]),
        ("Commands".to_owned(), commands.map(str::to_owned).to_vec()),
    ];
    assert_eq!(menus, expected);

    // The menu dispatches like this.
    window.update(|window, cx| {
        let mut menus = cx.get_menus().unwrap();
        let OwnedMenuItem::Action { action, .. } = menus[0].items.remove(0) else {
            panic!("not a command");
        };
        window.dispatch_action(action, cx);
    });
    window.advance_clock(Duration::ZERO);
    assert!(!window.is_open());
}

/// Also while they connect again.
#[gpui_kit::test]
async fn asks_before_it_stops_port_forwards(cx: &mut TestAppContext) {
    let host = LoginHost::new("quit-forwards", "a password");
    let forwards = |atlas: &VaultHost| {
        ["first", "second"].map(|name| forward(name, atlas.id, local(free_port(), "db")))
    };
    let forwards = |atlas: &VaultHost| forwards(atlas).into();
    let mut window = forwards::open(&host, "a password", forwards, cx).await;
    toggle(&mut window, "first");
    wait_for(&mut window, "first", RUNNING);
    window.press_quit();
    assert_eq!(window.dialogs(), ["Stop 1 port forward?"]);
    assert_eq!(window.label("close-sessions").unwrap(), "Stop and quit");
    window.press("escape");
    assert!(window.is_open());

    toggle(&mut window, "second");
    wait_for(&mut window, "second", RUNNING);
    window.press_quit();
    assert_eq!(window.dialogs(), ["Stop 2 port forwards?"]);
    window.press("escape");

    let atlas = window.vault(|vault, _| vault.contents().unwrap().hosts[0].clone());
    window.sessions(|sessions, window, cx| sessions.connect(&atlas, window, cx));
    window.look_at_shown();
    window.wait_for_state(SessionState::Connected);
    window.press_quit();
    let title = "Close 1 session and stop 2 port forwards?";
    assert_eq!(window.dialogs(), [title]);
    assert_eq!(window.label("close-sessions").unwrap(), "Close all");

    window.press("escape");

    window.sessions(|sessions, window, cx| sessions.open_shell(window, cx));
    window.wait_until("the shell runs", |window| {
        window.label("terminal-state").as_deref() == Some("Running")
    });
    window.press_quit();
    let title = "Close 1 session and 1 local shell and stop 2 port forwards?";
    assert_eq!(window.dialogs(), [title]);

    host.set_online(false);
    window.wait_until("the session is over", |window| {
        window.dialogs() == ["Close 1 local shell and stop 2 port forwards?"]
    });
    window.click("close-sessions");
    assert!(!window.is_open());
}
