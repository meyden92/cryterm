//! Taking private keys out of the Vault: into the clipboard and into files.

mod support;

use std::{
    fs,
    path::Path,
    time::{Duration, SystemTime},
};

use cryterm_ssh::{KeyError, generate_private_key, load_private_key, private_key_text};
use cryterm_vault::{KeyId, Password, SecretText, SshKey, Vault};
use gpui_kit::{Role, TestAppContext, test::TestWindowExt};
use support::{
    public_key_of,
    session::{PASSWORD, Window, data_dir_with_vault},
};

const PASSPHRASE: &str = "an invented passphrase";
const SAVED: &str = "“deploy” was saved as “deploy”.";
const LOCKED: &str = "“deploy” was not saved as a file. The vault has locked meanwhile.";
const UNENCRYPTED: &str = "Without a passphrase the file is not encrypted. Anyone who can read it \
                           can log in as you.";

/// More than it takes to write a file.
const MANY_TURNS: usize = 50;

/// Opens the Area "Keys" with a new key, which is selected. The text is the one
/// that the Vault holds.
async fn open_with_key<'a>(name: &str, cx: &'a mut TestAppContext) -> (Window<'a>, String) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click_area("Keys");
    let key = generate_private_key();
    let text = private_key_text(&key).to_string();
    let name = name.to_owned();
    window
        .vault(|vault, cx| vault.add_key(name, key, cx))
        .await
        .unwrap();
    select_first_key(&mut window);
    (window, text)
}

fn select_first_key(window: &mut Window) {
    window.focus("new-key");
    window.press("tab");
    window.press("enter");
    assert!(window.is_there("key-details"));
}

/// Presses a button with the keyboard alone.
fn press_button(window: &mut Window, id: &'static str) {
    window.focus(id);
    window.press("enter");
}

/// Fills in the form and submits it. The keyboard is in the first field.
fn save_with(window: &mut Window, passphrase: &str) {
    press_button(window, "save-private-key");
    window.input(passphrase);
    window.press("tab");
    window.input(passphrase);
    window.press("enter");
    assert_eq!(window.form_dialog(), None);
}

/// Opens with the text only if the file has no passphrase.
fn text_in(path: &Path) -> Result<String, KeyError> {
    load_private_key(path).map(|key| private_key_text(&key).to_string())
}

fn files_in(dir: &Path) -> Vec<String> {
    let files = fs::read_dir(dir).unwrap();
    let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
    names.collect()
}

/// What the Area says about the last import or export.
fn notes(window: &mut Window) -> Option<String> {
    window.label("import-notes")
}

fn key_names(window: &mut Window) -> Vec<String> {
    let mut rows = window.elements(Role::ListBoxOption);
    rows.retain(|row| row.path().contains(&"keys".into()));
    let rows = rows.into_iter();
    rows.map(|row| row.label().unwrap().to_owned()).collect()
}

#[gpui_kit::test]
async fn copies_a_private_key_only_after_it_was_confirmed(cx: &mut TestAppContext) {
    let (mut window, text) = open_with_key("deploy", cx).await;
    // The keyboard starts at the button that changes nothing.
    for key in ["enter", "escape"] {
        press_button(&mut window, "copy-private-key");
        assert_eq!(window.dialogs(), ["Copy the private key “deploy”?"]);
        assert_eq!(window.clipboard.text(), None);
        window.press(key);
        assert_eq!(window.dialogs(), [""; 0]);
        assert_eq!(window.clipboard.text(), None);
    }

    press_button(&mut window, "copy-private-key");
    press_button(&mut window, "confirm-copy-private-key");
    assert_eq!(window.dialogs(), [""; 0]);
    assert_eq!(window.clipboard.text().as_ref(), Some(&text));
    // It is a secret, so it goes no other way.
    assert_eq!(window.copied(), None);
    window.advance_clock(Duration::from_secs(29));
    assert_eq!(window.clipboard.text().as_ref(), Some(&text));
    window.advance_clock(Duration::from_secs(1));
    assert_eq!(window.clipboard.text(), None);
}

#[gpui_kit::test]
async fn a_copied_key_can_be_imported_again(cx: &mut TestAppContext) {
    let (mut window, _) = open_with_key("deploy", cx).await;
    press_button(&mut window, "copy-private-key");
    press_button(&mut window, "confirm-copy-private-key");
    let copied = window.clipboard.text().unwrap();
    window.close();
    cx.update(|cx| cx.clear_key_bindings());

    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click_area("Keys");
    press_button(&mut window, "paste-key");
    window.copy_elsewhere_and_paste(&copied);
    window.press("enter");
    assert_eq!(window.problem(), None);
    assert_eq!(key_names(&mut window), ["ssh-ed25519"]);
}

#[gpui_kit::test]
async fn saves_a_private_key_without_a_passphrase_only_with_a_warning(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("deploy");
    let (mut window, text) = open_with_key("deploy", cx).await;
    press_button(&mut window, "save-private-key");
    let title = "Save “deploy” as a file";
    assert_eq!(window.form_dialog().as_deref(), Some(title));
    let warning = |window: &mut Window| window.label("unencrypted-warning");
    let button = |window: &mut Window| window.label("submit-form").unwrap();
    assert_eq!(warning(&mut window).as_deref(), Some(UNENCRYPTED));
    assert_eq!(button(&mut window), "Save without passphrase");
    window.input("x");
    assert_eq!(warning(&mut window), None);
    assert_eq!(button(&mut window), "Save with passphrase");
    // Half a passphrase never ends as none.
    window.press("tab");
    window.input("x");
    window.press("shift-tab");
    window.press("backspace");
    assert_eq!(warning(&mut window), None);
    window.press("enter");
    let problem = "The two passphrases are not the same.";
    assert_eq!(window.problem().as_deref(), Some(problem));
    assert!(!window.asks_for_new_file());
    window.press("tab");
    window.press("backspace");
    assert_eq!(window.problem(), None);
    assert_eq!(warning(&mut window).as_deref(), Some(UNENCRYPTED));

    press_button(&mut window, "submit-form");
    assert_eq!(window.form_dialog(), None);
    assert_eq!(files_in(dir.path()), [""; 0]);
    window.choose_new_file(Some(path.clone()));
    assert_eq!(text_in(&path), Ok(text));
    assert_eq!(notes(&mut window).as_deref(), Some(SAVED));
    assert_eq!(window.label("vault-progress"), None);
}

#[gpui_kit::test]
async fn saves_a_private_key_that_opens_only_with_its_passphrase(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("deploy");
    let (mut window, _) = open_with_key("deploy", cx).await;
    let public = window.label("key-details").unwrap();
    save_with(&mut window, PASSPHRASE);
    window.choose_new_file(None);
    assert_eq!(files_in(dir.path()), [""; 0]);
    assert!(!window.asks_for_new_file());

    // The system has asked whether to replace it.
    fs::write(&path, "something else").unwrap();
    save_with(&mut window, PASSPHRASE);
    window.choose_new_file(Some(path.clone()));
    assert_eq!(files_in(dir.path()), ["deploy"]);
    assert_eq!(text_in(&path), Err(KeyError::PassphraseNeeded));
    assert_eq!(public_key_of(&path, "a wrong one"), None);
    let read = public_key_of(&path, PASSPHRASE).expect("the passphrase opens it");
    assert!(public.contains(&read), "{public}\n{read}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[gpui_kit::test]
async fn tells_why_a_file_cannot_be_written_and_leaves_nothing_behind(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    // Cannot be replaced by a file.
    let folder = dir.path().join("folder");
    fs::create_dir(&folder).unwrap();
    let missing = dir.path().join("missing").join("deploy");
    let (mut window, text) = open_with_key("deploy", cx).await;
    let is_folder = match cfg!(windows) {
        true => "permission denied",
        false => "is a directory",
    };
    let reasons = [(&missing, "entity not found"), (&folder, is_folder)];
    for (path, reason) in reasons {
        for passphrase in ["", PASSPHRASE] {
            save_with(&mut window, passphrase);
            window.choose_new_file(Some(path.clone()));
            let note =
                format!("“deploy” was not saved as a file. The file cannot be written: {reason}.");
            assert_eq!(notes(&mut window), Some(note));
            assert_eq!(files_in(dir.path()), ["folder"]);
            assert_eq!(files_in(&folder), [""; 0]);
        }
    }

    // The next attempt works and takes the note away.
    let path = folder.join("deploy");
    save_with(&mut window, "");
    window.choose_new_file(Some(path.clone()));
    assert_eq!(text_in(&path), Ok(text));
    assert_eq!(notes(&mut window).as_deref(), Some(SAVED));
    assert_eq!(window.label("vault-progress"), None);
}

#[gpui_kit::test]
async fn copies_and_writes_nothing_once_it_has_locked(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("deploy");
    let (mut window, text) = open_with_key("deploy", cx).await;
    window.connect_screen_reader();
    let preparations: [&dyn Fn(&mut Window); 5] = [
        &|window| press_button(window, "copy-private-key"),
        // The Vault has not handed out the key yet.
        &|window| {
            press_button(window, "copy-private-key");
            window.focus("confirm-copy-private-key");
            window.update(|window, cx| window.press("enter", cx));
        },
        &|window| {
            press_button(window, "save-private-key");
            window.input(PASSPHRASE);
        },
        // The system still shows its dialog.
        &|window| save_with(window, PASSPHRASE),
        &|window| save_with(window, ""),
    ];
    for (index, prepare) in preparations.into_iter().enumerate() {
        prepare(&mut window);
        window.vault(|vault, cx| vault.lock(cx));
        window.assert_only_the_lock_screen_is_there();
        let tree = window.accessibility_tree();
        for hidden in [PASSPHRASE, "PRIVATE KEY", "deploy"] {
            assert!(!tree.contains(hidden), "{index}: {tree}");
        }
        let had_asked = window.asks_for_new_file();
        if had_asked {
            window.choose_new_file(Some(path.clone()));
        }
        for _ in 0..2 {
            window.advance_clock(Duration::ZERO);
            assert_eq!(window.clipboard.text(), None, "{index}");
            assert_eq!(files_in(dir.path()), [""; 0], "{index}");
            assert_eq!(window.form_dialog(), None);
            assert_eq!(window.dialogs(), [""; 0]);
            if window.is_locked() {
                window.unlock();
            }
        }
        // Whoever answers the dialog of the system later has to know.
        assert_eq!(notes(&mut window).as_deref(), had_asked.then_some(LOCKED));
        window.press("escape");
        select_first_key(&mut window);
    }
    // The form starts empty, and saving works all the same.
    press_button(&mut window, "save-private-key");
    assert!(window.is_there("unencrypted-warning"));
    window.press("enter");
    window.choose_new_file(Some(path.clone()));
    assert_eq!(text_in(&path), Ok(text));
}

/// The answer may also come once the Vault is open again.
#[gpui_kit::test]
async fn an_answer_from_before_the_lock_does_not_count(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("deploy");
    let (mut window, text) = open_with_key("deploy", cx).await;
    for answer in [None, Some(path.clone())] {
        save_with(&mut window, PASSPHRASE);
        window.press_lock();
        window.unlock();
        select_first_key(&mut window);
        let expected = answer.as_ref().map(|_| LOCKED);
        // The next one is already under way.
        save_with(&mut window, "");
        window.choose_new_file(answer);
        assert_eq!(notes(&mut window).as_deref(), expected);
        assert_eq!(files_in(dir.path()), [""; 0]);
        window.choose_new_file(None);
    }
    save_with(&mut window, "");
    window.choose_new_file(Some(path.clone()));
    assert_eq!(text_in(&path), Ok(text));
}

/// Locks after every possible number of turns since the file was chosen.
#[gpui_kit::test]
async fn never_leaves_open_what_came_of_a_file(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing").join("deploy");
    let failed = "“deploy” was not saved as a file. The file cannot be written: entity not found.";
    let (mut window, _) = open_with_key("deploy", cx).await;
    let mut seen = Vec::new();
    for turns in 0..MANY_TURNS {
        save_with(&mut window, "");
        let is_writing = window.choose_new_file_and_stop(missing.clone(), turns);
        // It has failed already, as the user could see.
        if notes(&mut window).is_some() {
            break;
        }
        window.press_lock();
        window.advance_clock(Duration::ZERO);
        window.unlock();
        seen.push((is_writing, notes(&mut window).expect("the user is told")));
        select_first_key(&mut window);
    }
    // Before the key was handed out, and while the file was written.
    assert!(seen.contains(&(false, LOCKED.to_owned())), "{seen:?}");
    assert!(seen.contains(&(true, failed.to_owned())), "{seen:?}");
    let others = seen
        .iter()
        .find(|(_, note)| note != LOCKED && note != failed);
    assert_eq!(others, None);
}

#[gpui_kit::test]
async fn shows_that_a_file_is_still_being_saved(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("deploy");
    let (mut window, _) = open_with_key("deploy", cx).await;
    let refused = |reason| Some(format!("“deploy” was not saved as a file. {reason}"));

    save_with(&mut window, "");
    press_button(&mut window, "save-private-key");
    assert_eq!(window.form_dialog(), None);
    let reason = "The system still asks where to save “deploy”.";
    assert_eq!(notes(&mut window), refused(reason));

    let mut turns = 0;
    while !window.choose_new_file_and_stop(path.clone(), turns) {
        turns += 1;
        assert!(turns < MANY_TURNS);
        window.advance_clock(Duration::ZERO);
        save_with(&mut window, "");
    }
    let progress = window.label("vault-progress");
    assert_eq!(progress.as_deref(), Some("Saving “deploy”…"));
    window.focus("save-private-key");
    window.update(|window, cx| window.press("enter", cx));
    assert_eq!(window.form_dialog(), None);
    let reason = "“deploy” is still being saved.";
    assert_eq!(notes(&mut window), refused(reason));
    window.advance_clock(Duration::ZERO);
    assert_eq!(window.label("vault-progress"), None);
    let notes = notes(&mut window).unwrap();
    assert_eq!(notes.lines().last(), Some(SAVED));
}

/// None of it is about the whole Vault.
#[gpui_kit::test]
async fn tells_what_is_wrong_with_the_key(cx: &mut TestAppContext) {
    let dir = data_dir_with_vault();
    let password = Password::new(PASSWORD).unwrap();
    let mut vault = Vault::unlock(dir.path(), &password).unwrap();
    let damaged = SshKey {
        id: KeyId::random(),
        name: "deploy".to_owned(),
        algorithm: "ssh-ed25519".to_owned(),
        fingerprint: "SHA256:invented".to_owned(),
        public_key: "ssh-ed25519 invented".to_owned(),
        private_key: vault.seal(&SecretText::new("not a key".to_owned())),
        created_at: SystemTime::now(),
        last_used: None,
        deleted_at: None,
    };
    vault
        .change(|contents| contents.keys.push(damaged))
        .unwrap();
    drop(vault);
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    window.click_area("Keys");
    select_first_key(&mut window);
    save_with(&mut window, "");
    window.choose_new_file(Some("never written".into()));
    let not_saved = "“deploy” was not saved as a file.";
    let expected = format!("{not_saved} The key in the vault is damaged.");
    assert_eq!(notes(&mut window), Some(expected));

    save_with(&mut window, "");
    press_button(&mut window, "copy-private-key");
    window.vault(|vault, cx| vault.change(|contents| contents.keys.clear(), cx).detach());
    window.advance_clock(Duration::ZERO);
    press_button(&mut window, "confirm-copy-private-key");
    let gone = "The key is not in the vault any more.";
    let not_copied = format!("“deploy” was not copied. {gone}");
    assert_eq!(notes(&mut window).as_ref(), Some(&not_copied));
    window.choose_new_file(Some("never written".into()));
    let expected = format!("{not_copied}\n{not_saved} {gone}");
    assert_eq!(notes(&mut window), Some(expected));
}
