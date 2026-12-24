//! Opening the Vault with Quick Unlock, with a fingerprint check that belongs to the
//! test. It asks on a thread of its own, so the tests wait for it.

mod support;

use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

use cryterm_app::{Availability, QuickUnlockError, StoredKeys, VaultPhase};
use cryterm_vault::{AutoLock, Backup, KdfCost, Password, Vault};
use gpui_kit::{TestAppContext, test::TestWindowExt};
use support::{
    key_store::{Access, TestKeyStore},
    network::silent_host,
    quick_unlock::TestQuickUnlock,
    session::{PASSWORD, Window, confirm_recovery_code, data_dir_with_vault},
    target,
};
use tempfile::TempDir;

type Act = fn(&mut Window);

const PASSWORD_DUE: &str = "You last entered your master password more than 14 days ago. Enter it \
                            now, then Quick Unlock works again.";
const CLOCK_SET_BACK: &str = "The clock of this computer is behind the time at which you last \
                              entered your master password. Enter it now, then Quick Unlock works \
                              again.";
const INVALIDATED: &str = "Quick Unlock is off now, because the fingerprints on this device have \
                           changed or its file no longer fits the vault. Enter your master \
                           password. After that, you can switch Quick Unlock on again in the \
                           settings.";
const UNAVAILABLE: &str = "Quick Unlock cannot be used now, for example because the lid is closed \
                           or a fingerprint was wrong too often.";
const FAILED: &str = "Quick Unlock has failed.";
const WRONG_PASSWORD: &str = "This is not the master password.";
const CONFIRM: &str = "Confirm with your fingerprint, or enter your master password.";

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const MINUTE: Duration = Duration::from_secs(60);

fn password() -> Password {
    Password::new(PASSWORD).unwrap()
}

fn file(dir: &TempDir) -> PathBuf {
    dir.path().join("quick-unlock")
}

/// A Vault for which Quick Unlock is on.
fn switched_on() -> (TempDir, TestQuickUnlock) {
    let (dir, quick_unlock) = (data_dir_with_vault(), TestQuickUnlock::default());
    quick_unlock.switch_on(&Vault::unlock(dir.path(), &password()).unwrap());
    (dir, quick_unlock)
}

fn set_entered_at(dir: &Path, time: SystemTime) {
    let mut vault = Vault::unlock(dir, &password()).unwrap();
    vault
        .change(|contents| contents.settings.password_entered_at = time)
        .unwrap();
}

fn entered_at(window: &mut Window) -> SystemTime {
    window.vault(|vault, _| vault.contents().unwrap().settings.password_entered_at)
}

#[track_caller]
fn wait_for_question(window: &mut Window, quick_unlock: &TestQuickUnlock) {
    window.wait_until("it asks", |_| quick_unlock.is_asking());
}

#[track_caller]
fn wait_until_open(window: &mut Window) {
    window.wait_until("the vault is open", |window| !window.is_locked());
}

/// Locks like the time without input does.
#[track_caller]
fn lock_by_itself(window: &mut Window) {
    window.vault(|vault, cx| vault.lock(cx));
    window.advance_clock(Duration::ZERO);
    assert!(window.is_locked());
}

/// Lets the window do one thing at a time until the Vault is being opened.
fn go_on_until_busy(window: &mut Window) {
    while !window.vault(|vault, _| matches!(vault.phase(), VaultPhase::Busy)) {
        std::thread::sleep(Duration::from_millis(1));
        window.tick();
    }
}

fn can_be_switched_on(window: &mut Window) -> bool {
    window.is_there("switch-on-quick-unlock")
}

#[track_caller]
fn switch_on(window: &mut Window, password: &str) {
    window.wait_until("it is offered", can_be_switched_on);
    window.click("quick-unlock-password");
    window.input(password);
    window.press("enter");
}

#[gpui_kit::test]
async fn opens_the_vault_after_it_was_switched_on_with_the_password(cx: &mut TestAppContext) {
    let (dir, quick_unlock) = (data_dir_with_vault(), TestQuickUnlock::default());
    let long_ago = SystemTime::now() - 10 * DAY;
    set_entered_at(dir.path(), long_ago);
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    assert!(!window.is_there("quick-unlock"));
    window.unlock();
    window.click_area("Settings");
    for wrong in ["short", "not the password"] {
        switch_on(&mut window, wrong);
        assert_eq!(
            window.label("quick-unlock-problem").as_deref(),
            Some(WRONG_PASSWORD)
        );
        assert!(!file(&dir).exists());
    }
    switch_on(&mut window, PASSWORD);
    assert_eq!(window.label("quick-unlock-problem"), None);
    assert!(window.is_there("switch-off-quick-unlock"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(file(&dir)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let was_entered_at = entered_at(&mut window);
    assert_eq!(quick_unlock.questions(), 0);
    window.close();

    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    wait_for_question(&mut window, &quick_unlock);
    assert_eq!(window.label("vault-progress").as_deref(), Some(CONFIRM));
    window.assert_only_the_lock_screen_is_there();
    quick_unlock.confirm();
    wait_until_open(&mut window);
    assert_eq!(quick_unlock.questions(), 1);
    assert_eq!(entered_at(&mut window), was_entered_at);

    window.click_area("Settings");
    window.click("switch-off-quick-unlock");
    assert!(!file(&dir).exists());
    assert!(can_be_switched_on(&mut window));
    lock_by_itself(&mut window);
    window.settle();
    assert!(!window.is_there("quick-unlock"));
    window.close();
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    window.settle();
    assert!(window.is_locked());
    assert_eq!(quick_unlock.questions(), 1);
}

#[gpui_kit::test]
async fn counts_the_password_that_switches_it_on(cx: &mut TestAppContext) {
    let (dir, quick_unlock) = (data_dir_with_vault(), TestQuickUnlock::default());
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    window.unlock();
    let before = entered_at(&mut window);
    window.click_area("Settings");
    switch_on(&mut window, PASSWORD);
    assert!(entered_at(&mut window) > before);
}

/// The Vault locks before that is done.
#[gpui_kit::test]
async fn forgets_the_password_in_the_settings_when_it_locks(cx: &mut TestAppContext) {
    let (dir, quick_unlock) = (data_dir_with_vault(), TestQuickUnlock::default());
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    window.unlock();
    window.click_area("Settings");
    window.wait_until("it is offered", can_be_switched_on);
    window.click("quick-unlock-password");
    window.input(PASSWORD);
    window.press_lock();
    window.unlock();
    window.click("switch-on-quick-unlock");
    window.settle();
    assert!(can_be_switched_on(&mut window));
    assert!(!file(&dir).exists());
}

#[gpui_kit::test]
async fn says_why_it_cannot_be_switched_on(cx: &mut TestAppContext) {
    let (dir, quick_unlock) = (data_dir_with_vault(), TestQuickUnlock::default());
    quick_unlock.set_availability(Availability::Unavailable);
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    window.connect_screen_reader();
    window.unlock();
    window.click_area("Settings");
    let no_sensor = "It cannot be switched on, because this device has no fingerprint sensor";
    window.wait_until("it says so", |window| {
        window.accessibility_tree().contains(no_sensor)
    });
    assert!(!can_be_switched_on(&mut window));

    // The user looks after it in the settings of the system.
    quick_unlock.set_availability(Availability::NotSetUp);
    window.deactivate();
    window.activate();
    let no_finger = "It cannot be switched on, because no fingerprint is set up on this device.";
    window.wait_until("it says so", |window| {
        window.accessibility_tree().contains(no_finger)
    });
    assert!(!can_be_switched_on(&mut window));
    quick_unlock.set_availability(Availability::Available);
    window.deactivate();
    window.activate();
    for (error, problem) in [
        (QuickUnlockError::Unavailable, UNAVAILABLE),
        (QuickUnlockError::Failed("test".into()), FAILED),
    ] {
        quick_unlock.refuse_to_seal(error);
        switch_on(&mut window, PASSWORD);
        assert_eq!(
            window.label("quick-unlock-problem").as_deref(),
            Some(problem)
        );
        assert!(!file(&dir).exists());
    }
}

/// Nobody can write or delete a file in the folder.
#[cfg(unix)]
#[gpui_kit::test]
async fn stays_as_it_is_if_its_file_cannot_change(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let set_mode = |dir: &TempDir, mode| {
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(mode)).unwrap();
    };
    let (dir, quick_unlock) = (data_dir_with_vault(), TestQuickUnlock::default());
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    window.unlock();
    window.click_area("Settings");
    set_mode(&dir, 0o500);
    switch_on(&mut window, PASSWORD);
    assert_eq!(
        window.label("quick-unlock-problem").as_deref(),
        Some("The file of Quick Unlock cannot be written.")
    );
    assert!(can_be_switched_on(&mut window));

    set_mode(&dir, 0o700);
    switch_on(&mut window, PASSWORD);
    set_mode(&dir, 0o500);
    window.click("switch-off-quick-unlock");
    assert_eq!(
        window.label("quick-unlock-problem").as_deref(),
        Some("The file of Quick Unlock cannot be deleted.")
    );
    assert!(window.is_there("switch-off-quick-unlock"));
    set_mode(&dir, 0o700);
}

#[gpui_kit::test]
async fn shows_nothing_where_the_system_does_not_support_it(cx: &mut TestAppContext) {
    let (dir, quick_unlock) = switched_on();
    quick_unlock.set_availability(Availability::Unsupported);
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    window.connect_screen_reader();
    window.settle();
    assert!(!window.accessibility_tree().contains("Quick Unlock"));
    window.unlock();
    window.click_area("Settings");
    window.settle();
    assert!(!window.accessibility_tree().contains("Quick Unlock"));
    assert_eq!(quick_unlock.questions(), 0);
}

#[gpui_kit::test]
async fn asks_for_the_password_after_14_days_or_with_a_wrong_clock(cx: &mut TestAppContext) {
    let now = SystemTime::now();
    let (dir, quick_unlock) = switched_on();
    set_entered_at(dir.path(), now - 14 * DAY + MINUTE);
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    wait_for_question(&mut window, &quick_unlock);
    quick_unlock.confirm();
    wait_until_open(&mut window);
    window.close();

    for (time, reason) in [
        (now - 14 * DAY - MINUTE, PASSWORD_DUE),
        (now + 60 * MINUTE, CLOCK_SET_BACK),
    ] {
        set_entered_at(dir.path(), time);
        let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
        wait_for_question(&mut window, &quick_unlock);
        quick_unlock.confirm();
        window.wait_until("it says why", |window| {
            assert!(window.vault(|vault, _| vault.contents().is_none()));
            window.is_there("quick-unlock-problem")
        });
        window.assert_only_the_lock_screen_is_there();
        assert_eq!(
            window.label("quick-unlock-problem").as_deref(),
            Some(reason)
        );
        window.unlock();
        lock_by_itself(&mut window);
        assert_eq!(window.label("quick-unlock-problem"), None);
        wait_for_question(&mut window, &quick_unlock);
        quick_unlock.confirm();
        wait_until_open(&mut window);
        window.close();
    }
}

#[gpui_kit::test]
async fn leads_to_the_password_after_cancelling(cx: &mut TestAppContext) {
    let (dir, quick_unlock) = switched_on();
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    wait_for_question(&mut window, &quick_unlock);
    quick_unlock.refuse(QuickUnlockError::Cancelled);
    window.wait_until("it is over", |window| !window.is_there("vault-progress"));
    window.settle();
    window.deactivate();
    window.activate();
    window.settle();
    assert_eq!(quick_unlock.questions(), 1);
    assert_eq!(window.label("quick-unlock-problem"), None);

    window.click("quick-unlock");
    wait_for_question(&mut window, &quick_unlock);
    quick_unlock.refuse(QuickUnlockError::Cancelled);
    window.settle();
    assert_eq!(quick_unlock.questions(), 2);
    // The field has the keyboard.
    window.unlock();
}

#[gpui_kit::test]
async fn asks_only_once_the_window_is_active(cx: &mut TestAppContext) {
    let (dir, quick_unlock) = switched_on();
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    window.wait_until("the first dialog", |_| quick_unlock.is_asking());
    window.unlock();
    quick_unlock.refuse(QuickUnlockError::Cancelled);
    window.deactivate();
    lock_by_itself(&mut window);
    window.settle();
    assert_eq!(quick_unlock.questions(), 1);
    window.activate();
    wait_for_question(&mut window, &quick_unlock);
    quick_unlock.refuse(QuickUnlockError::Cancelled);
    window.settle();
    window.deactivate();
    window.activate();
    window.settle();
    assert_eq!(quick_unlock.questions(), 2);
}

#[gpui_kit::test]
async fn does_not_ask_right_after_locking_by_hand(cx: &mut TestAppContext) {
    let (dir, quick_unlock) = switched_on();
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    wait_for_question(&mut window, &quick_unlock);
    quick_unlock.confirm();
    wait_until_open(&mut window);
    window.press_lock();
    // Whatever happens to the Vault is no reason to ask either.
    window.input("not the password");
    window.press("enter");
    window.settle();
    assert_eq!(quick_unlock.questions(), 1);
    // The user comes back.
    window.deactivate();
    window.activate();
    wait_for_question(&mut window, &quick_unlock);
    quick_unlock.confirm();
    wait_until_open(&mut window);

    // The dialog of the system may take the window its focus. That is no return.
    window.press_lock();
    window.click("quick-unlock");
    wait_for_question(&mut window, &quick_unlock);
    window.deactivate();
    quick_unlock.refuse(QuickUnlockError::Cancelled);
    window.activate();
    window.settle();
    assert_eq!(quick_unlock.questions(), 3);

    // Locking the locked Vault says nothing about the next time.
    window.press_lock();
    window.unlock();
    lock_by_itself(&mut window);
    wait_for_question(&mut window, &quick_unlock);
}

/// The user types the password although the dialog is open.
#[gpui_kit::test]
async fn ignores_a_late_finger_after_the_password(cx: &mut TestAppContext) {
    let (dir, quick_unlock) = switched_on();
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    wait_for_question(&mut window, &quick_unlock);
    window.unlock();
    window.press_lock();
    quick_unlock.confirm();
    window.settle();
    assert!(window.is_locked());
    window.unlock();

    // Now it answers while the Vault is open.
    lock_by_itself(&mut window);
    wait_for_question(&mut window, &quick_unlock);
    window.unlock();
    quick_unlock.confirm();
    window.settle();
    assert!(!window.is_locked());
    assert_eq!(window.label("unsaved-notice"), None);

    // A question that waits for the dialog of an old one does not appear any more
    // if the password was faster again.
    lock_by_itself(&mut window);
    wait_for_question(&mut window, &quick_unlock);
    let asked = quick_unlock.questions();
    window.unlock();
    lock_by_itself(&mut window);
    window.unlock();
    quick_unlock.confirm();
    window.settle();
    assert_eq!(quick_unlock.questions(), asked);
}

/// Then the first finger after locking again does not answer an old dialog.
#[gpui_kit::test]
async fn closes_the_dialog_once_it_is_not_needed(cx: &mut TestAppContext) {
    let ways: [(&str, Act); 3] = [
        ("enter the password", |window| {
            window.unlock();
            lock_by_itself(window);
        }),
        ("choose another way", |window| {
            window.click("restore-backup");
            window.click("back-to-unlocking");
            window.click("quick-unlock");
        }),
        ("lock", |window| {
            window.press_lock();
            window.click("quick-unlock");
        }),
    ];
    for (name, act) in ways {
        let (dir, quick_unlock) = switched_on();
        quick_unlock.close_withdrawn();
        let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
        wait_for_question(&mut window, &quick_unlock);
        act(&mut window);
        window.wait_until(name, |_| quick_unlock.questions() == 2);
        wait_for_question(&mut window, &quick_unlock);
        quick_unlock.confirm();
        wait_until_open(&mut window);
        window.close();
    }
}

#[gpui_kit::test]
async fn opens_and_locks_while_the_system_does_not_answer(cx: &mut TestAppContext) {
    let (dir, quick_unlock) = switched_on();
    quick_unlock.hang(true);
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    window.unlock();
    window.press_lock();
    window.unlock();
    window.press_lock();
    assert!(!window.is_there("quick-unlock"));
    quick_unlock.hang(false);
    window.wait_until("it is offered", |window| window.is_there("quick-unlock"));
}

/// Nobody knows yet whether it is on.
#[gpui_kit::test]
async fn ends_with_the_old_password_while_the_system_does_not_answer(cx: &mut TestAppContext) {
    let (dir, quick_unlock) = switched_on();
    quick_unlock.hang(true);
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    window.unlock();
    window.vault(|vault, cx| drop(vault.change_password(password(), password(), cx)));
    window.advance_clock(Duration::ZERO);
    confirm_recovery_code(&mut window);
    assert!(!file(&dir).exists());
    quick_unlock.hang(false);
}

/// The system would end the dialog, or has done so.
#[gpui_kit::test]
async fn asks_once_after_the_computer_has_slept(cx: &mut TestAppContext) {
    let sleep = |window: &mut Window| {
        window.auto_locker(|locker, cx| locker.handle_sleep(cx));
        window.settle();
        assert!(window.is_locked());
    };
    let wait_until_closed = |window: &mut Window, quick_unlock: &TestQuickUnlock| {
        window.wait_until("the dialog is closed", |_| !quick_unlock.is_asking());
    };
    let wake = |window: &mut Window| window.auto_locker(|locker, cx| locker.handle_wake(cx));
    let (dir, quick_unlock) = switched_on();
    quick_unlock.close_withdrawn();
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    let states: [(&str, Act); 4] = [
        ("the dialog is open", |_| {}),
        ("the vault is open", |window| window.unlock()),
        ("the user has locked it", |window| {
            window.unlock();
            window.press_lock();
        }),
        ("another window is active", |window| {
            window.unlock();
            window.deactivate();
        }),
    ];
    wait_for_question(&mut window, &quick_unlock);
    for (name, prepare) in states {
        prepare(&mut window);
        let asked = quick_unlock.questions();
        sleep(&mut window);
        wait_until_closed(&mut window, &quick_unlock);
        assert_eq!(quick_unlock.questions(), asked, "{name}");
        wake(&mut window);
        if name == "another window is active" {
            window.settle();
            assert!(!quick_unlock.is_asking());
            window.activate();
        }
        wait_for_question(&mut window, &quick_unlock);
        quick_unlock.refuse(QuickUnlockError::Cancelled);
        window.settle();
        assert_eq!(quick_unlock.questions(), asked + 1, "{name}");
    }
    // The system has not told before that it goes to sleep.
    for is_locked in [false, true] {
        if !is_locked {
            window.unlock();
        }
        let asked = quick_unlock.questions();
        wake(&mut window);
        wait_for_question(&mut window, &quick_unlock);
        quick_unlock.refuse(QuickUnlockError::Cancelled);
        window.settle();
        assert_eq!(quick_unlock.questions(), asked + 1);
    }
}

/// The rest of the password must not reach the host.
#[gpui_kit::test]
async fn leaves_the_terminal_without_keyboard_if_the_finger_comes_while_typing(
    cx: &mut TestAppContext,
) {
    let (_listener, port) = silent_host();
    let host = target("typing", port);
    let (dir, quick_unlock) = switched_on();
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    wait_for_question(&mut window, &quick_unlock);
    quick_unlock.confirm();
    wait_until_open(&mut window);
    window.sessions(|sessions, window, cx| sessions.connect(&host, window, cx));
    for (typed, gets_the_keyboard) in [("", true), ("invented pass", false), ("", true)] {
        lock_by_itself(&mut window);
        wait_for_question(&mut window, &quick_unlock);
        window.input(typed);
        quick_unlock.confirm();
        wait_until_open(&mut window);
        window.settle();
        assert_eq!(window.terminal_focused(), Some(gets_the_keyboard));
    }
}

/// They have just emptied the field, or are typing again while the last password is still
/// being tried.
#[gpui_kit::test]
async fn leaves_the_terminal_without_keyboard_if_the_field_is_empty_while_typing(
    cx: &mut TestAppContext,
) {
    let (_listener, port) = silent_host();
    let host = target("typing-anew", port);
    let (dir, quick_unlock) = switched_on();
    quick_unlock.close_withdrawn();
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    window.unlock();
    window.wait_until("the dialog is closed", |_| !quick_unlock.is_asking());
    window.sessions(|sessions, window, cx| sessions.connect(&host, window, cx));
    let ways: [(&str, bool, Act); 5] = [
        ("empties the field", false, |window| {
            window.input("i");
            window.press("backspace");
        }),
        ("types while the vault is busy", false, |window| {
            window.input("not the password");
            window.update(|window, cx| window.press("enter", cx));
            go_on_until_busy(window);
            window.update(|window, cx| window.press("i", cx));
        }),
        ("has stopped typing", true, |window| {
            window.input("i");
            window.press("backspace");
            window.advance_clock(Duration::from_secs(3));
        }),
        ("has entered a wrong password", true, |window| {
            window.input("not the password");
            window.press("enter");
        }),
        ("presses the button", true, |window| {
            window.press("tab");
            window.click("quick-unlock");
        }),
    ];
    for (name, gets_the_keyboard, act) in ways {
        if name == "presses the button" {
            window.press_lock();
        } else {
            lock_by_itself(&mut window);
            wait_for_question(&mut window, &quick_unlock);
        }
        act(&mut window);
        wait_for_question(&mut window, &quick_unlock);
        quick_unlock.confirm();
        wait_until_open(&mut window);
        window.settle();
        assert_eq!(window.terminal_focused(), Some(gets_the_keyboard), "{name}");
    }
    lock_by_itself(&mut window);
    window.unlock();
    assert_eq!(window.terminal_focused(), Some(true));
}

#[gpui_kit::test]
async fn still_takes_the_finger_after_a_wrong_password(cx: &mut TestAppContext) {
    let (dir, quick_unlock) = switched_on();
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    wait_for_question(&mut window, &quick_unlock);
    window.input("not the password");
    window.press("enter");
    assert_eq!(window.problem().as_deref(), Some(WRONG_PASSWORD));
    assert_eq!(window.label("vault-progress").as_deref(), Some(CONFIRM));
    quick_unlock.confirm();
    wait_until_open(&mut window);
}

/// The finger comes while the password is being tried.
#[gpui_kit::test]
async fn opens_the_vault_once_if_both_come_together(cx: &mut TestAppContext) {
    let (dir, quick_unlock) = switched_on();
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    for typed in [PASSWORD, "not the password"] {
        // The order in which things go on is random.
        for turns in 0..10 {
            wait_for_question(&mut window, &quick_unlock);
            window.input(typed);
            window.update(|window, cx| window.press("enter", cx));
            go_on_until_busy(&mut window);
            quick_unlock.confirm();
            std::thread::sleep(Duration::from_millis(2));
            window.go_on(turns);
            window.advance_clock(Duration::ZERO);
            wait_until_open(&mut window);
            window.settle();
            assert!(!window.is_locked(), "{typed}: {turns}");
            lock_by_itself(&mut window);
        }
    }
}

/// What the user does while the dialog is open.
#[gpui_kit::test]
async fn ignores_a_late_finger_after_locking_or_starting_over(cx: &mut TestAppContext) {
    let ways: [(&str, Act); 3] = [
        ("choose another way", |window| {
            window.click("restore-backup")
        }),
        ("lock", |window| window.press_lock()),
        ("start over", |window| {
            window.click("start-over");
            window.input("delete");
            window.press("enter");
        }),
    ];
    for (name, act) in ways {
        let (dir, quick_unlock) = switched_on();
        let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
        wait_for_question(&mut window, &quick_unlock);
        act(&mut window);
        assert_eq!(window.label("vault-progress"), None, "{name}");
        quick_unlock.confirm();
        window.settle();
        assert_eq!(quick_unlock.questions(), 1, "{name}");
        window.vault(|vault, _| match vault.phase() {
            VaultPhase::Missing => assert_eq!(name, "start over"),
            VaultPhase::Locked(None) => assert_ne!(name, "start over"),
            _ => panic!("{name}: not closed"),
        });
        assert_eq!(file(&dir).exists(), name != "start over");
        window.close();
    }
}

/// Then nobody knows whose envelope it is, but an older copy of the Vault may exist.
#[gpui_kit::test]
async fn leaves_no_envelope_when_a_damaged_vault_goes(cx: &mut TestAppContext) {
    let (dir, quick_unlock) = switched_on();
    fs::write(dir.path().join("vault.cryterm"), b"damaged").unwrap();
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    window.click("start-over");
    window.input("delete");
    window.press("enter");
    window.settle();
    window.vault(|vault, _| assert!(matches!(vault.phase(), VaultPhase::Missing)));
    assert!(!file(&dir).exists());
}

/// The envelope goes first, so that it cannot outlive the Vault.
#[gpui_kit::test]
async fn is_off_and_offered_again_if_starting_over_fails(cx: &mut TestAppContext) {
    let (dir, quick_unlock) = switched_on();
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    wait_for_question(&mut window, &quick_unlock);
    let other = Vault::unlock(dir.path(), &password()).unwrap();
    window.click("start-over");
    window.input("delete");
    window.press("enter");
    let in_use = "The vault is already open in another CryTerm. Quit that one first.";
    assert_eq!(window.problem().as_deref(), Some(in_use));
    drop(other);
    quick_unlock.confirm();
    window.settle();
    assert!(window.is_locked());
    assert!(!file(&dir).exists());
    window.click("back-to-unlocking");
    assert!(!window.is_there("quick-unlock"));
    window.unlock();
    assert_eq!(
        window.label("quick-unlock-notice").as_deref(),
        Some("Quick Unlock has been switched off. You can switch it on again in the settings.")
    );
}

/// The finger has just come, and the Vault is being opened with it.
#[gpui_kit::test]
async fn stays_locked_if_the_user_locks_while_the_finger_opens_it(cx: &mut TestAppContext) {
    let (dir, quick_unlock) = switched_on();
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    wait_for_question(&mut window, &quick_unlock);
    quick_unlock.confirm();
    go_on_until_busy(&mut window);
    window.vault(|vault, cx| vault.lock(cx));
    window.settle();
    assert!(window.is_locked());
    assert_eq!(quick_unlock.questions(), 1);
    // The file is not in use any more.
    window.unlock();
}

#[gpui_kit::test]
async fn quits_without_waiting_for_the_dialog(cx: &mut TestAppContext) {
    let (dir, quick_unlock) = switched_on();
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    wait_for_question(&mut window, &quick_unlock);
    window.press_quit();
    assert!(!window.is_open());
    assert!(quick_unlock.is_asking());

    // Like quitting from the Dock.
    let (dir, quick_unlock) = switched_on();
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    wait_for_question(&mut window, &quick_unlock);
    let started = Instant::now();
    window.quit();
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(quick_unlock.is_asking());
}

#[gpui_kit::test]
async fn ends_with_the_old_password_and_is_offered_again(cx: &mut TestAppContext) {
    let (dir, quick_unlock) = switched_on();
    let old_file = fs::read(file(&dir)).unwrap();
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    wait_for_question(&mut window, &quick_unlock);
    quick_unlock.confirm();
    wait_until_open(&mut window);
    window.vault(|vault, cx| drop(vault.change_password(password(), password(), cx)));
    window.advance_clock(Duration::ZERO);
    let code = confirm_recovery_code(&mut window);
    assert!(!file(&dir).exists());
    assert!(window.is_there("quick-unlock-notice"));
    window.click("show-quick-unlock");
    assert_eq!(window.shown_area(), "Settings");
    switch_on(&mut window, PASSWORD);
    assert!(window.is_there("switch-off-quick-unlock"));
    assert!(!window.is_there("quick-unlock-notice"));

    window.press_lock();
    window.click("forgot-password");
    for typed in [&code, PASSWORD, PASSWORD] {
        window.input(typed);
        window.press("enter");
    }
    confirm_recovery_code(&mut window);
    assert!(!file(&dir).exists());
    assert!(window.is_there("quick-unlock-notice"));
    window.click("dismiss-quick-unlock-notice");
    assert!(!window.is_there("quick-unlock-notice"));
    window.press_lock();
    window.settle();
    assert!(!window.is_there("quick-unlock"));
    window.close();

    // Somebody has kept the old file.
    fs::write(file(&dir), old_file).unwrap();
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    wait_for_question(&mut window, &quick_unlock);
    quick_unlock.confirm();
    window.wait_until("it says why", |window| {
        window.is_there("quick-unlock-problem")
    });
    assert!(window.is_locked());
    assert_eq!(
        window.label("quick-unlock-problem").as_deref(),
        Some(INVALIDATED)
    );
    assert!(!file(&dir).exists());
    window.unlock();
}

#[gpui_kit::test]
async fn ends_with_a_vault_replaced_by_a_backup(cx: &mut TestAppContext) {
    let (dir, quick_unlock) = switched_on();
    let backups = tempfile::tempdir().unwrap();
    let path = backups.path().join("backup");
    let vault = Vault::unlock(dir.path(), &password()).unwrap();
    vault
        .write_backup(&path, &password(), KdfCost::MINIMUM)
        .unwrap();
    drop(vault);
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    wait_for_question(&mut window, &quick_unlock);
    let backup = Backup::open(&path, &password()).unwrap();
    window.vault(|vault, cx| drop(vault.create_from_backup(backup, password(), cx)));
    window.wait_until("the code is shown", |window| {
        window.is_there("recovery-code")
    });
    window.wait_until("the file is gone", |_| !file(&dir).exists());
    quick_unlock.confirm();
    window.settle();
    assert!(window.is_there("recovery-code"));
    window.press_lock();
    assert!(!window.is_there("quick-unlock"));
}

/// With both files, but with the sensor of another device.
#[gpui_kit::test]
async fn opens_nothing_on_another_device(cx: &mut TestAppContext) {
    let (dir, _) = switched_on();
    let other_device = TestQuickUnlock::default();
    let mut window = Window::start_with_quick_unlock(dir.path(), &other_device, cx).await;
    window.wait_until("it says why", |window| {
        window.is_there("quick-unlock-problem")
    });
    assert_eq!(
        window.label("quick-unlock-problem").as_deref(),
        Some(INVALIDATED)
    );
    window.unlock();
}

#[gpui_kit::test]
async fn explains_why_the_system_has_not_opened_it(cx: &mut TestAppContext) {
    let (dir, quick_unlock) = switched_on();
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    let failed = QuickUnlockError::Failed("test".into());
    let explained = |window: &mut Window, problem: &str| {
        window.wait_until("it explains", |window| {
            window.label("quick-unlock-problem").as_deref() == Some(problem)
        });
        assert!(window.is_locked());
    };
    for (error, problem) in [
        (QuickUnlockError::Unavailable, UNAVAILABLE),
        (failed, FAILED),
    ] {
        wait_for_question(&mut window, &quick_unlock);
        quick_unlock.refuse(error);
        explained(&mut window, problem);
        assert!(file(&dir).exists());
        window.click("quick-unlock");
        assert_eq!(window.label("quick-unlock-problem"), None);
    }
    wait_for_question(&mut window, &quick_unlock);
    quick_unlock.refuse(QuickUnlockError::Invalidated);
    explained(&mut window, INVALIDATED);
    assert!(!file(&dir).exists());
    assert!(!window.is_there("quick-unlock"));
    window.unlock();
    window.click_area("Settings");
    switch_on(&mut window, PASSWORD);
    assert!(file(&dir).exists());
}

#[gpui_kit::test]
async fn ignores_a_file_that_is_not_its_own(cx: &mut TestAppContext) {
    let (other_dir, quick_unlock) = switched_on();
    let foreign = fs::read(file(&other_dir)).unwrap();
    let too_long = vec![b'0'; 1024 * 1024];
    let files = [&foreign[..], b"", b"damaged", &too_long];
    let dir = data_dir_with_vault();
    for content in files.map(Some).into_iter().chain([None]) {
        match content {
            Some(content) => fs::write(file(&dir), content).unwrap(),
            None => {
                fs::remove_file(file(&dir)).unwrap();
                fs::create_dir(file(&dir)).unwrap();
            }
        }
        let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
        window.settle();
        assert!(!window.is_there("quick-unlock"));
        assert_eq!(quick_unlock.questions(), 0);
        window.unlock();
        window.click_area("Settings");
        assert!(can_be_switched_on(&mut window));
        window.close();
        assert!(file(&dir).exists());
    }
}

/// The user has chosen "Only when I lock it" as well.
#[gpui_kit::test]
async fn comes_after_the_key_in_the_credential_store(cx: &mut TestAppContext) {
    let (dir, quick_unlock) = switched_on();
    let store = TestKeyStore::default();
    let mut vault = Vault::unlock(dir.path(), &password()).unwrap();
    vault
        .change(|contents| contents.settings.auto_lock = AutoLock::Never)
        .unwrap();
    store.put(vault.id(), vault.key());
    drop(vault);
    let use_store = |cx: &mut TestAppContext| {
        cx.update(|cx| cx.set_global(StoredKeys::new(Box::new(store.clone()))));
    };

    use_store(cx);
    store.hang(true);
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    window.settle();
    assert_eq!(quick_unlock.questions(), 0);
    store.hang(false);
    wait_until_open(&mut window);
    assert_eq!(quick_unlock.questions(), 0);

    // Locking by hand takes the key out of the store, but Quick Unlock stays and
    // brings it back.
    window.press_lock();
    window.wait_until("the key is gone", |_| store.is_empty());
    window.close();
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    wait_for_question(&mut window, &quick_unlock);
    quick_unlock.confirm();
    wait_until_open(&mut window);
    window.wait_until("the key is there again", |_| !store.is_empty());
    window.close();

    store.refuse(&[Access::Load]);
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    wait_for_question(&mut window, &quick_unlock);
    window.unlock();
    window.close();

    // The store does not answer for so long that Quick Unlock gets its turn. Its
    // key comes too late then.
    store.refuse(&[]);
    store.hang(true);
    quick_unlock.confirm();
    let mut window = Window::start_with_quick_unlock(dir.path(), &quick_unlock, cx).await;
    window.advance_clock(Duration::from_secs(29));
    window.settle();
    assert!(!quick_unlock.is_asking());
    window.advance_clock(Duration::from_secs(1));
    wait_for_question(&mut window, &quick_unlock);
    store.hang(false);
    window.settle();
    assert!(window.is_locked());
    quick_unlock.confirm();
    wait_until_open(&mut window);
}
