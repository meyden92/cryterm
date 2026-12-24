//! Files of Hosts that other programs on this device edit.

mod support;

use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use cryterm_files_testing::FileHost;
use gpui_kit::TestAppContext;
use support::{
    files::{RIGHT, names, show_with_host, target},
    session::{Window, data_dir_with_hosts},
};
use tempfile::TempDir;

const PASSWORD: &str = "invented password of the host";
const CHANGED: &str = "nginx.conf on atlas has changed.";

/// What is on the Host.
fn folder() -> TempDir {
    let folder = tempfile::tempdir().unwrap();
    fs::write(folder.path().join("nginx.conf"), "old").unwrap();
    folder
}

/// Shows the files of the Host on the right, and an empty folder on the left.
async fn open<'a>(host: &FileHost, cx: &'a mut TestAppContext) -> Window<'a> {
    let empty = tempfile::tempdir().unwrap();
    show_with_host(empty.path(), host, PASSWORD, cx).await
}

/// With a double click. Returns where the other program finds it.
#[track_caller]
fn edit(window: &mut Window, file: &str) -> PathBuf {
    let before = window.opened_file();
    window.open_file(RIGHT, file);
    window.wait_until("the file is open", |window| window.opened_file() != before);
    window.opened_file().unwrap()
}

/// Saves it as many programs do.
fn replace(file: &Path, content: &str) {
    let new = file.with_extension("new");
    fs::write(&new, content).unwrap();
    fs::rename(new, file).unwrap();
}

fn read(folder: &TempDir, name: &str) -> String {
    fs::read_to_string(folder.path().join(name)).unwrap()
}

#[track_caller]
fn wait_for_content(window: &mut Window, folder: &TempDir, name: &str, expected: &str) {
    window.wait_until(&format!("{name} is on the host"), |_| {
        fs::read_to_string(folder.path().join(name)).is_ok_and(|content| content == expected)
    });
}

#[gpui_kit::test]
async fn uploads_what_another_program_saves(cx: &mut TestAppContext) {
    let folder = folder();
    let host = FileHost::start(folder.path(), PASSWORD);
    host.set_mode("/nginx.conf", 0o640);
    let mut window = open(&host, cx).await;
    let file = edit(&mut window, "nginx.conf");
    assert_eq!(file.file_name().unwrap(), "nginx.conf");
    assert_eq!(fs::read_to_string(&file).unwrap(), "old");
    assert_eq!(window.open_files(), ["nginx.conf, On atlas, Open"]);
    assert_eq!(window.changed_files(), Vec::<String>::new());

    fs::write(&file, "first").unwrap();
    window.wait_for_changed_files(&[CHANGED]);
    assert_eq!(read(&folder, "nginx.conf"), "old");
    window.click_in_changed_file(0, "Upload");
    wait_for_content(&mut window, &folder, "nginx.conf", "first");
    window.wait_until("it is uploaded", |window| {
        window.open_files() == ["nginx.conf, On atlas, Open"]
    });
    assert_eq!(host.mode("/nginx.conf"), 0o640);
    assert_eq!(window.changed_files(), Vec::<String>::new());

    replace(&file, "second one");
    window.wait_for_changed_files(&[CHANGED]);
    window.click_in_changed_file(0, "Not now");
    assert_eq!(window.changed_files(), Vec::<String>::new());
    window.watch(Duration::from_secs(3));
    assert_eq!(window.changed_files(), Vec::<String>::new());
    replace(&file, "the third one");
    window.wait_for_changed_files(&[CHANGED]);
    window.click_in_open_file(0, "Upload");
    wait_for_content(&mut window, &folder, "nginx.conf", "the third one");
    assert_eq!(names(folder.path()), ["nginx.conf"]);
}

#[gpui_kit::test]
async fn deletes_the_file_when_the_user_is_done(cx: &mut TestAppContext) {
    let folder = folder();
    let host = FileHost::start(folder.path(), PASSWORD);
    let mut window = open(&host, cx).await;
    let file = edit(&mut window, "nginx.conf");
    // The same file again only shows the program again.
    window.open_file(RIGHT, "nginx.conf");
    assert_eq!(window.open_files().len(), 1);
    window.click_in_open_file(0, "Done");
    assert_eq!(window.open_files(), Vec::<String>::new());
    assert!(!file.parent().unwrap().exists());

    let file = edit(&mut window, "nginx.conf");
    fs::write(&file, "changed").unwrap();
    // Before CryTerm has looked at the file again.
    window.click_in_open_file(0, "Done");
    assert_eq!(window.dialogs(), ["Discard your changes to “nginx.conf”?"]);
    window.press("enter");
    assert_eq!(fs::read_to_string(&file).unwrap(), "changed");
    window.click_in_open_file(0, "Done");
    window.click("discard-changes");
    assert!(!file.exists());
    assert_eq!(read(&folder, "nginx.conf"), "old");
}

#[gpui_kit::test]
async fn asks_when_somebody_else_has_changed_the_file(cx: &mut TestAppContext) {
    let folder = folder();
    let host = FileHost::start(folder.path(), PASSWORD);
    let mut window = open(&host, cx).await;
    let file = edit(&mut window, "nginx.conf");
    fs::write(folder.path().join("nginx.conf"), "of somebody else").unwrap();
    fs::write(&file, "mine").unwrap();
    window.wait_for_changed_files(&[CHANGED]);
    window.click_in_changed_file(0, "Upload");
    let changed = "“nginx.conf” has changed on atlas as well";
    window.wait_until("it asks", |window| window.dialogs() == [changed]);
    window.press("escape");
    assert_eq!(window.dialogs(), Vec::<String>::new());
    assert_eq!(window.changed_files(), Vec::<String>::new());
    assert_eq!(read(&folder, "nginx.conf"), "of somebody else");

    window.click_in_open_file(0, "Upload");
    window.wait_until("it asks", |window| window.dialogs() == [changed]);
    window.click("keep-both-on-host");
    wait_for_content(&mut window, &folder, "nginx (2).conf", "mine");
    assert_eq!(read(&folder, "nginx.conf"), "of somebody else");
    let is_uploaded = |window: &mut Window| {
        // There is more to do for it than the content.
        window.open_files() == ["nginx (2).conf, On atlas, Open"]
    };
    window.wait_until("it belongs to the new file", is_uploaded);
    window.wait_for_files(RIGHT, &["nginx (2).conf", "nginx.conf"]);

    fs::write(folder.path().join("nginx (2).conf"), "of somebody").unwrap();
    fs::write(&file, "mine again").unwrap();
    window.wait_for_changed_files(&["nginx (2).conf on atlas has changed."]);
    window.click_in_changed_file(0, "Upload");
    window.wait_until("it asks", |window| !window.dialogs().is_empty());
    window.click("replace-on-host");
    wait_for_content(&mut window, &folder, "nginx (2).conf", "mine again");
    window.wait_until("the upload is over", is_uploaded);

    fs::remove_file(folder.path().join("nginx (2).conf")).unwrap();
    fs::write(&file, "mine forever").unwrap();
    window.wait_for_changed_files(&["nginx (2).conf on atlas has changed."]);
    window.click_in_changed_file(0, "Upload");
    window.wait_until("it asks", |window| {
        window.dialogs() == ["“nginx (2).conf” is not on atlas any more"]
    });
    window.click("replace-on-host");
    wait_for_content(&mut window, &folder, "nginx (2).conf", "mine forever");
}

#[gpui_kit::test]
async fn keeps_a_change_that_the_host_does_not_take(cx: &mut TestAppContext) {
    let folder = folder();
    let host = FileHost::start(folder.path(), PASSWORD);
    let mut window = open(&host, cx).await;
    let file = edit(&mut window, "nginx.conf");
    fs::write(&file, "mine").unwrap();
    window.wait_for_changed_files(&[CHANGED]);
    host.refuse("/nginx.conf");
    window.click_in_changed_file(0, "Upload");
    window.wait_until("it says why not", |window| {
        let bars = window.changed_files();
        bars.len() == 1 && bars[0].starts_with("nginx.conf was not uploaded to atlas. ")
    });
    let saved = tempfile::tempdir().unwrap();
    window.click_in_open_file(0, "Save as…");
    window.choose_new_file(Some(saved.path().join("copy")));
    window.wait_until("it is saved", |_| saved.path().join("copy").exists());
    assert_eq!(read(&saved, "copy"), "mine");
    assert_eq!(fs::read_to_string(&file).unwrap(), "mine");
}

#[gpui_kit::test]
async fn connects_again_for_an_upload(cx: &mut TestAppContext) {
    let folder = folder();
    let host = FileHost::start(folder.path(), PASSWORD);
    let mut window = open(&host, cx).await;
    let file = edit(&mut window, "nginx.conf");
    host.hang_up();
    window.wait_until("the connection is over", |window| {
        window.is_there("connect-files")
    });
    fs::write(&file, "mine").unwrap();
    window.wait_for_changed_files(&[CHANGED]);
    window.click_in_changed_file(0, "Upload");
    window.wait_until("the password is asked for", |window| {
        window.form_dialog().is_some()
    });
    window.press("escape");
    window.wait_until("it is not uploaded", |window| {
        window.open_files()[0].contains("Not uploaded. ")
    });
    window.click_in_open_file(0, "Upload");
    window.log_in_again(PASSWORD);
    wait_for_content(&mut window, &folder, "nginx.conf", "mine");
}

#[gpui_kit::test]
async fn asks_in_every_tab_but_not_on_the_lock_screen(cx: &mut TestAppContext) {
    let folder = folder();
    let host = FileHost::start(folder.path(), PASSWORD);
    let mut window = open(&host, cx).await;
    window.sessions(|sessions, _, _| {
        sessions.set_local_shell(vec![match cfg!(windows) {
            true => "cmd.exe".into(),
            false => "/bin/sh".into(),
        }]);
    });
    let file = edit(&mut window, "nginx.conf");
    window.press_keys(("cmd-t", "ctrl-shift-t"));
    window.wait_until("the shell has the keyboard", |window| {
        window.terminal_focused() == Some(true)
    });
    fs::write(&file, "mine").unwrap();
    window.wait_for_changed_files(&[CHANGED]);
    assert_eq!(window.terminal_focused(), Some(true));
    window.input("abc");
    window.wait_until("the shell gets the keys", |window| {
        window.active_screen().contains("abc")
    });

    window.press_lock();
    window.assert_only_the_lock_screen_is_there();
    assert_eq!(window.changed_files(), Vec::<String>::new());
    window.unlock();
    window.wait_for_changed_files(&[CHANGED]);
    window.click_in_changed_file(0, "Upload");
    wait_for_content(&mut window, &folder, "nginx.conf", "mine");
    assert_eq!(window.terminal_focused(), Some(true));
}

#[gpui_kit::test]
async fn shows_one_bar_for_many_changed_files(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    for name in ["a", "b", "c", "d"] {
        fs::write(folder.path().join(name), name).unwrap();
    }
    let host = FileHost::start(folder.path(), PASSWORD);
    let mut window = open(&host, cx).await;
    for name in ["a", "b", "c", "d"] {
        let file = edit(&mut window, name);
        fs::write(file, "changed").unwrap();
    }
    window.click_area("Hosts");
    window.wait_until("there is one bar", |window| {
        window.label("changed-files").as_deref() == Some("4 open files have changed.")
    });
    assert_eq!(window.changed_files(), Vec::<String>::new());
    window.click("show-changed-files");
    assert_eq!(window.shown_area(), "Files");
    window.click_in_open_file(0, "Upload");
    window.wait_until("there is one for each", |window| {
        window.changed_files().len() == 3
    });
}

/// Every file in the folder of the Working Copies, without those that lock it.
fn on_this_device(data_dir: &TempDir) -> Vec<PathBuf> {
    let folders = |path: PathBuf| {
        let entries = fs::read_dir(path).into_iter().flatten();
        let paths = entries.map(|entry| entry.unwrap().path());
        paths.filter(|path| path.is_dir()).collect::<Vec<_>>()
    };
    let numbered = folders(data_dir.path().join("working-copies"));
    let copies = numbered.into_iter().flat_map(folders);
    let files = copies.flat_map(|copy| fs::read_dir(copy).unwrap());
    files.map(|file| file.unwrap().path()).collect()
}

/// Opens the Vault in this folder and shows the files of the Host.
async fn start<'a>(data_dir: &TempDir, cx: &'a mut TestAppContext) -> Window<'a> {
    cx.update(|cx| cx.clear_key_bindings());
    let mut window = Window::start(data_dir.path(), cx).await;
    window.unlock();
    window.click_area("Files");
    window
}

#[gpui_kit::test]
async fn deletes_all_files_when_it_ends(cx: &mut TestAppContext) {
    let folder = folder();
    let host = FileHost::start(folder.path(), PASSWORD);
    let data_dir = data_dir_with_hosts(vec![target(&host, "atlas")]);
    let mut window = start(&data_dir, cx).await;
    window.show_atlas(PASSWORD);
    edit(&mut window, "nginx.conf");
    assert_eq!(on_this_device(&data_dir).len(), 1);
    window.press_quit();
    assert!(!window.is_open());
    assert_eq!(on_this_device(&data_dir), Vec::<PathBuf>::new());

    let mut window = start(&data_dir, cx).await;
    window.connect_screen_reader();
    assert_eq!(window.label("leftovers"), None);
    window.show_place(RIGHT, "atlas");
    window.log_in_again(PASSWORD);
    window.wait_for_files(RIGHT, &["nginx.conf"]);
    let file = edit(&mut window, "nginx.conf");
    fs::write(&file, "mine").unwrap();
    window.press_quit();
    assert_eq!(window.dialogs(), ["Quit CryTerm?"]);
    let text = "1 file has changes that were not uploaded. Quitting deletes them.";
    assert!(window.accessibility_tree().contains(text));
    window.press("escape");
    assert_eq!(fs::read_to_string(&file).unwrap(), "mine");
    window.wait_for_changed_files(&[CHANGED]);
    window.press_quit();
    window.click("close-sessions");
    assert!(!window.is_open());
    assert_eq!(on_this_device(&data_dir), Vec::<PathBuf>::new());
    assert_eq!(read(&folder, "nginx.conf"), "old");
}

#[gpui_kit::test]
async fn finishes_an_upload_before_it_ends(cx: &mut TestAppContext) {
    let folder = folder();
    let host = FileHost::start(folder.path(), PASSWORD);
    let mut window = open(&host, cx).await;
    let file = edit(&mut window, "nginx.conf");
    fs::write(&file, "mine").unwrap();
    window.wait_for_changed_files(&[CHANGED]);
    host.delay(Duration::from_millis(50));
    window.click_in_changed_file(0, "Upload");
    window.press_quit();
    window.click("close-sessions");
    window.wait_until("the window is closed", |window| !window.is_open());
    assert_eq!(read(&folder, "nginx.conf"), "mine");
    assert!(!file.exists());
}

#[gpui_kit::test]
async fn keeps_what_is_saved_while_it_ends(cx: &mut TestAppContext) {
    let folder = folder();
    fs::write(folder.path().join("hosts"), "old").unwrap();
    let host = FileHost::start(folder.path(), PASSWORD);
    let mut window = open(&host, cx).await;
    let files = ["hosts", "nginx.conf"].map(|name| edit(&mut window, name));
    for file in &files {
        fs::write(file, "mine").unwrap();
    }
    window.wait_until("both have changed", |window| {
        window.changed_files().len() == 2
    });
    host.delay(Duration::from_millis(100));
    let bars = window.changed_files();
    let index = bars.iter().position(|bar| bar == CHANGED).unwrap();
    window.click_in_changed_file(index, "Upload");
    window.press_quit();
    window.click("close-sessions");
    assert!(window.is_open());
    fs::write(&files[0], "saved later").unwrap();
    window.wait_until("the window is closed", |window| !window.is_open());
    assert_eq!(read(&folder, "nginx.conf"), "mine");
    assert_eq!(fs::read_to_string(&files[0]).unwrap(), "saved later");
    assert!(!files[1].exists());
}

#[gpui_kit::test]
async fn offers_what_is_left_from_last_time(cx: &mut TestAppContext) {
    let folder = folder();
    let host = FileHost::start(folder.path(), PASSWORD);
    let data_dir = data_dir_with_hosts(vec![target(&host, "atlas")]);
    let copies = data_dir.path().join("working-copies");
    for file in ["1/one/hosts", "1/two/nginx.conf"] {
        let file = copies.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "of last time").unwrap();
    }
    cx.update(|cx| cx.clear_key_bindings());
    let mut window = Window::start(data_dir.path(), cx).await;
    window.assert_only_the_lock_screen_is_there();
    window.unlock();
    let text = "2 files from last time are still on this device and may hold changes that were \
                not uploaded.";
    assert_eq!(window.label("leftovers").as_deref(), Some(text));
    window.click("show-leftovers");
    assert_eq!(window.opened_file(), Some(copies));
    window.click("dismiss-leftovers");
    assert_eq!(window.label("leftovers"), None);
    window.press_quit();
    assert!(!window.is_open());
    assert_eq!(on_this_device(&data_dir).len(), 2);

    let mut window = start(&data_dir, cx).await;
    assert_eq!(window.label("leftovers").as_deref(), Some(text));
    window.show_atlas(PASSWORD);
    let file = edit(&mut window, "nginx.conf");
    window.click("delete-leftovers");
    assert_eq!(window.label("leftovers"), None);
    assert_eq!(on_this_device(&data_dir), [file]);
}

/// The system ends the app without waiting for an answer.
#[gpui_kit::test]
async fn keeps_only_changed_files_when_nobody_was_asked(cx: &mut TestAppContext) {
    let folder = folder();
    fs::write(folder.path().join("hosts"), "old").unwrap();
    let host = FileHost::start(folder.path(), PASSWORD);
    let data_dir = data_dir_with_hosts(vec![target(&host, "atlas")]);
    let mut window = start(&data_dir, cx).await;
    window.show_atlas(PASSWORD);
    edit(&mut window, "hosts");
    let file = edit(&mut window, "nginx.conf");
    fs::write(&file, "mine").unwrap();
    window.quit();
    assert_eq!(on_this_device(&data_dir), [file]);
}

#[gpui_kit::test]
async fn keeps_only_changed_files_when_the_vault_is_gone(cx: &mut TestAppContext) {
    let folder = folder();
    fs::write(folder.path().join("hosts"), "old").unwrap();
    let host = FileHost::start(folder.path(), PASSWORD);
    let data_dir = data_dir_with_hosts(vec![target(&host, "atlas")]);
    let mut window = start(&data_dir, cx).await;
    window.show_atlas(PASSWORD);
    edit(&mut window, "hosts");
    let file = edit(&mut window, "nginx.conf");
    fs::write(&file, "mine").unwrap();
    window.vault(|vault, cx| vault.start_over(cx).detach());
    window.wait_until("only the changed one is left", |_| {
        on_this_device(&data_dir) == [file.clone()]
    });
}

/// "Open with…" and the programs that belong to a type of file.
#[cfg(target_os = "linux")]
mod programs {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    /// Writes down how many arguments it gets, and the first one.
    fn program(folder: &TempDir, name: &str, end: &str) -> PathBuf {
        let program = folder.path().join(name);
        let script = format!("#!/bin/sh\nprintf '%s %s' $# \"$1\" > \"$0.told\"\n{end}");
        fs::write(&program, script).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        program
    }

    /// Waits until the program has run once more. Returns which file it has got.
    fn told(window: &mut Window, program: &Path) -> PathBuf {
        let told = PathBuf::from(format!("{}.told", program.display()));
        window.wait_until("the program has started", |_| {
            fs::read_to_string(&told).is_ok_and(|told| !told.is_empty())
        });
        let text = fs::read_to_string(&told).unwrap();
        fs::remove_file(told).unwrap();
        text.strip_prefix("1 ").unwrap().into()
    }

    #[gpui_kit::test]
    async fn never_runs_a_file_but_opens_it_with_a_program(cx: &mut TestAppContext) {
        const SCRIPT: &str = "run $(me) 'now' & then.sh";
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join(SCRIPT), "script").unwrap();
        fs::write(folder.path().join("other.SH"), "other").unwrap();
        let tools = tempfile::tempdir().unwrap();
        let editor = program(&tools, "my editor", "");
        let host = FileHost::start(folder.path(), PASSWORD);
        let data_dir = data_dir_with_hosts(vec![target(&host, "atlas")]);
        let mut window = start(&data_dir, cx).await;
        window.show_atlas(PASSWORD);
        window.open_file(RIGHT, SCRIPT);
        window.choose_file(None);
        assert_eq!(on_this_device(&data_dir), Vec::<PathBuf>::new());

        window.open_file(RIGHT, SCRIPT);
        window.choose_file(Some(editor.clone()));
        let file = told(&mut window, &editor);
        assert_eq!(on_this_device(&data_dir), std::slice::from_ref(&file));
        assert_eq!(file.file_name().unwrap(), SCRIPT);
        assert_eq!(fs::read_to_string(&file).unwrap(), "script");
        assert_eq!(window.opened_file(), None);
        window.press_quit();
        assert!(!window.is_open());

        let mut window = start(&data_dir, cx).await;
        window.show_place(RIGHT, "atlas");
        window.log_in_again(PASSWORD);
        window.wait_for_files(RIGHT, &["other.SH", SCRIPT]);
        window.open_file(RIGHT, "other.SH");
        assert!(!window.asks_for_files());
        let file = told(&mut window, &editor);
        assert_eq!(fs::read_to_string(&file).unwrap(), "other");

        fs::remove_file(&editor).unwrap();
        window.open_file(RIGHT, SCRIPT);
        assert!(window.asks_for_files());
        window.choose_file(None);
    }

    #[gpui_kit::test]
    async fn opens_a_file_with_another_program(cx: &mut TestAppContext) {
        let folder = folder();
        let tools = tempfile::tempdir().unwrap();
        let broken = program(&tools, "broken", "exit 3");
        let host = FileHost::start(folder.path(), PASSWORD);
        let mut window = open(&host, cx).await;
        window.choose_for_file(RIGHT, "nginx.conf", "Open with…");
        window.choose_file(Some(broken.clone()));
        told(&mut window, &broken);
        window.wait_until("it says that the program does not work", |window| {
            let shown = "nginx.conf, On atlas, Not shown. The program has ended with an error \
                         at once.";
            window.open_files() == [shown]
        });

        // Nothing opens once the Vault has locked.
        window.click_in_open_file(0, "Done");
        window.choose_for_file(RIGHT, "nginx.conf", "Open with…");
        window.press_lock();
        window.choose_file(Some(broken));
        window.unlock();
        assert_eq!(window.open_files(), Vec::<String>::new());
    }
}
