//! Locking by itself, and its settings. `just test-e2e` runs the test that needs
//! the test host.

mod support;

use std::time::{Duration, SystemTime};

use cryterm_app::{SessionState, VaultPhase};
use cryterm_vault::{AutoLock, KdfCost, Password, Vault};
use gpui_kit::{Role, TestAppContext, test::TestWindowExt};
use support::{
    network::silent_host,
    session::{PASSWORD, Window, data_dir_with_vault},
    target,
    test_host::TestHost,
};

type Input = fn(&mut Window);

const SECOND: Duration = Duration::from_secs(1);

const fn minutes(count: u64) -> Duration {
    Duration::from_secs(60 * count)
}

#[gpui_kit::test]
async fn locks_after_ten_minutes_without_input(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let mut window = Window::open(target("auto-lock", port), cx).await;
    window.advance_clock(minutes(10) - SECOND);
    assert!(!window.is_locked());
    window.advance_clock(SECOND);
    assert!(window.is_locked());
    window.assert_only_the_lock_screen_is_there();

    // It does so again, counted from unlocking.
    window.advance_clock(minutes(11));
    window.unlock();
    assert_eq!(window.titles(), ["Vault", "127.0.0.1"]);
    window.advance_clock(minutes(10) - SECOND);
    assert!(!window.is_locked());
    window.advance_clock(SECOND);
    assert!(window.is_locked());
}

/// Wherever the keyboard is and whoever handles the input.
#[gpui_kit::test]
async fn stays_open_as_long_as_there_is_input(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let mut window = Window::open(target("auto-lock-input", port), cx).await;
    let inputs: [(&str, Input); 8] = [
        ("key in the terminal", |window| window.press("a")),
        ("shortcut", |window| window.toggle_palette()),
        ("key in the palette", |window| window.press("down")),
        ("mouse over the palette", |window| window.move_mouse(300.)),
        ("shortcut in the palette", |window| window.toggle_palette()),
        ("mouse", |window| window.move_mouse(310.)),
        ("wheel", |window| window.turn_wheel()),
        ("click", |window| window.press_mouse()),
    ];
    for (name, input) in inputs {
        input(&mut window);
        window.advance_clock(minutes(10) - SECOND);
        assert!(!window.is_locked(), "{name}");
    }
    window.advance_clock(SECOND);
    assert!(window.is_locked());
}

/// It may only find out when the user is back, if the system has told nothing.
#[gpui_kit::test]
async fn locks_after_the_computer_has_slept_without_telling(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    let input_after = |window: &mut Window, duration: Duration| {
        window.auto_locker(|locker, cx| locker.handle_input(SystemTime::now() + duration, cx));
        window.advance_clock(Duration::ZERO);
    };
    input_after(&mut window, minutes(9));
    assert!(!window.is_locked());
    // Set back, the clock of the system says nothing, but the other one goes on.
    input_after(&mut window, Duration::ZERO);
    assert!(!window.is_locked());
    window.advance_clock(minutes(10) - SECOND);
    assert!(!window.is_locked());
    input_after(&mut window, minutes(10));
    assert!(window.is_locked());
}

#[gpui_kit::test]
async fn locks_when_the_computer_goes_to_sleep(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.auto_locker(|locker, cx| locker.handle_sleep(cx));
    assert!(window.is_locked());
    // Asleep or awake again, while it is locked: nothing stays behind.
    window.auto_locker(|locker, cx| locker.handle_sleep(cx));
    window.unlock();
    assert!(!window.is_locked());
}

/// It cannot lock before the job is done.
#[gpui_kit::test]
async fn locks_after_unlocking_if_the_computer_went_to_sleep_meanwhile(cx: &mut TestAppContext) {
    let dir = data_dir_with_vault();
    let mut window = Window::start(dir.path(), cx).await;
    let enter_and_sleep = |window: &mut Window, password: &str| {
        window.input(password);
        // The background only gets its turn after these.
        window.update(|window, cx| window.press("enter", cx));
        window.vault(|vault, _| assert!(matches!(vault.phase(), VaultPhase::Busy)));
        window.auto_locker(|locker, cx| locker.handle_sleep(cx));
        window.advance_clock(Duration::ZERO);
        assert!(window.is_locked());
    };
    enter_and_sleep(&mut window, PASSWORD);
    assert_eq!(window.problem(), None);
    // One that does not open the Vault does not affect the next.
    enter_and_sleep(&mut window, "not the password");
    window.unlock();
}

/// Every job that ends with a new Recovery Code. The user still gets to see it,
/// but only after unlocking.
#[gpui_kit::test]
async fn shows_a_new_recovery_code_after_the_computer_has_slept(cx: &mut TestAppContext) {
    let new_vault = tempfile::tempdir().unwrap();
    let mut window = Window::start(new_vault.path(), cx).await;
    window.vault(|vault, cx| drop(vault.create(password(), cx)));
    sleep_and_find_code(&mut window);
    window.close();
    cx.update(|cx| cx.clear_key_bindings());

    let dir = tempfile::tempdir().unwrap();
    let (vault, code) = Vault::create(dir.path(), &password(), KdfCost::MINIMUM).unwrap();
    drop(vault);
    let mut window = Window::start(dir.path(), cx).await;
    window.vault(|vault, cx| drop(vault.reset_password(code, password(), cx)));
    sleep_and_find_code(&mut window);
    window.close();
    cx.update(|cx| cx.clear_key_bindings());

    let mut window = Window::open_with(Vec::new(), cx).await;
    window.vault(|vault, cx| drop(vault.change_password(password(), password(), cx)));
    sleep_and_find_code(&mut window);
}

fn password() -> Password {
    Password::new(PASSWORD).unwrap()
}

/// The job is still running when the computer goes to sleep.
fn sleep_and_find_code(window: &mut Window) {
    window.auto_locker(|locker, cx| locker.handle_sleep(cx));
    window.advance_clock(Duration::ZERO);
    window.assert_only_the_lock_screen_is_there();
    assert_eq!(window.form_title(), "CryTerm is locked");
    window.input(PASSWORD);
    window.press("enter");
    assert_eq!(window.form_title(), "Write down your recovery code");
    assert!(window.label("recovery-code").is_some());
}

/// Windows sends such an event when a window is drawn anew under the pointer.
#[gpui_kit::test]
async fn ignores_a_mouse_that_does_not_move(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.move_mouse(300.);
    window.advance_clock(minutes(9));
    window.move_mouse(300.);
    window.advance_clock(minutes(1));
    assert!(window.is_locked());
}

/// It keeps the presses of the keys to itself.
#[gpui_kit::test]
async fn counts_what_an_input_method_writes_into_the_terminal(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let mut window = Window::open(target("auto-lock-composed", port), cx).await;
    window.advance_clock(minutes(9));
    window.compose("k", "\u{304b}");
    window.advance_clock(minutes(9));
    assert!(!window.is_locked());
    window.advance_clock(minutes(1));
    assert!(window.is_locked());
}

fn auto_lock(window: &mut Window) -> AutoLock {
    window.vault(|vault, _| vault.contents().unwrap().settings.auto_lock)
}

fn set_auto_lock(window: &mut Window, auto_lock: AutoLock) {
    window.vault(|vault, cx| {
        let change = vault.change(move |contents| contents.settings.auto_lock = auto_lock, cx);
        change.detach();
    });
    window.advance_clock(Duration::ZERO);
}

/// Which way to lock the settings show as chosen.
fn chosen(window: &mut Window) -> Vec<String> {
    let mut choices = window.elements(Role::RadioButton);
    choices.retain(|choice| choice.path().contains(&"auto-lock".into()));
    choices.retain(|choice| choice.checked() == Some(true));
    let labels = choices.iter().map(|choice| choice.label().unwrap());
    labels.map(str::to_owned).collect()
}

/// Clears the field for the minutes and presses these keys one after the other.
fn type_minutes(window: &mut Window, keys: &str) {
    window.click("minutes");
    window.press(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    });
    window.press("backspace");
    for key in keys.chars() {
        window.input(&key.to_string());
    }
    window.advance_clock(Duration::ZERO);
}

#[gpui_kit::test]
async fn applies_a_changed_time_at_once_and_after_a_restart(cx: &mut TestAppContext) {
    let dir = data_dir_with_vault();
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    window.click_area("Settings");
    assert_eq!(chosen(&mut window), ["After inactivity"]);
    type_minutes(&mut window, "3");
    assert_eq!(auto_lock(&mut window), AutoLock::AfterMinutes(3));
    window.advance_clock(minutes(3));
    assert!(window.is_locked());

    window.close();
    cx.update(|cx| cx.clear_key_bindings());
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    window.advance_clock(minutes(3) - SECOND);
    assert!(!window.is_locked());
    window.advance_clock(SECOND);
    assert!(window.is_locked());
}

#[gpui_kit::test]
async fn takes_only_one_to_sixty_minutes(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    // Fields only learn that they lose the keyboard in an active window.
    window.update(|window, _| window.activate_window());
    window.click_area("Settings");
    for (typed, minutes) in [
        ("60", 60),
        ("1", 1),
        // The key that makes it too much does nothing.
        ("61", 6),
        ("100", 10),
        ("05", 5),
        ("-7", 7),
        ("8.5", 8),
    ] {
        type_minutes(&mut window, typed);
        assert_eq!(
            auto_lock(&mut window),
            AutoLock::AfterMinutes(minutes),
            "{typed}"
        );
    }
    // Without a number it stays as it was, and the field shows that again.
    type_minutes(&mut window, "");
    assert_eq!(auto_lock(&mut window), AutoLock::AfterMinutes(8));
    window.press("tab");
    window.press("shift-tab");
    window.press("up");
    window.advance_clock(Duration::ZERO);
    assert_eq!(auto_lock(&mut window), AutoLock::AfterMinutes(9));
}

#[gpui_kit::test]
async fn locks_only_when_quitting_if_the_user_wants_that(cx: &mut TestAppContext) {
    let dir = data_dir_with_vault();
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    window.click_area("Settings");
    type_minutes(&mut window, "25");
    assert_eq!(window.label("unattended-hint"), None);
    window.click("when-quitting");
    assert_eq!(chosen(&mut window), ["When CryTerm quits"]);
    let hint = "Anyone who gets to this computer while CryTerm is running can use your vault and \
                your sessions, also after the computer was asleep.";
    assert_eq!(window.label("unattended-hint").as_deref(), Some(hint));
    window.advance_clock(minutes(120));
    window.auto_locker(|locker, cx| locker.handle_sleep(cx));
    assert!(!window.is_locked());

    window.close();
    cx.update(|cx| cx.clear_key_bindings());
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    window.advance_clock(minutes(120));
    assert!(!window.is_locked());
    window.click_area("Settings");
    window.click("after-inactivity");
    window.advance_clock(Duration::ZERO);
    assert_eq!(auto_lock(&mut window), AutoLock::AfterMinutes(10));
    window.advance_clock(minutes(10));
    assert!(window.is_locked());
}

/// Without a credential store, as here, the settings cannot choose it, but a Vault
/// may already say so.
#[gpui_kit::test]
async fn leaves_alone_that_only_the_user_locks(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    set_auto_lock(&mut window, AutoLock::Never);
    window.press_lock();
    window.unlock();
    window.click_area("Settings");
    assert!(chosen(&mut window).is_empty());
    assert!(window.is_there("unattended-hint"));
    window.advance_clock(minutes(120));
    window.auto_locker(|locker, cx| locker.handle_sleep(cx));
    assert!(!window.is_locked());
    assert_eq!(auto_lock(&mut window), AutoLock::Never);
}

#[cfg(unix)]
#[gpui_kit::test]
async fn shows_the_old_setting_again_if_the_new_one_cannot_be_written(cx: &mut TestAppContext) {
    use std::{fs, os::unix::fs::PermissionsExt};
    let dir = data_dir_with_vault();
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    window.click_area("Settings");
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o500)).unwrap();
    window.click("when-quitting");
    window.advance_clock(Duration::ZERO);
    assert!(window.is_there("unsaved-notice"));
    assert_eq!(chosen(&mut window), ["After inactivity"]);
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
}

/// The dialogs, forms and what is typed there go like when the user locks.
#[gpui_kit::test]
async fn keeps_nothing_half_done_when_it_locks_by_itself(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click_area("Settings");
    window.click("password-proof");
    window.input(PASSWORD);
    let before = window.vault(|vault, _| vault.contents().unwrap().clone());
    window.toggle_palette();
    window.advance_clock(minutes(10));
    window.assert_only_the_lock_screen_is_there();
    window.unlock();
    assert_eq!(window.palette(), None);
    window.click("set-new-password");
    let empty = "This is not the master password.";
    assert_eq!(window.problem().as_deref(), Some(empty));
    let mut after = window.vault(|vault, _| vault.contents().unwrap().clone());
    after.settings.password_entered_at = before.settings.password_entered_at;
    assert_eq!(after, before);
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn counts_typing_in_the_terminal_but_not_what_the_host_writes(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    window.advance_clock(minutes(9));
    window.run_command("i=0; while sleep 0.01; do echo $((i += 1)); done");
    window.advance_clock(minutes(9));
    let screen = window.screen();
    window.wait_until("the host has written", |window| window.screen() != screen);
    assert!(!window.is_locked());
    window.advance_clock(minutes(1));
    assert!(window.is_locked());
    assert_eq!(window.state(), SessionState::Connected);
}

/// The user comes back before the timer gets its turn, and the key they press must
/// not reach the host.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn keeps_from_the_host_a_key_that_comes_too_late(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    window.input("echo before");
    window.advance_clock_unnoticed(minutes(10));
    window.update(|window, cx| window.press("x", cx));
    window.advance_clock(Duration::ZERO);
    assert!(window.is_locked());
    window.unlock();
    window.run_command("-after");
    window.wait_until("the shell answers", |window| {
        window.screen().contains("\nbefore-after\n")
    });
}
