//! Changing and resetting the Master Password, and starting over without it.
//! `just test-e2e` runs the test that needs the test host.

mod support;

use std::{fs, path::Path, time::Duration};

use cryterm_ssh::EndReason;
use cryterm_vault::{AutoLock, Password, RecoveryCode, Vault, VaultError};
use gpui_kit::TestAppContext;
use support::{
    network::silent_host,
    session::{PASSWORD, Window, confirm_recovery_code, data_dir_with_hosts, data_dir_with_vault},
    target,
    test_host::TestHost,
};

const NEW_PASSWORD: &str = "another invented password";
const WRONG_PASSWORD: &str = "This is not the master password.";

async fn start<'a>(dir: &Path, cx: &'a mut TestAppContext) -> Window<'a> {
    Window::start(dir, cx).await
}

/// Types into the fields of a form one after the other and submits it.
fn fill_in(window: &mut Window, fields: &[&str]) {
    for field in fields {
        window.press(if cfg!(target_os = "macos") {
            "cmd-a"
        } else {
            "ctrl-a"
        });
        window.input(field);
        window.press("enter");
    }
}

fn opens(dir: &Path, password: &str) -> bool {
    match Vault::unlock(dir, &Password::new(password).unwrap()) {
        Ok(_) => true,
        Err(VaultError::WrongSecret) => false,
        Err(error) => panic!("{error}"),
    }
}

fn accepts_code(dir: &Path, code: &str) -> bool {
    // On a copy, because the right code changes the Vault.
    let copy = tempfile::tempdir().unwrap();
    let file = "vault.cryterm";
    fs::copy(dir.join(file), copy.path().join(file)).unwrap();
    let password = Password::new(NEW_PASSWORD).unwrap();
    let code = RecoveryCode::parse(code).unwrap();
    match Vault::reset_password(copy.path(), &code, &password) {
        Ok(_) => true,
        Err(VaultError::WrongSecret) => false,
        Err(error) => panic!("{error}"),
    }
}

/// Changes the password in the settings by keyboard and returns the new code.
fn change_password(window: &mut Window, current: &str, new: &str) -> String {
    window.click_area("Settings");
    window.click("password-proof");
    fill_in(window, &[current, new, new]);
    confirm_recovery_code(window)
}

#[gpui_kit::test]
async fn changes_the_master_password_in_the_settings(cx: &mut TestAppContext) {
    let dir = data_dir_with_vault();
    let mut window = start(dir.path(), cx).await;
    window.unlock();
    window.click_area("Settings");
    window.click("password-proof");
    for (fields, problem) in [
        (
            ["not the password", NEW_PASSWORD, NEW_PASSWORD],
            WRONG_PASSWORD,
        ),
        (["short", NEW_PASSWORD, NEW_PASSWORD], WRONG_PASSWORD),
        (
            [PASSWORD, "too short", "too short"],
            "The master password needs at least 12 characters.",
        ),
        (
            [PASSWORD, NEW_PASSWORD, "not the same one"],
            "The two passwords are not the same.",
        ),
    ] {
        window.click("password-proof");
        fill_in(&mut window, &fields);
        assert_eq!(window.problem().as_deref(), Some(problem));
    }

    window.click("password-proof");
    fill_in(&mut window, &[PASSWORD, NEW_PASSWORD, NEW_PASSWORD]);
    // Nothing leads past it.
    window.toggle_palette();
    let code = confirm_recovery_code(&mut window);
    assert_eq!(window.shown_area(), "Settings");
    assert_eq!(window.problem(), None);
    window.press_lock();
    window.input(PASSWORD);
    window.press("enter");
    assert_eq!(window.problem().as_deref(), Some(WRONG_PASSWORD));
    window.input(NEW_PASSWORD);
    window.press("enter");
    assert!(!window.is_locked());
    window.press_lock();
    assert!(accepts_code(dir.path(), &code));
}

#[gpui_kit::test]
async fn resets_a_forgotten_password_with_the_recovery_code(cx: &mut TestAppContext) {
    let dir = data_dir_with_vault();
    let mut window = start(dir.path(), cx).await;
    window.unlock();
    let old_code = change_password(&mut window, PASSWORD, PASSWORD);
    window.press_lock();

    window.click("forgot-password");
    assert_eq!(window.form_title(), "Reset your master password");
    let wrong_code = "0000 ".repeat(8);
    for (code, problem) in [
        ("0000-0000", "This is not a complete recovery code."),
        (&wrong_code, "This is not the recovery code of this vault."),
    ] {
        window.click("password-proof");
        fill_in(&mut window, &[code, NEW_PASSWORD, NEW_PASSWORD]);
        assert_eq!(window.problem().as_deref(), Some(problem));
        window.assert_only_the_lock_screen_is_there();
    }
    // Nobody can read them there after the attempt.
    window.click("set-new-password");
    let incomplete = "This is not a complete recovery code.";
    assert_eq!(window.problem().as_deref(), Some(incomplete));
    // The code alone is not enough either.
    fill_in(&mut window, &[&old_code, "", ""]);
    let too_short = "The master password needs at least 12 characters.";
    assert_eq!(window.problem().as_deref(), Some(too_short));
    window.assert_only_the_lock_screen_is_there();

    window.click("password-proof");
    let typed = old_code.to_lowercase().replace(' ', "-");
    fill_in(&mut window, &[&typed, NEW_PASSWORD, NEW_PASSWORD]);
    let new_code = confirm_recovery_code(&mut window);
    assert_eq!(window.shown_tab(), "Vault");
    window.press_lock();
    assert!(opens(dir.path(), NEW_PASSWORD));
    assert!(!opens(dir.path(), PASSWORD));
    assert!(accepts_code(dir.path(), &new_code));
    assert!(!accepts_code(dir.path(), &old_code));
}

#[gpui_kit::test]
async fn goes_back_to_unlocking(cx: &mut TestAppContext) {
    let dir = data_dir_with_vault();
    let mut window = start(dir.path(), cx).await;
    for form in ["forgot-password", "start-over"] {
        window.focus(form);
        window.press("enter");
        assert_ne!(window.form_title(), "CryTerm is locked");
        window.focus("back-to-unlocking");
        window.press("enter");
        assert_eq!(window.form_title(), "CryTerm is locked");
    }
    // The field keeps the keyboard.
    window.click("vault-form-title");
    window.unlock();
}

/// It comes back after every unlocking until it is confirmed, and only then.
#[gpui_kit::test]
async fn hides_an_unconfirmed_recovery_code_while_it_is_locked(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let host = target("code-and-lock", port);
    let mut window = Window::open_with(vec![host.clone()], cx).await;
    window.sessions(|sessions, window, cx| sessions.connect(&host, window, cx));
    window.look_at_shown();
    window.click_tab(0);
    window.click_area("Settings");
    window.click("password-proof");
    fill_in(&mut window, &[PASSWORD, PASSWORD, PASSWORD]);
    let code = window.label("recovery-code").unwrap();
    window.click("copy-recovery-code");
    for _ in 0..2 {
        window.press_lock();
        assert!(window.is_locked());
        window.assert_only_the_lock_screen_is_there();
        assert_eq!(window.clipboard.text(), None);
        window.wait_for_end(EndReason::ClosedByUser);
        window.input(PASSWORD);
        window.press("enter");
        assert_eq!(window.label("recovery-code").as_ref(), Some(&code));
    }
    assert_eq!(confirm_recovery_code(&mut window), code);
    assert_eq!(window.shown_area(), "Settings");
    window.press_lock();
    window.unlock();
    assert_eq!(window.shown_area(), "Settings");
}

/// The Vault may lock before the new password is written.
#[gpui_kit::test]
async fn shows_the_new_recovery_code_after_unlocking_if_it_has_locked_meanwhile(
    cx: &mut TestAppContext,
) {
    let dir = data_dir_with_vault();
    let mut window = start(dir.path(), cx).await;
    window.unlock();
    window.vault(|vault, cx| {
        let [current, new] = [PASSWORD, NEW_PASSWORD].map(|text| Password::new(text).unwrap());
        drop(vault.change_password(current, new, cx));
        vault.lock(cx);
    });
    window.advance_clock(Duration::ZERO);
    window.assert_only_the_lock_screen_is_there();
    window.input(NEW_PASSWORD);
    window.press("enter");
    let code = confirm_recovery_code(&mut window);
    assert_eq!(window.shown_tab(), "Vault");
    assert!(accepts_code(dir.path(), &code));
}

#[gpui_kit::test]
async fn drops_an_unconfirmed_recovery_code_with_its_vault(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click_area("Settings");
    window.click("password-proof");
    fill_in(&mut window, &[PASSWORD, PASSWORD, PASSWORD]);
    window.press_lock();
    window.click("start-over");
    fill_in(&mut window, &["delete"]);
    assert_eq!(window.form_title(), "Create your vault");
    window.press_quit();
    assert!(!window.is_open());
}

/// Otherwise the user would try the new password in vain.
#[gpui_kit::test]
async fn tells_on_the_lock_screen_that_the_password_has_not_changed(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.vault(|vault, cx| {
        let [current, new] =
            ["not the password", NEW_PASSWORD].map(|text| Password::new(text).unwrap());
        drop(vault.change_password(current, new, cx));
        vault.lock(cx);
    });
    window.advance_clock(Duration::ZERO);
    assert!(window.is_locked());
    let notice = "The master password has not changed. The current one was not right.";
    assert_eq!(window.label("unsaved-notice").as_deref(), Some(notice));
    // It is about a Vault that is gone then.
    window.click("start-over");
    fill_in(&mut window, &["delete"]);
    assert_eq!(window.form_title(), "Create your vault");
    assert!(!window.is_there("unsaved-notice"));
}

/// The password may be written already, and only its code is missing.
#[gpui_kit::test]
async fn waits_for_a_new_password_before_it_asks_about_quitting(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    let change = |window: &mut Window, current: &str| {
        window.vault(|vault, cx| {
            let [current, new] = [current, PASSWORD].map(|text| Password::new(text).unwrap());
            drop(vault.change_password(current, new, cx));
        });
    };
    change(&mut window, PASSWORD);
    window.press_quit();
    assert_eq!(window.dialogs(), ["Quit CryTerm?"]);
    window.press("escape");
    // It also asks while the code waits behind the lock screen.
    window.press_lock();
    window.press_close_button();
    assert_eq!(window.dialogs(), ["Quit CryTerm?"]);
    window.press("escape");
    window.input(PASSWORD);
    window.press("enter");
    confirm_recovery_code(&mut window);

    change(&mut window, "not the password");
    window.press_quit();
    assert!(!window.is_open());
}

#[gpui_kit::test]
async fn forgets_what_was_typed_into_the_settings_when_it_locks(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click_area("Settings");
    window.click("password-proof");
    fill_in(&mut window, &[PASSWORD, NEW_PASSWORD]);
    window.input(NEW_PASSWORD);
    window.press_lock();
    window.unlock();
    window.click("set-new-password");
    assert_eq!(window.problem().as_deref(), Some(WRONG_PASSWORD));
    window.click("password-proof");
    fill_in(&mut window, &[PASSWORD]);
    window.click("set-new-password");
    let too_short = "The master password needs at least 12 characters.";
    assert_eq!(window.problem().as_deref(), Some(too_short));
    window.click("password-proof");
    fill_in(&mut window, &[PASSWORD, NEW_PASSWORD]);
    window.click("set-new-password");
    let different = "The two passwords are not the same.";
    assert_eq!(window.problem().as_deref(), Some(different));
}

#[gpui_kit::test]
async fn copies_the_recovery_code(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click_area("Settings");
    window.click("password-proof");
    fill_in(&mut window, &[PASSWORD, NEW_PASSWORD, NEW_PASSWORD]);
    window.focus("copy-recovery-code");
    window.press("enter");
    assert_eq!(window.clipboard.text(), window.label("recovery-code"));
    window.advance_clock(Duration::from_secs(30));
    assert_eq!(window.clipboard.text(), None);
}

/// The code would be lost.
#[gpui_kit::test]
async fn asks_before_quitting_while_it_shows_a_recovery_code(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click_area("Settings");
    window.click("password-proof");
    fill_in(&mut window, &[PASSWORD, NEW_PASSWORD, NEW_PASSWORD]);
    window.press_quit();
    assert_eq!(window.dialogs(), ["Quit CryTerm?"]);
    window.press("escape");
    assert!(window.dialogs().is_empty());
    window.press_close_button();
    assert_eq!(window.dialogs(), ["Quit CryTerm?"]);
    window.click("keep-sessions");
    confirm_recovery_code(&mut window);
    window.press_quit();
    assert!(!window.is_open());
}

#[gpui_kit::test]
async fn starts_over_only_after_it_was_confirmed(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let host = target("start-over", port);
    let changes: [fn(&mut Vec<u8>); 3] = [
        |_| {},
        |damaged| damaged.truncate(100),
        // The version of the format.
        |newer| newer[7] = 4,
    ];
    for change in changes {
        let dir = data_dir_with_hosts(vec![host.clone()]);
        let path = dir.path().join("vault.cryterm");
        let mut window = Window::start(dir.path(), cx).await;
        window.unlock();
        window.sessions(|sessions, window, cx| sessions.connect(&host, window, cx));
        window.press_lock();
        let mut file = fs::read(&path).unwrap();
        change(&mut file);
        fs::write(&path, file).unwrap();
        window.click("start-over");
        assert_eq!(window.form_title(), "Start over");
        for typed in ["", "delet", "deleted"] {
            fill_in(&mut window, &[typed]);
            window.update(|window, _| {
                use gpui_kit::test::TestWindowExt;
                assert_eq!(window.find("delete-vault").disabled(), Some(true));
            });
            assert!(path.exists());
        }
        fill_in(&mut window, &["delete"]);
        assert!(!path.exists());
        assert_eq!(window.form_title(), "Create your vault");
        window.sessions(|sessions, _, _| assert!(sessions.tabs().is_empty()));
        window.close();
        cx.update(|cx| cx.clear_key_bindings());
    }
}

/// Somebody at the unattended computer has put a Vault with their own password there.
#[gpui_kit::test]
async fn shows_no_session_to_who_opens_another_vault(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let host = target("swapped", port);
    let dir = data_dir_with_hosts(vec![host.clone()]);
    let mut window = start(dir.path(), cx).await;
    window.sessions(|sessions, window, cx| sessions.connect(&host, window, cx));
    window.press_lock();
    window.unlock();
    window.sessions(|sessions, _, _| assert_eq!(sessions.tabs().len(), 1));
    window.press_lock();
    let other = data_dir_with_vault();
    fs::copy(
        other.path().join("vault.cryterm"),
        dir.path().join("vault.cryterm"),
    )
    .unwrap();
    window.unlock();
    window.sessions(|sessions, _, _| assert!(sessions.tabs().is_empty()));
}

#[gpui_kit::test]
async fn keeps_the_vault_if_it_cannot_start_over(cx: &mut TestAppContext) {
    let dir = data_dir_with_vault();
    let mut window = start(dir.path(), cx).await;
    let other = Vault::unlock(dir.path(), &Password::new(PASSWORD).unwrap()).unwrap();
    window.click("start-over");
    fill_in(&mut window, &["delete"]);
    let in_use = "The vault is already open in another CryTerm. Quit that one first.";
    assert_eq!(window.problem().as_deref(), Some(in_use));
    drop(other);
    window.click("back-to-unlocking");
    window.unlock();
}

/// Quick Unlock asks for the Master Password when this is too long ago.
#[gpui_kit::test]
async fn notes_when_the_master_password_was_entered(cx: &mut TestAppContext) {
    let dir = data_dir_with_vault();
    let long_ago = std::time::SystemTime::UNIX_EPOCH;
    let make_old = |window: &mut Window| {
        window.vault(|vault, cx| {
            vault
                .change(
                    move |contents| contents.settings.password_entered_at = long_ago,
                    cx,
                )
                .detach();
        });
        window.advance_clock(Duration::ZERO);
    };
    let entered_at = |window: &mut Window| {
        window.vault(|vault, _| vault.contents().unwrap().settings.password_entered_at)
    };
    let mut window = start(dir.path(), cx).await;
    window.unlock();
    make_old(&mut window);
    assert_eq!(entered_at(&mut window), long_ago);
    window.press_lock();
    window.unlock();
    assert_ne!(entered_at(&mut window), long_ago);

    make_old(&mut window);
    let code = change_password(&mut window, PASSWORD, PASSWORD);
    assert_ne!(entered_at(&mut window), long_ago);

    make_old(&mut window);
    window.press_lock();
    window.click("forgot-password");
    fill_in(&mut window, &[&code, PASSWORD, PASSWORD]);
    confirm_recovery_code(&mut window);
    assert_ne!(entered_at(&mut window), long_ago);
}

#[cfg(unix)]
#[gpui_kit::test]
async fn needs_no_write_to_unlock(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let dir = data_dir_with_vault();
    let mut window = start(dir.path(), cx).await;
    window.unlock();
    window.press_lock();
    let set_mode = |mode| {
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(mode)).unwrap();
    };
    set_mode(0o500);
    window.unlock();
    // Changing the password does, and says so.
    window.click_area("Settings");
    window.click("password-proof");
    fill_in(&mut window, &[PASSWORD, NEW_PASSWORD, NEW_PASSWORD]);
    let not_written = "The vault cannot be written: permission denied.";
    assert_eq!(window.problem().as_deref(), Some(not_written));
    let settings = window.vault(|vault, _| vault.contents().unwrap().settings.clone());
    assert_eq!(settings.auto_lock, AutoLock::AfterMinutes(10));
    set_mode(0o700);
    window.press_lock();
    window.unlock();
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn ends_connected_sessions_when_it_starts_over(cx: &mut TestAppContext) {
    let host = TestHost::exclusive();
    let before = host.log().len();
    let mut window = Window::connected(&host, cx).await;
    window.session = None;
    window.press_lock();
    window.click("start-over");
    fill_in(&mut window, &["delete"]);
    assert_eq!(window.form_title(), "Create your vault");
    host.wait_for_log(before, "Received disconnect from", 1);
}
