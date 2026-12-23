//! The Area "Keys": making, importing, renaming and deleting SSH keys.

mod support;

use std::{
    fs,
    path::Path,
    path::PathBuf,
    process::Command,
    time::{Duration, SystemTime},
};

use cryterm_app::logging;
use cryterm_ssh::parse_private_key;
use cryterm_vault::{
    Contents, Host, HostId, HostLogin, Identity, IdentityId, KeyId, Login, Password, SealedSecret,
};
use gpui_kit::{
    Role, TestAppContext,
    test::{ElementSnapshot, TestWindowExt},
};
use support::{
    log::Log,
    session::{PASSWORD, Window, confirm_recovery_code, data_dir_with_vault},
};
use tempfile::TempDir;
use tracing_subscriber::util::SubscriberInitExt;

const PASSPHRASE: &str = "an invented passphrase";
const WRONG_PASSPHRASE: &str = "This is not the passphrase of this key.";

/// Opens the unlocked window with the Area "Keys".
async fn open(cx: &mut TestAppContext) -> Window<'_> {
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click_area("Keys");
    window
}

fn rows(window: &mut Window) -> Vec<ElementSnapshot> {
    let mut rows = window.elements(Role::ListBoxOption);
    rows.retain(|row| row.path().contains(&"keys".into()));
    rows
}

/// The names of all keys in the list.
fn names(window: &mut Window) -> Vec<String> {
    let rows = rows(window).into_iter();
    rows.map(|row| row.label().unwrap().to_owned()).collect()
}

fn selected(window: &mut Window) -> Option<String> {
    let row = rows(window)
        .into_iter()
        .find(|row| row.selected() == Some(true))?;
    row.label().map(str::to_owned)
}

/// What the side panel says about the selected key.
fn detail(window: &mut Window, name: &str) -> String {
    let details = window.label("key-details").expect("a key is selected");
    let prefix = format!("{name}: ");
    let mut lines = details.lines();
    let value = lines.find_map(|line| line.strip_prefix(&prefix));
    value.expect("the detail is there").to_owned()
}

fn contents<R>(window: &mut Window, read: impl FnOnce(&Contents) -> R) -> R {
    window.vault(|vault, _| read(vault.contents().expect("the vault is open")))
}

/// Makes a key with the keyboard alone.
fn generate(window: &mut Window, name: &str) {
    window.focus("new-key");
    window.press("enter");
    window.input(name);
    window.press("enter");
    assert_eq!(window.form_dialog(), None);
}

/// Runs ssh-keygen for a new file in the folder, with `name` as its comment.
fn key_file(dir: &TempDir, name: &str, kind: &str, passphrase: &str) -> PathBuf {
    let path = dir.path().join(name);
    let status = Command::new("ssh-keygen")
        .args(["-q", "-t", kind, "-C", name, "-N", passphrase, "-f"])
        .arg(&path)
        .status()
        .expect("ssh-keygen runs");
    assert!(status.success());
    path
}

fn public_key(path: &Path) -> String {
    let public = fs::read_to_string(path.with_extension("pub")).unwrap();
    public.trim().to_owned()
}

/// Imports files with the keyboard alone. `None` closes the dialog for them.
fn import(window: &mut Window, files: Option<Vec<PathBuf>>) {
    window.focus("import-files");
    window.press("enter");
    window.choose_files(files);
}

/// Pastes a text into the form for it and submits that.
fn paste(window: &mut Window, text: &str) {
    window.focus("paste-key");
    window.press("enter");
    assert_eq!(window.form_dialog().as_deref(), Some("Paste a private key"));
    window.copy_elsewhere_and_paste(text);
    window.press("enter");
}

#[gpui_kit::test]
async fn makes_a_key_that_is_still_there_after_a_restart(cx: &mut TestAppContext) {
    let dir = data_dir_with_vault();
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    window.click_area("Keys");
    assert_eq!(window.label("no-keys").as_deref(), Some("No keys yet"));
    window.focus("new-key");
    window.press("enter");
    assert_eq!(window.form_dialog().as_deref(), Some("New key"));
    window.input("  ");
    window.press("enter");
    let problem = "The key needs a name.";
    assert_eq!(window.problem().as_deref(), Some(problem));
    window.input("deploy ");
    window.press("enter");
    assert_eq!(window.form_dialog(), None);

    assert_eq!(names(&mut window), ["deploy"]);
    assert_eq!(selected(&mut window).as_deref(), Some("deploy"));
    assert_eq!(detail(&mut window, "Type"), "ssh-ed25519");
    assert!(detail(&mut window, "Fingerprint").starts_with("SHA256:"));
    let public = detail(&mut window, "Public key");
    assert!(public.starts_with("ssh-ed25519 AAAA"), "{public}");
    window.focus("copy-public-key");
    window.press("enter");
    assert_eq!(window.copied().as_deref(), Some(public.as_str()));

    window.close();
    cx.update(|cx| cx.clear_key_bindings());
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    window.click_area("Keys");
    assert_eq!(names(&mut window), ["deploy"]);
    assert_eq!(window.label("key-details"), None);
    // The first row can be reached and chosen by keyboard.
    window.focus("new-key");
    window.press("tab");
    window.press("enter");
    assert_eq!(selected(&mut window).as_deref(), Some("deploy"));
    assert_eq!(detail(&mut window, "Public key"), public);
}

#[gpui_kit::test]
async fn imports_files_with_and_without_a_passphrase(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let plain = key_file(&dir, "plain", "ed25519", "");
    let curve = key_file(&dir, "curve", "ecdsa", PASSPHRASE);
    let skipped = key_file(&dir, "skipped", "ed25519", PASSPHRASE);
    let old = key_file(&dir, "old", "rsa", PASSPHRASE);
    let notes = dir.path().join("notes.txt");
    fs::write(&notes, "not a key").unwrap();
    let missing = dir.path().join("missing");
    let mut window = open(cx).await;

    let files = [&plain, &notes, &curve, &skipped, &missing, &old];
    import(&mut window, Some(files.map(PathBuf::clone).to_vec()));
    assert_eq!(names(&mut window), ["plain"]);
    let title = |name| Some(format!("Passphrase for “{name}”"));
    assert_eq!(window.form_dialog(), title("curve"));
    for wrong in ["", "wrong"] {
        window.input(wrong);
        window.press("enter");
        assert_eq!(window.problem().as_deref(), Some(WRONG_PASSPHRASE));
    }
    window.input(PASSPHRASE);
    window.press("enter");
    assert_eq!(window.form_dialog(), title("skipped"));
    assert_eq!(window.problem(), None);
    window.input(PASSPHRASE);
    window.press("escape");
    assert_eq!(window.form_dialog(), title("old"));
    window.input(PASSPHRASE);
    window.press("enter");

    assert_eq!(window.form_dialog(), None);
    assert_eq!(names(&mut window), ["plain", "curve", "old"]);
    assert_eq!(selected(&mut window).as_deref(), Some("old"));
    assert_eq!(detail(&mut window, "Type"), "ssh-rsa");
    assert_eq!(detail(&mut window, "Public key"), public_key(&old));
    let printed = Command::new("ssh-keygen").arg("-lf").arg(&old).output();
    let printed = String::from_utf8(printed.unwrap().stdout).unwrap();
    let fingerprint = printed.split(' ').nth(1).unwrap();
    assert_eq!(detail(&mut window, "Fingerprint"), fingerprint);
    assert_eq!(
        window.label("import-notes").as_deref(),
        Some(
            "notes.txt: this is not an Ed25519, ECDSA or RSA private key in OpenSSH format.\n\
             missing: the file does not exist."
        )
    );
    window.focus("dismiss-import-notes");
    window.press("enter");
    assert_eq!(window.label("import-notes"), None);

    import(&mut window, None);
    assert_eq!(names(&mut window).len(), 3);
}

#[gpui_kit::test]
async fn imports_pasted_keys_and_takes_them_out_of_the_clipboard(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let read = |path: PathBuf| fs::read_to_string(path).unwrap();
    let plain = read(key_file(&dir, "me@laptop", "ed25519", ""));
    let protected = read(key_file(&dir, "me@desktop", "rsa", PASSPHRASE));
    let nameless = key_file(&dir, "nameless", "ecdsa", "");
    let status = Command::new("ssh-keygen")
        .args(["-q", "-c", "-C", "", "-f"])
        .arg(&nameless)
        .status();
    assert!(status.unwrap().success());
    let mut window = open(cx).await;

    paste(&mut window, "not a key");
    let unsupported = "This is not an Ed25519, ECDSA or RSA private key in OpenSSH format.";
    assert_eq!(window.problem().as_deref(), Some(unsupported));
    assert_eq!(window.clipboard.text().as_deref(), Some("not a key"));
    window.press("escape");
    assert_eq!(window.form_dialog(), None);

    paste(&mut window, &plain);
    assert_eq!(window.form_dialog(), None);
    assert_eq!(selected(&mut window).as_deref(), Some("me@laptop"));
    assert_eq!(window.clipboard.text(), None);

    paste(&mut window, &protected);
    let title = "Passphrase for the pasted key";
    assert_eq!(window.form_dialog().as_deref(), Some(title));
    window.input(PASSPHRASE);
    window.press("enter");
    assert_eq!(selected(&mut window).as_deref(), Some("me@desktop"));
    assert_eq!(window.clipboard.text(), None);

    // Something else that was copied meanwhile stays.
    paste(&mut window, &protected);
    window.clipboard.copy_elsewhere("something else");
    window.input(PASSPHRASE);
    window.press("enter");
    assert_eq!(window.clipboard.text().as_deref(), Some("something else"));

    paste(&mut window, &read(nameless));
    let expected = ["me@laptop", "me@desktop", "ecdsa-sha2-nistp256"];
    assert_eq!(names(&mut window), expected);
}

/// In whatever order the background works.
#[gpui_kit::test(iterations = 10)]
async fn shows_the_key_that_is_already_there(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let first = key_file(&dir, "first", "ed25519", "");
    let copy = dir.path().join("copy");
    fs::copy(&first, &copy).unwrap();
    let mut window = open(cx).await;
    let note = "copy: this key is already in the vault as “first”.";
    // In the same import as well.
    import(&mut window, Some(vec![first, copy.clone()]));
    assert_eq!(names(&mut window), ["first"]);
    assert_eq!(window.label("import-notes").as_deref(), Some(note));
    generate(&mut window, "second");
    import(&mut window, Some(vec![copy]));
    assert_eq!(names(&mut window), ["first", "second"]);
    assert_eq!(selected(&mut window).as_deref(), Some("first"));
    assert_eq!(window.label("import-notes").as_deref(), Some(note));
}

#[gpui_kit::test]
async fn keeps_the_passphrase_out_of_the_vault_and_the_log(cx: &mut TestAppContext) {
    let log = Log::default();
    let writer = log.clone();
    logging::subscriber("trace", move || writer.clone(), false).init();
    let dir = tempfile::tempdir().unwrap();
    let file = key_file(&dir, "protected", "ed25519", PASSPHRASE);
    let mut window = open(cx).await;
    import(&mut window, Some(vec![file.clone()]));
    for passphrase in ["a wrong passphrase", PASSPHRASE] {
        window.input(passphrase);
        window.press("enter");
    }
    let id = contents(&mut window, |contents| contents.keys[0].id);
    let text = window.vault(|vault, cx| vault.private_key(id, cx)).await;
    let text = text.unwrap();
    // It opens without a passphrase, so nothing had to be kept.
    let key = parse_private_key(text.as_str(), None).unwrap();
    assert_eq!(key.public_key().to_openssh().unwrap(), public_key(&file));
    let secret = text.as_str().lines().nth(1).unwrap();
    tracing::info!("the log works");
    let log = log.text();
    assert!(log.contains("the log works"));
    for hidden in ["passphrase", "protected", secret] {
        assert!(!log.contains(hidden), "{log}");
    }
}

/// A file decides itself how long its passphrase takes.
#[gpui_kit::test]
async fn stays_usable_while_it_tries_a_passphrase(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = key_file(&dir, "slow", "ed25519", PASSPHRASE);
    let mut window = open(cx).await;
    import(&mut window, Some(vec![file]));
    window.input(PASSPHRASE);
    // The background only gets its turn after these.
    window.update(|window, cx| window.press("enter", cx));
    window.update(|window, cx| {
        window.render_frame(cx);
        let progress = window.find("vault-progress");
        assert_eq!(progress.label(), Some("Opening the key…"));
        window.press("escape", cx);
    });
    // What it finds out afterwards does not count any more.
    window.advance_clock(Duration::ZERO);
    assert_eq!(window.form_dialog(), None);
    assert_eq!(names(&mut window), [""; 0]);
}

#[gpui_kit::test]
async fn renames_a_key(cx: &mut TestAppContext) {
    let mut window = open(cx).await;
    generate(&mut window, "work");
    generate(&mut window, "home");
    // The keyboard moves the selection.
    window.focus("new-key");
    window.press("tab");
    window.press("up");
    assert_eq!(selected(&mut window).as_deref(), Some("work"));
    window.press("up");
    assert_eq!(selected(&mut window).as_deref(), Some("work"));

    for (key, name) in [("escape", "work"), ("enter", "work laptop")] {
        window.focus("rename-key");
        window.press("enter");
        assert_eq!(window.form_dialog().as_deref(), Some("Rename “work”"));
        window.press("end");
        window.input(" laptop");
        window.press(key);
        assert_eq!(window.form_dialog(), None);
        assert_eq!(names(&mut window), [name, "home"]);
    }
    assert_eq!(selected(&mut window).as_deref(), Some("work laptop"));
}

fn login(key: Option<KeyId>) -> Login {
    Login {
        user: "dev".to_owned(),
        key,
        password: None::<SealedSecret>,
    }
}

fn host(name: &str, login: HostLogin) -> Host {
    Host {
        id: HostId::random(),
        name: name.to_owned(),
        address: "192.0.2.1".to_owned(),
        port: 22,
        login,
        forwarded_keys: Vec::new(),
        group: None,
        tags: Vec::new(),
        notes: String::new(),
        jump_host: None,
        last_used: None,
        deleted_at: None,
    }
}

/// The number of Hosts that the list shows for each key.
fn host_counts(window: &mut Window) -> Vec<String> {
    let mut cells = window.elements(Role::Label);
    cells.retain(|cell| cell.path().last() == Some(&"hosts".into()));
    let cells = cells.into_iter();
    cells.map(|cell| cell.label().unwrap().to_owned()).collect()
}

#[gpui_kit::test]
async fn names_what_uses_a_key_before_deleting_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = key_file(&dir, "used", "ed25519", "");
    let mut window = open(cx).await;
    import(&mut window, Some(vec![file.clone()]));
    generate(&mut window, "unused");
    let id = contents(&mut window, |contents| contents.keys[0].id);
    let identity = |name: &str| Identity {
        id: IdentityId::random(),
        name: name.to_owned(),
        login: login(Some(id)),
        deleted_at: None,
    };
    let admin = identity("admin");
    let mut former = identity("former");
    former.deleted_at = Some(SystemTime::now());
    let mut forwards = host("forwards", HostLogin::Own(login(None)));
    forwards.forwarded_keys.push(id);
    let mut deleted = host("deleted", HostLogin::Own(login(Some(id))));
    deleted.deleted_at = Some(SystemTime::now());
    let hosts = [
        host("logs-in", HostLogin::Own(login(Some(id)))),
        host("shares", HostLogin::Identity(admin.id)),
        host("unrelated", HostLogin::Own(login(None))),
        forwards,
        deleted,
    ];
    window.vault(|vault, cx| {
        let add = move |contents: &mut Contents| {
            contents.hosts.extend(hosts);
            contents.identities.extend([admin, former]);
        };
        vault.change(add, cx).detach();
    });
    window.advance_clock(Duration::ZERO);
    assert_eq!(host_counts(&mut window), ["3", "0"]);

    window.focus("delete-key");
    window.press("enter");
    assert_eq!(window.dialogs(), ["Delete “unused”?"]);
    assert_eq!(window.label("key-users"), None);
    // The keyboard starts at the button that changes nothing.
    window.press("enter");
    assert_eq!(names(&mut window), ["used", "unused"]);

    window.focus("new-key");
    window.press("tab");
    window.press("up");
    window.focus("delete-key");
    window.press("enter");
    assert_eq!(window.dialogs(), ["Delete “used”?"]);
    let users = "Hosts: logs-in, shares, forwards\nIdentities: admin";
    assert_eq!(window.label("key-users").as_deref(), Some(users));
    window.focus("confirm-delete-key");
    window.press("enter");
    assert_eq!(names(&mut window), ["unused"]);
    assert_eq!(window.dialogs(), [""; 0]);
    assert!(window.is_there("no-key-selected"));
    contents(&mut window, |contents| {
        assert_eq!(contents.keys.len(), 2);
        assert!(contents.keys[0].deleted_at.is_some());
        // Restoring it is enough to bring them back.
        assert_eq!(contents.hosts[0].login, HostLogin::Own(login(Some(id))));
    });

    // The same key again brings back the old one.
    import(&mut window, Some(vec![file]));
    assert_eq!(names(&mut window), ["used", "unused"]);
    assert_eq!(selected(&mut window).as_deref(), Some("used"));
    contents(&mut window, |contents| assert_eq!(contents.keys[0].id, id));
    assert_eq!(window.label("import-notes"), None);
}

#[gpui_kit::test]
async fn leaves_nothing_of_a_form_or_an_import_when_it_locks(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let plain = key_file(&dir, "plain", "ed25519", "");
    let protected = key_file(&dir, "protected", "ed25519", PASSPHRASE);
    let missing = dir.path().join("missing");
    let text = fs::read_to_string(&plain).unwrap();
    let protected_text = fs::read_to_string(&protected).unwrap();
    let mut window = open(cx).await;
    generate(&mut window, "existing");
    window.connect_screen_reader();
    let preparations: [&dyn Fn(&mut Window); 8] = [
        &|window| {
            window.focus("new-key");
            window.press("enter");
            window.input("half a name");
        },
        &|window| {
            window.focus("rename-key");
            window.press("enter");
            window.input("half a name");
        },
        &|window| {
            window.focus("delete-key");
            window.press("enter");
        },
        &|window| {
            window.focus("paste-key");
            window.press("enter");
            window.copy_elsewhere_and_paste(&text);
        },
        // While the pasted text is read.
        &|window| {
            window.focus("paste-key");
            window.press("enter");
            window.copy_elsewhere_and_paste(&protected_text);
            window.update(|window, cx| window.press("enter", cx));
        },
        // The system still shows its dialog.
        &|window| {
            window.focus("import-files");
            window.press("enter");
        },
        &|window| {
            // It also has something to say about the first one.
            import(
                window,
                Some(vec![missing.clone(), protected.clone(), plain.clone()]),
            );
            window.input(PASSPHRASE);
        },
        // While the passphrase is tried.
        &|window| {
            import(window, Some(vec![protected.clone(), plain.clone()]));
            window.input(PASSPHRASE);
            window.update(|window, cx| window.press("enter", cx));
        },
    ];
    for (index, prepare) in preparations.into_iter().enumerate() {
        prepare(&mut window);
        window.vault(|vault, cx| vault.lock(cx));
        window.assert_only_the_lock_screen_is_there();
        let tree = window.accessibility_tree();
        for hidden in ["half a name", "PRIVATE KEY", "protected", "existing"] {
            assert!(!tree.contains(hidden), "{index}: {tree}");
        }
        if index == 5 {
            window.choose_files(Some(vec![plain.clone(), protected.clone()]));
        }
        window.advance_clock(Duration::ZERO);
        window.assert_only_the_lock_screen_is_there();
        window.unlock();
        window.advance_clock(Duration::ZERO);
        assert_eq!(names(&mut window), ["existing"], "{index}");
        assert_eq!(window.form_dialog(), None);
        assert_eq!(window.dialogs(), [""; 0]);
        assert_eq!(window.label("import-notes"), None);
    }
    // The next import works all the same.
    import(&mut window, Some(vec![plain]));
    assert_eq!(names(&mut window), ["existing", "plain"]);
}

#[gpui_kit::test]
async fn fits_into_the_smallest_window(cx: &mut TestAppContext) {
    let mut window = open(cx).await;
    window.resize(880., 540.);
    window.update(|window, _| {
        let heading = window.find("keys-heading").bounds();
        let first = window.find("import-files").bounds();
        let last = window.find("new-key").bounds();
        assert!(first.left() > heading.right());
        assert!(last.right() < window.find("side-panel").bounds().left());
    });
}

#[cfg(unix)]
#[gpui_kit::test]
async fn keeps_the_clipboard_if_a_pasted_key_cannot_be_saved(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let files = tempfile::tempdir().unwrap();
    let text = fs::read_to_string(key_file(&files, "plain", "ed25519", "")).unwrap();
    let dir = data_dir_with_vault();
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    window.click_area("Keys");
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o500)).unwrap();
    paste(&mut window, &text);
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    assert!(window.is_there("unsaved-notice"));
    assert_eq!(names(&mut window), [""; 0]);
    assert_eq!(window.clipboard.text(), Some(text));
}

/// Otherwise the keyboard would go to what the command shows behind the form.
#[gpui_kit::test]
async fn lets_no_command_lead_away_from_an_open_form(cx: &mut TestAppContext) {
    let mut window = open(cx).await;
    window.focus("new-key");
    window.press("enter");
    window.toggle_palette();
    assert_eq!(window.palette(), None);
    window.input("typed on");
    window.press("enter");
    assert_eq!(names(&mut window), ["typed on"]);
    window.toggle_palette();
    assert!(window.palette().is_some());
}

fn change_password(window: &mut Window) {
    window.vault(|vault, cx| {
        let password = |text| Password::new(text).unwrap();
        let new = password("another invented password");
        vault.change_password(password(PASSWORD), new, cx).detach();
    });
    window.advance_clock(Duration::ZERO);
    assert!(window.is_there("recovery-code"));
}

/// Nothing may lie above the code, which the user can only see now.
#[gpui_kit::test]
async fn ends_an_import_when_a_new_recovery_code_is_shown(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let files = ["one", "two"].map(|name| key_file(&dir, name, "ed25519", PASSPHRASE));
    let plain = key_file(&dir, "plain", "ed25519", "");
    let mut window = open(cx).await;
    import(&mut window, Some(files.to_vec()));
    change_password(&mut window);
    assert_eq!(window.form_dialog(), None);
    window.close();
    cx.update(|cx| cx.clear_key_bindings());

    // The dialog of the system is still open when the code comes.
    let mut window = open(cx).await;
    window.focus("import-files");
    window.press("enter");
    change_password(&mut window);
    window.choose_files(Some([&[plain], &files[..]].concat()));
    assert_eq!(window.form_dialog(), None);
    assert!(window.is_there("recovery-code"));
    contents(&mut window, |contents| assert_eq!(contents.keys, []));
}

#[gpui_kit::test]
async fn waits_with_an_import_until_no_other_dialog_is_open(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = key_file(&dir, "protected", "ed25519", PASSPHRASE);
    let mut window = open(cx).await;
    window.focus("import-files");
    window.press("enter");
    window.toggle_palette();
    window.choose_files(Some(vec![file]));
    assert!(!window.is_there("submit-form"));
    assert!(window.palette().is_some());
    window.press("escape");
    let title = "Passphrase for “protected”";
    assert_eq!(window.form_dialog().as_deref(), Some(title));
}

/// The window takes the other dialog away together with everything else.
#[gpui_kit::test]
async fn ends_an_import_that_waits_when_a_new_recovery_code_is_shown(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let files = [
        key_file(&dir, "plain", "ed25519", ""),
        key_file(&dir, "protected", "ed25519", PASSPHRASE),
    ];
    let others: [fn(&mut Window); 4] = [
        |window| window.toggle_palette(),
        |window| window.click("new-key"),
        |window| window.click("rename-key"),
        |window| window.click("delete-key"),
    ];
    for open_other in others {
        let mut window = open(cx).await;
        generate(&mut window, "existing");
        window.focus("import-files");
        window.press("enter");
        open_other(&mut window);
        window.choose_files(Some(files.to_vec()));
        change_password(&mut window);
        confirm_recovery_code(&mut window);
        let note = "The import has stopped. Import what is missing again.";
        assert_eq!(window.label("import-notes").as_deref(), Some(note));
        assert_eq!(window.form_dialog(), None);

        // It does not come back when another dialog is closed.
        window.click("new-key");
        window.press("escape");
        assert_eq!(window.form_dialog(), None);
        assert_eq!(names(&mut window), ["existing"]);
        import(&mut window, Some(files.to_vec()));
        let title = "Passphrase for “protected”";
        assert_eq!(window.form_dialog().as_deref(), Some(title));
        window.close();
        cx.update(|cx| cx.clear_key_bindings());
    }
}

#[gpui_kit::test]
async fn offers_no_other_import_while_files_are_chosen(cx: &mut TestAppContext) {
    let mut window = open(cx).await;
    let disabled = |window: &mut Window| {
        window.draw();
        window.update(|window, _| {
            ["import-files", "paste-key"].map(|id| window.find(id).disabled() == Some(true))
        })
    };
    assert_eq!(disabled(&mut window), [false, false]);
    window.focus("import-files");
    window.press("enter");
    assert_eq!(disabled(&mut window), [true, true]);
    window.choose_files(None);
    assert_eq!(disabled(&mut window), [false, false]);
    // The keyboard is still there.
    window.press("enter");
    assert_eq!(disabled(&mut window), [true, true]);
}

#[cfg(unix)]
#[gpui_kit::test]
async fn names_every_file_that_is_not_saved(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let files = tempfile::tempdir().unwrap();
    let lost = key_file(&files, "lost", "ed25519", "");
    let saved = key_file(&files, "saved", "ed25519", PASSPHRASE);
    let dir = data_dir_with_vault();
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    window.click_area("Keys");
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o500)).unwrap();
    import(&mut window, Some(vec![lost, saved]));
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    window.input(PASSPHRASE);
    window.press("enter");
    assert_eq!(names(&mut window), ["saved"]);
    let note = "lost: not saved. The vault cannot be written: permission denied.";
    assert_eq!(window.label("import-notes").as_deref(), Some(note));
}
