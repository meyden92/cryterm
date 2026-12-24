//! Making Backups, and restoring them in the settings, the setup and on the lock
//! screen. `just test-e2e` runs the test that needs the test host.
//!
//! Making a Backup takes the time of a real key derivation, and so does every
//! Vault that comes from one. The tests wait for it, however long it takes.

mod support;

use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use cryterm_app::{SessionState, host_element_id};
use cryterm_ssh::EndReason;
use cryterm_vault::{Backup, Contents, HostId, KdfCost, Password, Vault, VaultError};
use gpui_kit::{TestAppContext, test::TestWindowExt};
use support::{
    forwards::{self, RUNNING, answers, forward, free_port, local, toggle, wait_for},
    key_file,
    login_host::LoginHost,
    session::{PASSWORD, Window, confirm_recovery_code, data_dir_with_hosts},
    test_host::TestHost,
    vault_host::{VaultHost, VaultKey},
};

const BACKUP_PASSWORD: &str = "invented password of a backup";

/// Every test uses a name of its own.
fn key(test: &str) -> VaultKey {
    VaultKey::generate(&format!("backup-{test}"))
}

/// A Host that nobody connects to.
fn host(name: &str, key: &VaultKey) -> VaultHost {
    VaultHost::new("192.0.2.10", 22, "alice", key.clone()).named(name)
}

fn open(path: &Path, password: &str) -> Result<Backup, VaultError> {
    Backup::open(path, &Password::new(password).unwrap())
}

/// Writes a Backup of a Vault with these Hosts and their keys.
fn backup_of(hosts: Vec<VaultHost>, path: &Path) {
    let dir = data_dir_with_hosts(hosts);
    let vault = Vault::unlock(dir.path(), &Password::new(PASSWORD).unwrap()).unwrap();
    let password = Password::new(BACKUP_PASSWORD).unwrap();
    vault
        .write_backup(path, &password, KdfCost::MINIMUM)
        .unwrap();
}

/// The names of all Hosts and keys in the open Vault.
fn names(window: &mut Window) -> (Vec<String>, Vec<String>) {
    window.vault(|vault, _| {
        let contents = vault.contents().expect("the vault is open");
        let hosts = contents.hosts.iter().map(|host| host.name.clone());
        let keys = contents.keys.iter().map(|key| key.name.clone());
        (hosts.collect(), keys.collect())
    })
}

fn names_of(hosts: &[&str], keys: &[&str]) -> (Vec<String>, Vec<String>) {
    let owned = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
    (owned(hosts), owned(keys))
}

fn click_host(window: &mut Window, id: HostId) {
    window.click_area("Hosts");
    window.update(|window, cx| window.click(host_element_id(id), cx));
    window.draw();
}

/// Fills in the open form. The keyboard is in the field for the password then.
fn open_backup(window: &mut Window, path: &Path, password: &str) {
    press_button(window, "choose-backup");
    window.choose_file(Some(path.to_owned()));
    window.input(password);
    window.press("enter");
}

fn files_in(dir: &Path) -> Vec<String> {
    let files = fs::read_dir(dir).unwrap();
    let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<_> = names.collect();
    names.sort();
    names
}

/// Presses a button with the keyboard alone.
fn press_button(window: &mut Window, id: &'static str) {
    window.focus(id);
    window.press("enter");
}

/// Goes as far as the dialog of the system that asks where to.
fn begin_backup(window: &mut Window) {
    press_button(window, "create-backup");
    window.input(BACKUP_PASSWORD);
    window.press("tab");
    window.input(BACKUP_PASSWORD);
    window.press("enter");
    assert_eq!(window.form_dialog(), None);
}

fn make_backup(window: &mut Window, path: PathBuf) {
    begin_backup(window);
    window.choose_new_file(Some(path));
}

/// What the settings say about the last Backup.
fn note(window: &mut Window) -> Option<String> {
    window.label("backup-note")
}

#[gpui_kit::test]
async fn makes_a_backup_that_only_its_own_password_opens(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my.cryterm-backup");
    let mut window = Window::open_with(vec![host("atlas", &key("make"))], cx).await;
    window.click_area("Settings");
    press_button(&mut window, "create-backup");
    assert_eq!(window.form_dialog().as_deref(), Some("Create a backup"));
    window.input("too short");
    window.press("tab");
    window.input("too short");
    window.press("enter");
    let too_short = "The backup password needs at least 12 characters.";
    assert_eq!(window.problem().as_deref(), Some(too_short));
    window.press("shift-tab");
    window.input(" but no longer");
    window.press("enter");
    let different = "The two passwords are not the same.";
    assert_eq!(window.problem().as_deref(), Some(different));
    assert!(!window.asks_for_new_file());
    window.press("escape");
    assert_eq!(window.form_dialog(), None);

    begin_backup(&mut window);
    window.choose_new_file(None);
    assert_eq!((note(&mut window), files_in(dir.path())), (None, vec![]));

    make_backup(&mut window, path.clone());
    let saved = "The backup was saved as “my.cryterm-backup” and checked.";
    assert_eq!(note(&mut window).as_deref(), Some(saved));
    assert_eq!(files_in(dir.path()), ["my.cryterm-backup"]);
    let backup = open(&path, BACKUP_PASSWORD).unwrap();
    assert_eq!((backup.hosts(), backup.keys()), (1, 1));
    assert_eq!(open(&path, PASSWORD).unwrap_err(), VaultError::WrongSecret);
}

const REPLACE_ALL: &str = "Replace everything in the vault?";

/// Goes as far as the question whether to replace everything.
fn begin_restoring(window: &mut Window, path: &Path) {
    press_button(window, "restore-backup");
    assert_eq!(window.form_dialog().as_deref(), Some("Restore a backup"));
    open_backup(window, path, BACKUP_PASSWORD);
    assert_eq!(window.form_dialog(), None);
    assert_eq!(window.dialogs(), [REPLACE_ALL]);
}

#[gpui_kit::test]
async fn replaces_everything_in_the_vault_after_asking(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my.cryterm-backup");
    let (old_key, new_key) = (key("old").named("old"), key("new").named("new"));
    let (kept, lost) = (host("kept", &old_key), host("lost", &old_key));
    let mut restored = kept.clone().with_key(new_key.clone());
    restored.name = "as in the backup".to_owned();
    backup_of(vec![restored, host("new", &new_key)], &path);

    let mut window = Window::open_with(vec![kept.clone(), lost.clone()], cx).await;
    click_host(&mut window, lost.id);
    let before = names_of(&["kept", "lost"], &["old"]);
    window.click_area("Settings");
    for answer in ["enter", "escape"] {
        begin_restoring(&mut window, &path);
        // The keyboard starts at the button that changes nothing.
        window.press(answer);
        assert_eq!(window.dialogs(), [""; 0]);
        assert_eq!(names(&mut window), before);
    }
    begin_restoring(&mut window, &path);
    press_button(&mut window, "answer-yes");
    let done = "The backup was restored. It has replaced everything that was in the vault.";
    assert_eq!(note(&mut window).as_deref(), Some(done));
    let after = names_of(&["as in the backup", "new"], &["new"]);
    assert_eq!(names(&mut window), after);

    // Nothing of it stays selected.
    window.click_area("Hosts");
    assert!(!window.is_there("connect"));
    // Its master password has not changed.
    window.press_lock();
    window.unlock();
    assert_eq!(names(&mut window), after);
}

/// Restores this Backup in the settings, without looking at the result.
fn restore(window: &mut Window, path: &Path) {
    window.click_area("Settings");
    begin_restoring(window, path);
    press_button(window, "answer-yes");
}

const UNSAVED: &str = "What you have typed about the host is not saved.";

/// A form belongs to what has been in the vault before.
#[gpui_kit::test]
async fn names_unsaved_input_before_it_closes_the_form(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my.cryterm-backup");
    let kept = host("kept", &key("form"));
    backup_of(vec![kept.clone()], &path);
    let mut window = Window::open_with(vec![kept.clone()], cx).await;
    window.connect_screen_reader();
    let forms: [&dyn Fn(&mut Window); 2] = [
        &|window| {
            click_host(window, kept.id);
            window.click("edit-host");
        },
        &|window| {
            window.click_area("Hosts");
            window.click("new-host");
        },
    ];
    for open_form in forms {
        for has_changes in [false, true] {
            open_form(&mut window);
            if has_changes {
                window.input("changed");
            }
            window.click_area("Settings");
            begin_restoring(&mut window, &path);
            assert_eq!(window.accessibility_tree().contains(UNSAVED), has_changes);
            window.press("escape");
            window.click_area("Hosts");
            assert!(window.is_there("save-host"));
            restore(&mut window, &path);
            window.click_area("Hosts");
            assert!(!window.is_there("save-host"));
            assert_eq!(names(&mut window).0, ["kept"]);
        }
    }
}

/// The import belongs to what has been in the vault before as well.
#[gpui_kit::test]
async fn names_an_unfinished_import_before_it_ends_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my.cryterm-backup");
    let kept = host("kept", &key("import"));
    backup_of(vec![kept.clone()], &path);
    let mut window = Window::open_with(vec![kept], cx).await;
    window.connect_screen_reader();
    fs::write(window.ssh_dir.path().join("config"), "Host atlas\n").unwrap();
    for has_changes in [false, true] {
        window.click_area("Hosts");
        window.click("import-hosts");
        if has_changes {
            window.focus("import-group");
            window.input("Homelab");
        }
        window.click_area("Settings");
        begin_restoring(&mut window, &path);
        let tree = window.accessibility_tree();
        let unfinished = "The import of hosts is not finished.";
        assert_eq!(tree.contains(unfinished), has_changes);
        press_button(&mut window, "answer-yes");
        window.click_area("Hosts");
        assert!(!window.is_there("import-heading"));
        assert_eq!(names(&mut window).0, ["kept"]);
    }
}

/// It still reads a key when the user goes on to the settings.
#[gpui_kit::test]
async fn keeps_a_running_import_out_of_the_restored_vault(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my.cryterm-backup");
    let kept = host("kept", &key("running-import"));
    backup_of(vec![kept.clone()], &path);
    let mut window = Window::open_with(vec![kept], cx).await;
    let key_path = key_file(&window.ssh_dir, "imported", "ed25519", "");
    let config = format!("Host atlas\n  IdentityFile {}\n", key_path.display());
    fs::write(window.ssh_dir.path().join("config"), config).unwrap();
    window.click_area("Hosts");
    window.click("import-hosts");
    window.click_and_go_on("start-import");
    window.click_area_and_go_on("Settings");
    window.focus("restore-backup");
    window.update(|window, cx| window.press("enter", cx));
    assert_eq!(window.form_dialog().as_deref(), Some("Restore a backup"));
    open_backup(&mut window, &path, BACKUP_PASSWORD);
    assert_eq!(window.dialogs(), [REPLACE_ALL]);
    press_button(&mut window, "answer-yes");
    let done = "The backup was restored. It has replaced everything that was in the vault.";
    window.wait_until("the backup is restored", |window| {
        window.label("backup-note").as_deref() == Some(done)
    });
    assert_eq!(names(&mut window).0, ["kept"]);
}

#[gpui_kit::test]
async fn says_nothing_about_a_deleted_host_once_it_is_gone(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my.cryterm-backup");
    backup_of(Vec::new(), &path);
    let lost = host("lost", &key("deleted"));
    let mut window = Window::open_with(vec![lost.clone()], cx).await;
    click_host(&mut window, lost.id);
    window.click("delete-host");
    let notice = "Moved to trash: “lost”";
    assert_eq!(window.label("deleted-notice").as_deref(), Some(notice));
    restore(&mut window, &path);
    window.click_area("Hosts");
    assert_eq!(window.label("deleted-notice"), None);
}

const NEW_PASSWORD: &str = "invented password on the new device";
const VAULT_FILE: &str = "vault.cryterm";

/// Types the new Master Password twice and submits it.
fn choose_master_password(window: &mut Window) {
    window.input(NEW_PASSWORD);
    window.press("enter");
    window.input(NEW_PASSWORD);
    window.press("enter");
}

#[gpui_kit::test]
async fn brings_a_backup_onto_a_new_device(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my.cryterm-backup");
    let key = key("setup").named("laptop");
    backup_of(vec![host("atlas", &key), host("harbor", &key)], &path);
    let data_dir = dir.path().join("CryTerm");
    let mut window = Window::start(&data_dir, cx).await;
    press_button(&mut window, "restore-backup");
    assert_eq!(window.form_title(), "Restore a backup");
    window.click("back-to-setup");
    assert_eq!(window.form_title(), "Create your vault");
    press_button(&mut window, "restore-backup");

    window.focus("choose-backup");
    window.press("tab");
    window.input(BACKUP_PASSWORD);
    window.press("enter");
    let no_file = "Choose the file with the backup first.";
    assert_eq!(window.problem().as_deref(), Some(no_file));
    for wrong in [PASSWORD, "short"] {
        open_backup(&mut window, &path, wrong);
        let wrong = "This is not the password of this backup.";
        assert_eq!(window.problem().as_deref(), Some(wrong));
    }
    open_backup(&mut window, &path, BACKUP_PASSWORD);
    assert_eq!(window.form_title(), "Choose a new master password");
    let found = window.label("backup-description").unwrap();
    assert!(found.ends_with(" UTC has 2 hosts and 1 key."), "{found}");
    assert!(!data_dir.exists());

    choose_master_password(&mut window);
    let code = confirm_recovery_code(&mut window);
    assert_eq!(code.split(' ').count(), 8);
    let expected = names_of(&["atlas", "harbor"], &["laptop"]);
    assert_eq!(names(&mut window), expected);
    window.close();
    cx.update(|cx| cx.clear_key_bindings());
    let mut window = Window::start(&data_dir, cx).await;
    window.input(NEW_PASSWORD);
    window.press("enter");
    assert_eq!(names(&mut window), expected);
}

/// The way of a user whose old device is gone.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn connects_to_a_host_from_a_backup_on_a_new_device(cx: &mut TestAppContext) {
    let test_host = TestHost::shared();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my.cryterm-backup");
    let atlas = test_host.named("atlas");
    let mut old = Window::open_with(vec![atlas.clone()], cx).await;
    old.click_area("Settings");
    make_backup(&mut old, path.clone());
    old.close();
    cx.update(|cx| cx.clear_key_bindings());

    let mut window = Window::start(&dir.path().join("CryTerm"), cx).await;
    window.click("restore-backup");
    open_backup(&mut window, &path, BACKUP_PASSWORD);
    choose_master_password(&mut window);
    confirm_recovery_code(&mut window);
    click_host(&mut window, atlas.id);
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
}

const REPLACE_VAULT: &str = "Replace the vault on this device?";

#[gpui_kit::test]
async fn replaces_the_vault_from_the_lock_screen(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my.cryterm-backup");
    let key = key("replace").named("laptop");
    backup_of(vec![host("atlas", &key)], &path);
    let old = host("old", &key);
    let damaged = "The vault file is damaged and cannot be opened. CryTerm leaves it as it is. \
                   Restore a backup to get your hosts and keys back.";
    for is_damaged in [false, true] {
        let data_dir = data_dir_with_hosts(vec![old.clone()]);
        let file = data_dir.path().join(VAULT_FILE);
        let mut window = Window::start(data_dir.path(), cx).await;
        window.unlock();
        window.press_lock();
        if is_damaged {
            let intact = fs::read(&file).unwrap();
            fs::write(&file, &intact[..intact.len() / 2]).unwrap();
            window.input(PASSWORD);
            window.press("enter");
            assert_eq!(window.problem().as_deref(), Some(damaged));
        }
        let before = fs::read(&file).unwrap();
        press_button(&mut window, "restore-backup");
        assert_eq!(window.form_title(), "Restore a backup");
        for answer in ["enter", "escape"] {
            open_backup(&mut window, &path, BACKUP_PASSWORD);
            assert_eq!(window.dialogs(), [REPLACE_VAULT]);
            window.press(answer);
            assert_eq!(window.dialogs(), [""; 0]);
            assert_eq!(window.form_title(), "Restore a backup");
        }
        open_backup(&mut window, &path, BACKUP_PASSWORD);
        press_button(&mut window, "answer-yes");
        assert_eq!(window.form_title(), "Choose a new master password");
        assert_eq!(fs::read(&file).unwrap(), before);

        choose_master_password(&mut window);
        confirm_recovery_code(&mut window);
        assert_eq!(names(&mut window), names_of(&["atlas"], &["laptop"]));
        let kept = data_dir.path().join("vault.cryterm.1.old");
        assert_eq!(fs::read(&kept).unwrap(), before);
        window.press_lock();
        window.input(NEW_PASSWORD);
        window.press("enter");
        assert!(!window.is_locked());
        assert!(!kept.exists());
        window.close();
        cx.update(|cx| cx.clear_key_bindings());
    }
}

#[gpui_kit::test]
async fn keeps_the_vault_if_it_cannot_be_replaced(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my.cryterm-backup");
    backup_of(Vec::new(), &path);
    let data_dir = data_dir_with_hosts(vec![host("old", &key("in-use"))]);
    let file = data_dir.path().join(VAULT_FILE);
    let before = fs::read(&file).unwrap();
    let mut window = Window::start(data_dir.path(), cx).await;
    let open_old = || Vault::unlock(data_dir.path(), &Password::new(PASSWORD).unwrap()).unwrap();
    let other = open_old();
    window.click("restore-backup");
    open_backup(&mut window, &path, BACKUP_PASSWORD);
    press_button(&mut window, "answer-yes");
    choose_master_password(&mut window);
    let in_use = "The vault is already open in another CryTerm. Quit that one first.";
    assert_eq!(window.problem().as_deref(), Some(in_use));
    assert_eq!(window.form_title(), "Restore a backup");
    assert_eq!(fs::read(&file).unwrap(), before);

    // Trying again needs no more than the password.
    drop(other);
    window.input(BACKUP_PASSWORD);
    window.press("enter");
    assert_eq!(window.dialogs(), [REPLACE_VAULT]);
    window.press("escape");
    window.click("back-to-unlocking");
    window.unlock();
    assert_eq!(names(&mut window).0, ["old"]);
}

fn failed_backup(window: &mut Window) -> Option<String> {
    window.label("failed-backup-notice")
}

#[gpui_kit::test]
async fn tells_everywhere_that_a_backup_has_failed(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = data_dir_with_hosts(Vec::new());
    let other_vault = dir.path().join("another vault");
    fs::copy(data_dir.path().join(VAULT_FILE), &other_vault).unwrap();
    let newer = dir.path().join("newer.cryterm-backup");
    backup_of(Vec::new(), &newer);
    let mut file = fs::read(&newer).unwrap();
    // The version of the format.
    file[7] = 4;
    fs::write(&newer, file).unwrap();
    // A stick that is gone.
    let missing = dir.path().join("stick").join("my.cryterm-backup");
    let taken = "This place belongs to a vault, which a backup never replaces.";

    let mut window = Window::start(data_dir.path(), cx).await;
    window.unlock();
    window.click_area("Settings");
    let path = dir.path().join("my.cryterm-backup");
    make_backup(&mut window, path.clone());
    assert!(note(&mut window).is_some());
    let before = files_in(dir.path());
    for (target, reason) in [
        (&missing, "The file cannot be written: entity not found."),
        (&other_vault, taken),
        (&data_dir.path().join(VAULT_FILE), taken),
        (
            &newer,
            "The file there is from a newer version of CryTerm and was not replaced.",
        ),
    ] {
        make_backup(&mut window, target.clone());
        // Nothing of the earlier success is left.
        assert_eq!(note(&mut window), None);
        assert_eq!(window.label("vault-progress"), None);
        window.click_area("Hosts");
        let expected =
            format!("The backup has failed. {reason} Make it again before you rely on it.");
        assert_eq!(failed_backup(&mut window), Some(expected));
        // Changes of the vault say nothing about it.
        window
            .vault(|vault, cx| vault.change(|_| (), cx))
            .await
            .unwrap();
        assert!(failed_backup(&mut window).is_some());
        window.click("dismiss-failed-backup-notice");
        assert_eq!(failed_backup(&mut window), None);
        window.click_area("Settings");
        assert_eq!(files_in(dir.path()), before);
    }
    // Nobody has to dismiss the reason once there is a new backup.
    make_backup(&mut window, missing);
    make_backup(&mut window, path);
    assert_eq!(failed_backup(&mut window), None);
    assert!(note(&mut window).is_some());
}

#[gpui_kit::test]
async fn tells_why_a_file_cannot_be_restored(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let intact = dir.path().join("intact");
    backup_of(Vec::new(), &intact);
    let intact = fs::read(&intact).unwrap();
    let data_dir = data_dir_with_hosts(vec![host("old", &key("refused"))]);
    let vault = fs::read(data_dir.path().join(VAULT_FILE)).unwrap();
    let mut newer = intact.clone();
    newer[7] = 4;
    let damaged = "This file is not a backup, or it is damaged. It cannot be restored.";
    let files = [
        (
            Some(vault),
            "This file is a vault, not a backup. Choose one that you have made with “Create \
             backup…”.",
        ),
        (
            Some(newer),
            "A newer version of CryTerm has written this backup. Update CryTerm to restore it.",
        ),
        (Some(intact[..1000].to_vec()), damaged),
        (Some(b"something else".to_vec()), damaged),
        (None, "The backup file is gone."),
    ];
    let path = dir.path().join("chosen");
    let mut window = Window::start(data_dir.path(), cx).await;
    for is_locked in [true, false] {
        if !is_locked {
            window.click("back-to-unlocking");
            window.unlock();
            window.click_area("Settings");
        }
        press_button(&mut window, "restore-backup");
        for (file, reason) in &files {
            match file {
                Some(file) => fs::write(&path, file).unwrap(),
                None => fs::remove_file(&path).unwrap(),
            }
            open_backup(&mut window, &path, BACKUP_PASSWORD);
            assert_eq!(window.problem().as_deref(), Some(*reason));
            assert_eq!(window.dialogs(), [""; 0]);
        }
    }
    assert_eq!(names(&mut window).0, ["old"]);

    // The other way round.
    window.press("escape");
    window.press_lock();
    fs::write(data_dir.path().join(VAULT_FILE), &intact).unwrap();
    window.input(PASSWORD);
    window.press("enter");
    let backup = "There is a backup in the place of the vault file. CryTerm leaves it as it is. \
                  Restore it like any other backup to use it.";
    assert_eq!(window.problem().as_deref(), Some(backup));
}

#[cfg(unix)]
#[gpui_kit::test]
async fn keeps_the_contents_if_the_vault_cannot_be_written(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my.cryterm-backup");
    backup_of(Vec::new(), &path);
    let data_dir = data_dir_with_hosts(vec![host("old", &key("read-only"))]);
    let set_mode = |mode| {
        fs::set_permissions(data_dir.path(), fs::Permissions::from_mode(mode)).unwrap();
    };
    let mut window = Window::start(data_dir.path(), cx).await;
    window.unlock();
    window.click_area("Settings");
    begin_restoring(&mut window, &path);
    set_mode(0o500);
    press_button(&mut window, "answer-yes");
    let not_restored = "The backup was not restored, and the vault is as it was. The vault cannot \
                        be written: permission denied.";
    let problem = |window: &mut Window| window.label("backup-problem");
    assert_eq!(problem(&mut window).as_deref(), Some(not_restored));
    assert_eq!(window.label("unsaved-notice"), None);
    assert_eq!(note(&mut window), None);
    assert_eq!(names(&mut window).0, ["old"]);
    // The next success of something else does not take it away.
    set_mode(0o700);
    let changed = window.vault(|vault, cx| vault.change(|_| (), cx));
    changed.await.unwrap();
    assert_eq!(problem(&mut window).as_deref(), Some(not_restored));
    set_mode(0o500);
    let before = fs::read(data_dir.path().join(VAULT_FILE)).unwrap();

    window.press_lock();
    window.click("restore-backup");
    open_backup(&mut window, &path, BACKUP_PASSWORD);
    press_button(&mut window, "answer-yes");
    choose_master_password(&mut window);
    let problem = "The vault cannot be written: permission denied.";
    assert_eq!(window.problem().as_deref(), Some(problem));
    set_mode(0o700);
    assert_eq!(fs::read(data_dir.path().join(VAULT_FILE)).unwrap(), before);
    window.click("back-to-unlocking");
    window.unlock();
    assert_eq!(names(&mut window).0, ["old"]);
}

const LOCKED: &str = "The backup was not saved. The vault has locked meanwhile.";

#[gpui_kit::test]
async fn does_nothing_by_halves_when_it_locks(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my.cryterm-backup");
    let target = dir.path().join("new.cryterm-backup");
    backup_of(Vec::new(), &path);
    let mut window = Window::open_with(vec![host("old", &key("locks"))], cx).await;
    window.connect_screen_reader();
    window.click_area("Settings");
    let choose_and_type = |window: &mut Window| {
        press_button(window, "restore-backup");
        press_button(window, "choose-backup");
        window.choose_file(Some(path.clone()));
        window.input(BACKUP_PASSWORD);
    };
    let situations: [&dyn Fn(&mut Window); 7] = [
        &|window| {
            press_button(window, "create-backup");
            window.input(BACKUP_PASSWORD);
        },
        // The dialogs of the system stay open.
        &begin_backup,
        &|window| {
            press_button(window, "restore-backup");
            press_button(window, "choose-backup");
        },
        &choose_and_type,
        // The backup is still being opened.
        &|window| {
            choose_and_type(window);
            window.update(|window, cx| window.press("enter", cx));
        },
        &|window| begin_restoring(window, &path),
        // The user is on the way to the button that means yes.
        &|window| {
            begin_restoring(window, &path);
            window.focus("answer-yes");
        },
    ];
    for (index, prepare) in situations.into_iter().enumerate() {
        prepare(&mut window);
        window.vault(|vault, cx| vault.lock(cx));
        window.assert_only_the_lock_screen_is_there();
        let tree = window.accessibility_tree();
        for hidden in [BACKUP_PASSWORD, "my.cryterm-backup", "1 host"] {
            assert!(!tree.contains(hidden), "{index}: {tree}");
        }
        if window.asks_for_new_file() {
            window.choose_new_file(Some(target.clone()));
        }
        if window.asks_for_files() {
            window.choose_file(Some(path.clone()));
        }
        window.advance_clock(Duration::ZERO);
        window.assert_only_the_lock_screen_is_there();
        window.unlock();
        assert_eq!(window.form_dialog(), None, "{index}");
        assert_eq!(window.dialogs(), [""; 0], "{index}");
        assert_eq!(files_in(dir.path()), ["my.cryterm-backup"], "{index}");
        assert_eq!(names(&mut window).0, ["old"], "{index}");
        // Told since the second one.
        let problem = window.label("backup-problem");
        assert_eq!(problem.as_deref(), (index > 0).then_some(LOCKED), "{index}");
        // The next form is empty.
        press_button(&mut window, "create-backup");
        window.press("enter");
        assert!(window.problem().is_some());
        window.press("escape");
    }
}

/// An answer to a dialog of the system from before the lock.
#[gpui_kit::test]
async fn takes_no_late_answer_for_the_next_backup(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (late, path) = (dir.path().join("late"), dir.path().join("next"));
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click_area("Settings");
    begin_backup(&mut window);
    window.press_lock();
    window.unlock();
    begin_backup(&mut window);
    window.choose_new_file(Some(late));
    assert_eq!(files_in(dir.path()), [""; 0]);
    assert_eq!(window.label("backup-problem").as_deref(), Some(LOCKED));
    // The other dialog is still open.
    press_button(&mut window, "create-backup");
    assert_eq!(window.form_dialog(), None);
    let refused = "The system still asks where to save the last backup.";
    assert_eq!(window.label("backup-problem").as_deref(), Some(refused));
    window.choose_new_file(Some(path));
    assert_eq!(files_in(dir.path()), ["next"]);
    assert!(note(&mut window).is_some());
}

/// Once the user has decided everything.
#[gpui_kit::test]
async fn finishes_a_backup_although_it_locks(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my.cryterm-backup");
    let missing = dir.path().join("missing").join("my.cryterm-backup");
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click_area("Settings");
    for target in [&path, &missing] {
        begin_backup(&mut window);
        let mut turns = 0;
        // Until the file has been handed over, and before it is written.
        while !window.choose_new_file_and_lock(target.clone(), turns) {
            turns += 1;
            assert!(turns < 50);
            window.advance_clock(Duration::ZERO);
            window.unlock();
            begin_backup(&mut window);
        }
        assert!(!target.exists());
        window.advance_clock(Duration::ZERO);
        window.unlock();
        let succeeds = target == &path;
        assert_eq!(target.exists(), succeeds);
        assert_eq!(note(&mut window).is_some(), succeeds);
        assert_eq!(failed_backup(&mut window).is_some(), !succeeds);
        assert_eq!(window.label("vault-progress"), None);
    }
    open(&path, BACKUP_PASSWORD).unwrap();
}

#[gpui_kit::test]
async fn keeps_the_order_of_changes_around_a_backup(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my.cryterm-backup");
    let key = key("order");
    let [before, after, restored] = ["before", "after", "restored"].map(|name| host(name, &key));
    backup_of(vec![restored], &path);
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click_area("Settings");
    begin_restoring(&mut window, &path);
    window.focus("answer-yes");
    let add = |host: VaultHost| {
        move |window: &mut Window| {
            window.vault(|vault, cx| {
                let add = |contents: &mut Contents| contents.hosts.push(host.host);
                vault.change(add, cx).detach();
            });
        }
    };
    add(before)(&mut window);
    window.update(|window, cx| window.press("enter", cx));
    add(after)(&mut window);
    window.advance_clock(Duration::ZERO);
    assert_eq!(names(&mut window).0, ["restored", "after"]);
}

/// All of it is in reach in the smallest window.
#[gpui_kit::test]
async fn fits_into_the_smallest_window(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("chosen");
    fs::write(&path, "something else").unwrap();
    let data_dir = data_dir_with_hosts(Vec::new());
    let mut window = Window::start(data_dir.path(), cx).await;
    window.resize(880., 540.);
    window.update(|window, _| {
        let (forgot, restore, over) = (
            window.find("forgot-password").bounds(),
            window.find("restore-backup").bounds(),
            window.find("start-over").bounds(),
        );
        assert!(!forgot.intersects(&restore) && !restore.intersects(&over));
        assert_eq!(forgot.top(), over.top());
    });
    window.click("restore-backup");
    open_backup(&mut window, &path, BACKUP_PASSWORD);
    window.update(|window, _| {
        let title = window.find("vault-form-title").bounds();
        assert!(title.top() >= window.find("title-bar").bounds().bottom());
        let back = window.find("back-to-unlocking").bounds();
        assert!(back.bottom() <= window.viewport_size().height);
    });
}

/// Chooses the file and stops as soon as the backup is on its way, before anything
/// of it is done.
fn make_backup_and_stop(window: &mut Window, path: &Path) {
    begin_backup(window);
    window.choose_new_file_and_stop(path.to_owned(), 0);
    let mut turns = 0;
    while window.label("vault-progress").as_deref() != Some("Saving and checking the backup…") {
        window.tick();
        turns += 1;
        assert!(turns < 50);
    }
    assert!(!path.exists());
}

/// The drive may be slow, or hang.
#[gpui_kit::test]
async fn keeps_nothing_waiting_for_the_drive_of_a_backup(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my.cryterm-backup");
    let late = host("late", &key("drive")).host;
    let mut attempts = 0;
    // The backup may be faster.
    let mut window = loop {
        cx.update(|cx| cx.clear_key_bindings());
        let _ = fs::remove_file(&path);
        let mut window = Window::open_with(Vec::new(), &mut *cx).await;
        window.click_area("Settings");
        make_backup_and_stop(&mut window, &path);
        window.focus("create-backup");
        window.update(|window, cx| window.press("enter", cx));
        let refused = "The last backup is still being saved.";
        assert_eq!(window.label("backup-problem").as_deref(), Some(refused));
        let late = late.clone();
        window.vault(|vault, cx| {
            vault
                .change(|contents| contents.hosts.push(late), cx)
                .detach();
        });
        while names(&mut window).0.is_empty() {
            window.tick();
        }
        if !path.exists() {
            break window;
        }
        attempts += 1;
        assert!(attempts < 20);
    };
    window.advance_clock(Duration::ZERO);
    // As it was when the user chose the file.
    assert_eq!(open(&path, BACKUP_PASSWORD).unwrap().hosts(), 0);
    assert!(note(&mut window).is_some());
}

#[gpui_kit::test]
async fn waits_for_a_backup_before_it_quits(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my.cryterm-backup");
    let missing = dir.path().join("missing").join("my.cryterm-backup");
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click_area("Settings");
    // Nobody could read the reason in a window that is closed.
    make_backup_and_stop(&mut window, &missing);
    window.press_quit();
    assert!(window.is_open());
    assert_eq!(window.dialogs(), [""; 0]);
    assert!(failed_backup(&mut window).is_some());

    make_backup_and_stop(&mut window, &path);
    window.press_quit();
    assert!(!window.is_open());
    open(&path, BACKUP_PASSWORD).unwrap();
}

#[gpui_kit::test]
async fn asks_about_a_backup_that_keeps_it_from_quitting(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my.cryterm-backup");
    let mut attempts = 0;
    // The backup may be faster.
    let mut window = loop {
        cx.update(|cx| cx.clear_key_bindings());
        let _ = fs::remove_file(&path);
        let mut window = Window::open_with(Vec::new(), &mut *cx).await;
        window.click_area("Settings");
        window.click("when-quitting");
        window.connect_screen_reader();
        make_backup_and_stop(&mut window, &path);
        if window.press_quit_and_wait(Duration::from_secs(5)) {
            break window;
        }
        attempts += 1;
        assert!(attempts < 20);
    };
    assert_eq!(window.dialogs(), ["Quit CryTerm?"]);
    let running = "Your backup is not finished yet. If you quit now, you may not have it.";
    assert!(window.accessibility_tree().contains(running));
    // There is nothing left to ask.
    window.advance_clock(Duration::ZERO);
    assert_eq!(window.dialogs(), [""; 0]);
    assert!(note(&mut window).is_some());
}

/// Whoever comes to the computer later must not go on with it.
#[gpui_kit::test]
async fn lets_go_of_an_opened_backup_when_nobody_is_there(cx: &mut TestAppContext) {
    const SECOND: Duration = Duration::from_secs(1);
    const LIMIT: Duration = Duration::from_secs(10 * 60);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my.cryterm-backup");
    backup_of(vec![host("atlas", &key("unattended"))], &path);
    let (locked, empty) = (data_dir_with_hosts(Vec::new()), dir.path().join("CryTerm"));
    let ends: [fn(&mut Window); 4] = [
        |window| window.press_lock(),
        |window| {
            window.auto_locker(|locker, cx| locker.handle_sleep(cx));
            window.advance_clock(Duration::ZERO);
        },
        |window| {
            // Input counts.
            window.advance_clock(LIMIT - SECOND);
            window.press("shift-tab");
            window.advance_clock(LIMIT - SECOND);
            assert_ne!(window.form_title(), "CryTerm is locked");
            assert_ne!(window.form_title(), "Create your vault");
            window.advance_clock(SECOND);
        },
        // Before anything in the background gets its turn.
        |window| {
            window.vault(|vault, cx| vault.lock(cx));
            window.advance_clock(Duration::ZERO);
        },
    ];
    let steps: [&dyn Fn(&mut Window); 4] = [
        &|window| {
            press_button(window, "choose-backup");
            window.choose_file(Some(path.clone()));
            window.input(BACKUP_PASSWORD);
        },
        &|window| {
            press_button(window, "choose-backup");
            window.choose_file(Some(path.clone()));
            window.input(BACKUP_PASSWORD);
            window.update(|window, cx| window.press("enter", cx));
        },
        &|window| open_backup(window, &path, BACKUP_PASSWORD),
        &|window| {
            open_backup(window, &path, BACKUP_PASSWORD);
            if !window.dialogs().is_empty() {
                press_button(window, "answer-yes");
            }
            assert_eq!(window.form_title(), "Choose a new master password");
            window.input(NEW_PASSWORD);
        },
    ];
    for (data_dir, start) in [
        (locked.path(), "CryTerm is locked"),
        (&empty, "Create your vault"),
    ] {
        let mut window = Window::start(data_dir, cx).await;
        for end in ends {
            for step in steps {
                press_button(&mut window, "restore-backup");
                step(&mut window);
                end(&mut window);
                assert_eq!(window.form_title(), start);
                assert_eq!(window.dialogs(), [""; 0]);
                window.advance_clock(Duration::ZERO);
                assert_eq!(window.form_title(), start);
            }
        }
        // Without such a form, nothing happens there.
        window.advance_clock(LIMIT * 2);
        window.press_lock();
        assert_eq!(window.form_title(), start);
        window.close();
        cx.update(|cx| cx.clear_key_bindings());
    }
    assert!(!empty.exists());
}

#[gpui_kit::test]
async fn keeps_only_the_failure_of_a_backup_of_the_former_vault(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my.cryterm-backup");
    let missing = dir.path().join("missing").join("my.cryterm-backup");
    for starts_over in [false, true] {
        for target in [&path, &missing] {
            let mut window = Window::open_with(Vec::new(), cx).await;
            window.click_area("Settings");
            make_backup(&mut window, target.clone());
            assert_eq!(note(&mut window).is_some(), target == &path);
            window.press_lock();
            if starts_over {
                window.click("start-over");
                window.input("delete");
                window.press("enter");
            } else {
                window.click("restore-backup");
                open_backup(&mut window, &path, BACKUP_PASSWORD);
                press_button(&mut window, "answer-yes");
            }
            choose_master_password(&mut window);
            confirm_recovery_code(&mut window);
            assert_eq!(window.shown_area(), "Settings");
            assert_eq!(note(&mut window), None);
            assert_eq!(window.label("backup-problem"), None);
            assert_eq!(failed_backup(&mut window).is_some(), target == &missing);
            window.close();
            cx.update(|cx| cx.clear_key_bindings());
        }
    }
}

/// The user may have started over only because there seemed to be a Backup.
#[gpui_kit::test]
async fn tells_that_a_backup_has_failed_after_starting_over(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing").join("my.cryterm-backup");
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click_area("Settings");
    make_backup_and_stop(&mut window, &missing);
    window.press_lock();
    window.vault(|vault, cx| vault.start_over(cx).detach());
    window.advance_clock(Duration::ZERO);
    assert_eq!(window.form_title(), "Create your vault");
    let reason = "The file cannot be written: entity not found.";
    let expected = format!("The backup has failed. {reason} Make it again before you rely on it.");
    assert_eq!(failed_backup(&mut window), Some(expected));
}

/// The queue may be busy with something else.
#[gpui_kit::test]
async fn shows_that_a_backup_is_being_restored(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my.cryterm-backup");
    backup_of(Vec::new(), &path);
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click_area("Settings");
    begin_restoring(&mut window, &path);
    window.focus("answer-yes");
    window.update(|window, cx| window.press("enter", cx));
    let progress = window.label("vault-progress");
    assert_eq!(progress.as_deref(), Some("Restoring the backup…"));
    window.advance_clock(Duration::ZERO);
    assert_eq!(window.label("vault-progress"), None);
    assert!(note(&mut window).is_some());
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn goes_on_with_a_session_when_it_restores_a_backup(cx: &mut TestAppContext) {
    let test_host = TestHost::shared();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my.cryterm-backup");
    backup_of(Vec::new(), &path);
    let mut window = Window::connected(&test_host, cx).await;
    window.click_tab(0);
    restore(&mut window, &path);
    assert_eq!(names(&mut window).0, [""; 0]);
    window.click_tab(1);
    assert_eq!(window.state(), SessionState::Connected);
    window.run_command("echo $((6 * 7))");
    window.wait_until("the shell answers", |window| {
        window.screen().contains("\n42\n")
    });
}

/// Whoever restores it there has not opened the old vault.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn ends_connected_sessions_when_it_replaces_the_vault(cx: &mut TestAppContext) {
    let test_host = TestHost::shared();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my.cryterm-backup");
    backup_of(Vec::new(), &path);
    let mut window = Window::connected(&test_host, cx).await;
    window.press_lock();
    window.click("restore-backup");
    open_backup(&mut window, &path, BACKUP_PASSWORD);
    press_button(&mut window, "answer-yes");
    assert_eq!(window.state(), SessionState::Connected);
    choose_master_password(&mut window);
    window.wait_for_end(EndReason::ClosedByUser);
    confirm_recovery_code(&mut window);
    assert_eq!(window.titles(), ["Vault"]);
}

/// No port may lead anywhere that the Vault does not know any more.
#[gpui_kit::test]
async fn stops_port_forwards_that_are_different_in_the_backup(cx: &mut TestAppContext) {
    let host = LoginHost::new("backup-changed-forwards", "a password");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my.cryterm-backup");
    let [same, before, now] = [(); 3].map(|()| free_port());
    let forwards = |atlas: &VaultHost| {
        vec![
            forward("same", atlas.id, local(same, "db")),
            forward("changed", atlas.id, local(before, "db")),
        ]
    };
    let mut window = forwards::open(&host, "a password", forwards, cx).await;
    window.click_area("Settings");
    make_backup(&mut window, path.clone());
    window.wait_until("the backup is saved", |window| note(window).is_some());
    window.change_elsewhere(move |contents| contents.port_forwards[1].rule = local(now, "db"));
    window.click_area("Forwarding");
    for name in ["same", "changed"] {
        toggle(&mut window, name);
        wait_for(&mut window, name, RUNNING);
    }
    restore(&mut window, &path);
    window.wait_until("the port is closed", |_| !answers(now));
    assert!(answers(same));
}

#[gpui_kit::test]
async fn stops_port_forwards_that_the_new_vault_does_not_have(cx: &mut TestAppContext) {
    let host = LoginHost::new("backup-forwards", "a password");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my.cryterm-backup");
    backup_of(Vec::new(), &path);
    let port = free_port();
    let forwards = |atlas: &VaultHost| vec![forward("db", atlas.id, local(port, "db"))];
    let mut window = forwards::open(&host, "a password", forwards, cx).await;
    let before = window.vault(|vault, _| vault.contents().unwrap().clone());
    toggle(&mut window, "db");
    wait_for(&mut window, "db", RUNNING);
    restore(&mut window, &path);
    window.wait_until("the port is closed", |_| !answers(port));
    window.wait_until("the host sees the end", |_| host.open_connections() == 0);

    window.change_elsewhere(|contents| {
        contents.hosts = before.hosts;
        contents.keys = before.keys;
        contents.known_hosts = before.known_hosts;
        contents.port_forwards = before.port_forwards;
    });
    window.click_area("Forwarding");
    toggle(&mut window, "db");
    wait_for(&mut window, "db", RUNNING);
    window.press_lock();
    window.click("restore-backup");
    open_backup(&mut window, &path, BACKUP_PASSWORD);
    press_button(&mut window, "answer-yes");
    choose_master_password(&mut window);
    window.wait_until("the port is closed", |_| !answers(port));
    window.wait_until("the host sees the end", |_| host.open_connections() == 0);
}
