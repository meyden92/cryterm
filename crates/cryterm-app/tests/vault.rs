//! Setting up, unlocking and locking the Vault. `just test-e2e` runs the tests that
//! need the test host.
//!
//! Only the tests that create the Vault through the window take the time of a
//! real key derivation. They wait for it, however long it takes.

mod support;

use std::{fs, path::Path, thread, time::Duration};

use cryterm_app::{Host, LaunchTarget, SessionState};
use cryterm_ssh::EndReason;
use cryterm_vault::{AutoLock, KeyId, Password, SecretText, SshKey, Vault, VaultError};
use gpui_kit::{
    OperatingSystem, Role, TestAppContext,
    test::{TestQueryExt, TestWindowExt},
};
use support::{
    network::silent_host,
    session::{PASSWORD, Window, data_dir_with_vault, run_on},
    target,
    test_host::TestHost,
};

async fn start<'a>(dir: &Path, cx: &'a mut TestAppContext) -> Window<'a> {
    Window::start(Vec::new(), None, dir, cx).await
}

#[gpui_kit::test]
async fn leads_through_the_setup_and_asks_for_the_password_after_a_restart(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    // The app creates its folder itself.
    let dir = dir.path().join("CryTerm");
    let mut window = start(&dir, cx).await;
    assert_eq!(window.form_title(), "Create your vault");
    assert_eq!(window.problem(), None);

    window.input("too short");
    window.press("enter");
    window.input("too short");
    window.press("enter");
    let too_short = "The master password needs at least 12 characters.";
    assert_eq!(window.problem().as_deref(), Some(too_short));
    window.press("shift-tab");
    window.input("but no longer");
    window.press("enter");
    window.press("enter");
    let different = "The two passwords are not the same.";
    assert_eq!(window.problem().as_deref(), Some(different));
    assert!(!dir.exists());

    window.close();
    cx.update(|cx| cx.clear_key_bindings());
    let mut window = start(&dir, cx).await;
    window.input(PASSWORD);
    window.press("tab");
    window.input(PASSWORD);
    window.click("create-vault");
    assert_eq!(window.form_title(), "Write down your recovery code");
    let code = window.label("recovery-code").unwrap();
    let groups: Vec<_> = code.split(' ').collect();
    assert_eq!(groups.len(), 8);
    assert!(groups.iter().all(|group| group.len() == 4), "{groups:?}");
    // Losing the code by accident is not possible.
    window.toggle_palette();
    window.press_lock();
    assert!(window.is_locked());
    window.input(PASSWORD);
    window.press("enter");
    assert_eq!(window.label("recovery-code"), Some(code.clone()));
    window.input("nope");
    window.press("enter");
    let wrong = "This is not that group of the code.";
    assert_eq!(window.problem().as_deref(), Some(wrong));
    // All of it is in reach in the smallest window.
    window.resize(880., 540.);
    window.update(|window, _| {
        assert!(
            window.find("vault-form-title").bounds().top()
                >= window.find("title-bar").bounds().bottom()
        );
        assert!(window.find("vault-problem").bounds().bottom() <= window.viewport_size().height);
    });

    let question = window.label("asked-group").unwrap();
    let asked = question.chars().find(char::is_ascii_digit).unwrap();
    let asked = asked.to_digit(10).unwrap() as usize - 1;
    window.input(groups[(asked + 1) % 8]);
    window.press("enter");
    assert_eq!(window.form_title(), "Write down your recovery code");
    window.input(&groups[asked].to_lowercase());
    window.click("confirm-recovery-code");
    assert_eq!(window.shown_tab(), "Vault");
    assert!(!window.is_there("recovery-code"));

    window.close();
    cx.update(|cx| cx.clear_key_bindings());
    let mut window = start(&dir, cx).await;
    window.unlock();
    assert_eq!(window.shown_tab(), "Vault");
}

#[gpui_kit::test]
async fn opens_only_with_the_master_password(cx: &mut TestAppContext) {
    let dir = data_dir_with_vault();
    let mut window = start(dir.path(), cx).await;
    assert_eq!(window.form_title(), "CryTerm is locked");
    assert_eq!(window.problem(), None);
    // Nothing to try.
    window.press("enter");
    assert_eq!(window.problem(), None);
    for wrong in ["another password", "short"] {
        window.input(wrong);
        window.press("enter");
        let problem = window.problem();
        assert_eq!(problem.as_deref(), Some("This is not the master password."));
    }
    // The field is empty again and still has the keyboard.
    window.input(PASSWORD);
    window.click("unlock");
    assert!(!window.is_locked());
    assert_eq!(window.shown_area(), "Hosts");
}

#[gpui_kit::test]
async fn stays_usable_while_it_unlocks(cx: &mut TestAppContext) {
    let dir = data_dir_with_vault();
    let mut window = start(dir.path(), cx).await;
    window.input(PASSWORD);
    // The background only gets its turn after these.
    window.update(|window, cx| window.press("enter", cx));
    window.update(|window, cx| {
        window.render_frame(cx);
        let progress = window.find("vault-progress");
        assert_eq!(progress.label(), Some("Unlocking…"));
        assert_eq!(window.find("unlock").disabled(), Some(true));
    });
    window.press_quit();
    assert!(!window.is_open());
}

#[gpui_kit::test]
async fn hides_the_password_from_assistive_technologies(cx: &mut TestAppContext) {
    let dir = data_dir_with_vault();
    let mut window = start(dir.path(), cx).await;
    window.input("typed password");
    window.draw();
    window.update(|window, _| {
        let elements = window.elements();
        assert!(
            elements
                .iter()
                .any(|it| it.role() == Some(Role::PasswordInput))
        );
        for element in elements {
            assert_ne!(element.value(), Some("typed password"));
        }
    });
}

#[gpui_kit::test]
async fn tells_why_the_vault_cannot_be_opened(cx: &mut TestAppContext) {
    let dir = data_dir_with_vault();
    let path = dir.path().join("vault.cryterm");
    let intact = fs::read(&path).unwrap();
    let mut damaged_content = intact.clone();
    *damaged_content.last_mut().unwrap() ^= 1;
    let mut newer = intact.clone();
    newer[7] = 2;
    let damaged = "The vault file is damaged and cannot be opened. CryTerm leaves it as it is.";
    let update = "A newer version of CryTerm has written this vault. Update CryTerm to open it.";
    for (file, reason) in [
        (&intact[..100], damaged),
        (&[][..], damaged),
        (&damaged_content, damaged),
        (&newer, update),
    ] {
        fs::write(&path, file).unwrap();
        let mut window = start(dir.path(), cx).await;
        window.input(PASSWORD);
        window.press("enter");
        assert!(window.is_locked());
        assert_eq!(window.problem().as_deref(), Some(reason));
        window.close();
        assert_eq!(fs::read(&path).unwrap(), file);
        cx.update(|cx| cx.clear_key_bindings());
    }

    // What can be told without the password is told before, and a password that
    // is too short changes nothing about it.
    let mut window = start(dir.path(), cx).await;
    assert_eq!(window.problem().as_deref(), Some(update));
    window.input("short");
    window.press("enter");
    assert_eq!(window.problem().as_deref(), Some(update));
}

#[gpui_kit::test]
async fn leaves_the_vault_to_the_cryterm_that_has_it_open(cx: &mut TestAppContext) {
    let dir = data_dir_with_vault();
    let password = Password::new(PASSWORD).unwrap();
    let other = Vault::unlock(dir.path(), &password).unwrap();
    let mut window = start(dir.path(), cx).await;
    window.input(PASSWORD);
    window.press("enter");
    let in_use = "The vault is already open in another CryTerm. Quit that one first.";
    assert_eq!(window.problem().as_deref(), Some(in_use));
    drop(other);
    window.unlock();

    // Locked, it is free for the other one again.
    let unlock = || Vault::unlock(dir.path(), &password);
    assert_eq!(unlock().unwrap_err(), VaultError::InUse);
    window.press_lock();
    unlock().unwrap();
}

/// Two may be set up at the same time.
#[gpui_kit::test]
async fn does_not_replace_a_vault_that_another_one_has_created(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut window = start(dir.path(), cx).await;
    let created = data_dir_with_vault();
    let path = dir.path().join("vault.cryterm");
    fs::copy(created.path().join("vault.cryterm"), &path).unwrap();
    let before = fs::read(&path).unwrap();
    for _ in 0..2 {
        window.input("a password of my own");
        window.press("enter");
    }
    assert_eq!(fs::read(&path).unwrap(), before);
    window.unlock();
}

#[gpui_kit::test]
async fn connects_to_the_start_target_only_after_unlocking(cx: &mut TestAppContext) {
    let (listener, port) = silent_host();
    listener.set_nonblocking(true).unwrap();
    let dir = data_dir_with_vault();
    let start = target("vault-target", port);
    let mut window = Window::start(Vec::new(), Some(start), dir.path(), cx).await;
    window.watch(Duration::from_millis(200));
    assert!(listener.accept().is_err());
    window.unlock();
    assert_eq!(window.state(), SessionState::Connecting);
    assert_eq!(window.terminal_focused(), Some(true));
    // Once is enough.
    window.press_lock();
    window.unlock();
    assert_eq!(window.titles(), ["Vault", "127.0.0.1"]);
}

/// The palette and dialogs lie beside the content of the window.
#[gpui_kit::test]
async fn shows_nothing_but_the_lock_screen(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let host = |name: &str| Host {
        name: name.to_owned(),
        ..target(name, port).into()
    };
    let hosts = vec![host("hidden-atlas"), host("hidden-harbor")];
    let mut window = Window::open_with(hosts.clone(), None, cx).await;
    let preparations: [fn(&mut Window); 4] = [
        |_| {},
        |window| window.toggle_palette(),
        |window| {
            window.tooltip_of_tab(1);
        },
        |window| {
            window.click_tab(0);
            window.toggle_palette();
            window.input("atlas");
        },
    ];
    window.sessions(|sessions, window, cx| sessions.connect(&hosts[0], window, cx));
    window.connect_screen_reader();
    for prepare in preparations {
        prepare(&mut window);
        assert!(window.accessibility_tree().contains("hidden-atlas"));
        window.press_lock();
        window.assert_only_the_lock_screen_is_there();
        let tree = window.accessibility_tree();
        assert!(
            tree.contains("CryTerm is locked") && !tree.contains("hidden"),
            "{tree}"
        );
        assert_eq!(window.terminal_focused(), None);

        // Only quitting still works.
        window.toggle_palette();
        window.press_close_tab();
        window.press("tab");
        window.press("shift-tab");
        assert!(window.is_locked());
        assert_eq!(window.palette(), None);
        window.unlock();
        assert_eq!(window.palette(), None);
        assert_eq!(window.titles(), ["Vault", "hidden-atlas"]);
    }
    window.press_lock();
    window.press_quit();
    assert!(!window.is_open());
}

/// A tab hangs on the pointer until the mouse button is released.
#[gpui_kit::test]
async fn lets_go_of_a_tab_that_is_being_moved(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let mut window = Window::open(target("vault-drag", port), cx).await;
    window.start_dragging_tab(1);
    assert!(window.is_dragging());
    window.press_lock();
    assert!(window.is_locked());
    assert!(!window.is_dragging());
}

#[gpui_kit::test]
async fn comes_back_as_it_was(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let host = Host::from(target("as-it-was", port));
    let mut window = Window::open_with(vec![host.clone()], None, cx).await;
    let card = gpui_kit::ElementId::from(host.id);
    window.update(|window, cx| window.click(card.clone(), cx));
    window.press_lock();
    window.unlock();
    assert_eq!(window.shown_tab(), "Vault");
    window.update(|window, _| assert_eq!(window.find(card).selected(), Some(true)));

    window.click("toggle-side-panel");
    window.click_area("Snippets");
    window.press_lock();
    window.unlock();
    assert_eq!(window.shown_area(), "Snippets");
    window.click_area("Hosts");
    assert!(!window.is_there("side-panel"));
}

#[gpui_kit::test]
async fn locks_with_the_keys_of_the_system_and_from_the_palette(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    for (os, keys) in [
        (OperatingSystem::Mac, "cmd-l"),
        (OperatingSystem::Windows, "ctrl-shift-l"),
        (OperatingSystem::Linux, "ctrl-shift-l"),
    ] {
        run_on(os, cx);
        let start = target("vault-keys", port);
        let mut window = Window::open(start, cx).await;
        assert_eq!(window.terminal_focused(), Some(true));
        // Belongs to the terminal.
        window.press("ctrl-l");
        assert!(!window.is_locked(), "on {os:?}");
        window.press(keys);
        assert!(window.is_locked(), "on {os:?}");
        window.unlock();
        window.toggle_palette();
        window.choose("lock vault");
        assert!(window.is_locked(), "on {os:?}");
        window.close();
        cx.update(|cx| cx.clear_key_bindings());
    }
}

#[gpui_kit::test]
async fn ends_a_session_that_is_still_connecting(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let mut window = Window::open(target("vault-connecting", port), cx).await;
    window.press_lock();
    window.wait_for_end(EndReason::ClosedByUser);
    window.unlock();
    let notice = Some("You closed the session.".to_owned());
    assert_eq!(window.label("session-notice"), notice);
    assert_eq!(window.terminal_focused(), Some(true));
}

#[gpui_kit::test]
async fn keeps_changes_in_their_order_even_if_it_locks_right_after(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), None, cx).await;
    let minutes = |window: &mut Window| {
        window.vault(|vault, _| match vault.contents()?.settings.auto_lock {
            AutoLock::AfterMinutes(minutes) => Some(minutes),
            other => panic!("{other:?}"),
        })
    };
    let before = minutes(&mut window);
    window.vault(|vault, cx| {
        for minutes in [3, 5, 7] {
            // Nobody waits for the result.
            drop(vault.change(
                move |contents| {
                    contents.settings.auto_lock = AutoLock::AfterMinutes(minutes);
                },
                cx,
            ));
        }
        // Not written yet, so not visible either.
        assert!(vault.contents().is_some());
    });
    window.press_lock();
    assert_eq!(minutes(&mut window), None);
    window.unlock();
    assert_ne!(before, Some(7));
    assert_eq!(minutes(&mut window), Some(7));
}

#[gpui_kit::test]
async fn gives_no_private_key_away_once_it_is_locked(cx: &mut TestAppContext) {
    let dir = data_dir_with_vault();
    let id = KeyId::random();
    let mut vault = Vault::unlock(dir.path(), &Password::new(PASSWORD).unwrap()).unwrap();
    let key = SshKey {
        id,
        name: "invented".to_owned(),
        algorithm: "ssh-ed25519".to_owned(),
        fingerprint: String::new(),
        public_key: String::new(),
        private_key: vault.seal(&SecretText::new("an invented key".to_owned())),
        created_at: std::time::SystemTime::now(),
        last_used: None,
        deleted_at: None,
    };
    vault.change(|contents| contents.keys.push(key)).unwrap();
    drop(vault);

    let mut window = start(dir.path(), cx).await;
    window.unlock();
    let key = window.vault(|vault, cx| vault.private_key(id, cx)).await;
    assert_eq!(key.unwrap().as_str(), "an invented key");
    let key = window.vault(|vault, cx| {
        let key = vault.private_key(id, cx);
        // The key is still being read.
        vault.lock(cx);
        key
    });
    assert_eq!(key.await.err(), Some(VaultError::Missing));
}

#[cfg(unix)]
#[gpui_kit::test]
async fn tells_when_a_change_cannot_be_written(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let dir = data_dir_with_vault();
    let mut window = start(dir.path(), cx).await;
    window.unlock();
    let set_mode = |mode| {
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(mode)).unwrap();
    };
    let change = |window: &mut Window| {
        window.vault(|vault, cx| {
            vault
                .change(|contents| contents.settings.auto_lock = AutoLock::Never, cx)
                .detach();
        });
        window.advance_clock(Duration::ZERO);
        window.vault(|vault, _| vault.contents().unwrap().settings.auto_lock)
    };

    set_mode(0o500);
    assert_ne!(change(&mut window), AutoLock::Never);
    let notice = "The last change is not saved. The vault cannot be written: permission denied.";
    assert_eq!(window.label("unsaved-notice").as_deref(), Some(notice));
    window.click("dismiss-unsaved-notice");
    assert_eq!(window.label("unsaved-notice"), None);

    change(&mut window);
    assert!(window.is_there("unsaved-notice"));
    set_mode(0o700);
    assert_eq!(change(&mut window), AutoLock::Never);
    assert!(!window.is_there("unsaved-notice"));
}

/// Every way for keys to get to the Host, also before the lock screen is drawn.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn keeps_from_the_host_what_is_typed_while_it_is_locked(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    window.input("echo before");
    window.press_lock_and_type_on("typed-late");
    assert!(window.is_locked());
    window.input("typed-later");
    window.press("enter");
    window.unlock();
    assert_eq!(window.terminal_focused(), Some(true));
    window.run_command("-after");
    window.wait_until("the shell answers", |window| {
        window.screen().contains("\nbefore-after\n")
    });
    let screen = window.screen();
    assert!(
        !screen.contains("typed") && !screen.contains(PASSWORD),
        "{screen}"
    );
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn goes_on_with_a_session_that_floods_it(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    window.run_command("seq 20000; echo $((6 * 7)) reached; yes flood");
    window.press_lock();
    window.wait_until("all of it has gone by", |window| {
        window.screen().contains("flood\nflood")
    });
    assert!(window.is_locked());
    assert_eq!(window.state(), SessionState::Connected);
    window.unlock();
    assert_eq!(window.terminal_focused(), Some(true));
    window.press("ctrl-c");
    window.wait_for_prompt();
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn tells_after_unlocking_why_a_session_has_ended(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    window.run_command("sleep 1; echo last-words; exit 3");
    window.press_lock();
    window.wait_for_end(EndReason::ClosedByHost {
        exit_status: Some(3),
    });
    window.assert_only_the_lock_screen_is_there();
    window.unlock();
    let notice = "The host closed the session with exit status 3.";
    assert_eq!(window.label("session-notice").as_deref(), Some(notice));
    assert!(window.screen().contains("\nlast-words\n"));
}

/// The question may be open already or only come up now.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn does_not_log_in_to_a_host_nobody_has_confirmed(cx: &mut TestAppContext) {
    let host = TestHost::exclusive();
    let before = host.log().len();
    let mut window = Window::open(host.target(), cx).await;
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.press_lock();
    window.assert_only_the_lock_screen_is_there();
    window.wait_for_end(EndReason::ClosedByUser);
    window.unlock();
    assert!(window.dialogs().is_empty());

    let paused = host.pause();
    window.click("reconnect");
    window.press_lock();
    drop(paused);
    window.wait_for_end(EndReason::ClosedByUser);
    window.watch(Duration::from_millis(500));
    window.assert_only_the_lock_screen_is_there();
    window.unlock();
    assert!(window.dialogs().is_empty());
    let log = host.wait_for_log(before, "Connection closed by", 1);
    assert!(!log.contains("Accepted publickey"), "{log}");
}

/// What a session has reported just before the end, but the window only gets to
/// know while it is locked.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn neither_asks_nor_takes_input_for_late_news_of_a_session(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    // By this address, the host is not trusted yet.
    let second = Host::from(LaunchTarget {
        host: "localhost".to_owned(),
        ..host.target()
    });
    let known = Host::from(host.target());
    for (host, late) in [
        (&second, SessionState::AwaitingHostKey),
        (&known, SessionState::Connected),
    ] {
        window.sessions(|sessions, window, cx| sessions.open_another(host, window, cx));
        window.look_at_shown();
        // Only the network goes on meanwhile.
        thread::sleep(Duration::from_secs(1));
        assert_eq!(window.state(), SessionState::Connecting);
        let news = window.lock_and_watch_the_tab();
        window.wait_for_end(EndReason::ClosedByUser);
        let news = news.borrow();
        assert!(news.iter().any(|(state, ..)| *state == late), "{news:?}");
        for (state, has_dialog, takes_input) in news.iter() {
            assert!(!has_dialog && !takes_input, "{state:?}");
        }
        window.unlock();
    }
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn takes_the_place_of_the_question_about_quitting(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    // Beside a monitor of the session.
    window.click_tab(0);
    assert_eq!(window.tiles("live-sessions").len(), 1);
    window.press_quit();
    window.press_lock();
    assert!(window.dialogs().is_empty());
    window.assert_only_the_lock_screen_is_there();

    // It asks here as well, and gives the keyboard back.
    window.press_quit();
    assert_eq!(window.dialogs(), ["Close 1 session?"]);
    window.press("escape");
    window.unlock();
    assert_eq!(window.tiles("live-sessions").len(), 1);
    window.press_lock();
    window.press_quit();
    window.click("close-sessions");
    assert!(!window.is_open());
}
