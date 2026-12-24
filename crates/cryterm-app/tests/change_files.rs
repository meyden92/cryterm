//! Creating, renaming, moving and deleting files in the Area "Files".

mod support;

use std::{fs, path::Path, time::Duration};

use cryterm_app::TrashForTests;
use cryterm_files_testing::FileHost;
use gpui_kit::{Role, TestAppContext};
use support::{
    files::{LEFT, RIGHT, names, show_folders, show_with_host},
    session::Window,
};
use tempfile::TempDir;

const PASSWORD: &str = "invented password of the host";

fn folder() -> TempDir {
    let folder = tempfile::tempdir().unwrap();
    fs::create_dir(folder.path().join("docs")).unwrap();
    fs::write(folder.path().join("docs/inner"), "").unwrap();
    fs::write(folder.path().join("apple.txt"), "apple").unwrap();
    fs::write(folder.path().join("berry.txt"), "berry").unwrap();
    folder
}

const FILES: [&str; 3] = ["docs", "apple.txt", "berry.txt"];

const DELETE: &str = if cfg!(target_os = "macos") {
    "cmd-backspace"
} else {
    "delete"
};

/// Replaces the name in the field.
fn type_name(window: &mut Window, name: &str) {
    window.wait_until("a name is asked for", |window| window.is_there("new-name"));
    window.press("secondary-a");
    window.input(name);
    window.press("enter");
}

fn notice(window: &mut Window) -> Option<String> {
    window.label("files-notice")
}

#[gpui_kit::test]
async fn changes_the_files_of_this_device_in_both_halves(cx: &mut TestAppContext) {
    let folder = folder();
    let mut window = show_folders(folder.path(), folder.path(), cx).await;
    changes_files(&mut window, folder.path());
}

#[gpui_kit::test]
async fn changes_the_files_of_a_host(cx: &mut TestAppContext) {
    let folder = folder();
    let host = FileHost::start(folder.path(), PASSWORD);
    let other = tempfile::tempdir().unwrap();
    let mut window = show_with_host(other.path(), &host, PASSWORD, cx).await;
    window.show_place(LEFT, "atlas");
    changes_files(&mut window, folder.path());
}

/// Does so in the right half, while the left one shows the same folder.
#[track_caller]
fn changes_files(window: &mut Window, folder: &Path) {
    window.wait_for_files(LEFT, &FILES);
    window.wait_for_files(RIGHT, &FILES);
    window.choose_for_half(RIGHT, "New folder");
    type_name(window, "empty");
    window.wait_until("it is selected", |window| {
        window.selected_files(RIGHT) == ["empty"]
    });
    window.wait_for_files(LEFT, &["docs", "empty", "apple.txt", "berry.txt"]);
    assert!(folder.join("empty").is_dir());
    window.choose_for_half(RIGHT, "New file");
    type_name(window, "cherry");
    window.wait_for_files(LEFT, &["docs", "empty", "apple.txt", "berry.txt", "cherry"]);
    assert_eq!(fs::read(folder.join("cherry")).unwrap(), b"");

    // Only the name is selected and not what comes after the dot.
    window.click_file(RIGHT, "apple.txt");
    window.press("f2");
    window.input("pear");
    window.press("enter");
    window.wait_for_files(LEFT, &["docs", "empty", "berry.txt", "cherry", "pear.txt"]);
    window.wait_until("it is selected", |window| {
        window.selected_files(RIGHT) == ["pear.txt"]
    });
    window.choose_for_file(RIGHT, "berry.txt", "Rename");
    type_name(window, "Berry");
    window.wait_for_files(LEFT, &["docs", "empty", "Berry", "cherry", "pear.txt"]);

    window.wait_for_files(RIGHT, &["docs", "empty", "Berry", "cherry", "pear.txt"]);
    window.click_file(RIGHT, "Berry");
    window.press("shift-down");
    let place = window.row_place(RIGHT, "docs");
    window.drag_file(RIGHT, "cherry", place);
    window.wait_for_files(LEFT, &["docs", "empty", "pear.txt"]);
    window.wait_for_files(RIGHT, &["docs", "empty", "pear.txt"]);
    assert_eq!(names(&folder.join("docs")), ["Berry", "cherry", "inner"]);
    assert_eq!(window.transfers(), Vec::<String>::new());
    assert_eq!(notice(window), None);
}

#[gpui_kit::test]
async fn keeps_what_the_user_types_until_it_is_a_new_name(cx: &mut TestAppContext) {
    let folder = folder();
    let mut window = show_folders(folder.path(), folder.path(), cx).await;
    window.choose_for_half(RIGHT, "New file");
    type_name(&mut window, "apple.txt");
    let error = "Something with this name exists already.";
    window.wait_until("it says why not", |window| notice(window).is_some());
    assert_eq!(notice(&mut window).as_deref(), Some(error));
    assert!(window.is_there("new-name"));
    // The field still has the keyboard and the text.
    window.press("end");
    window.input("2");
    assert_eq!(notice(&mut window), None);
    window.press("enter");
    window.wait_for_files(LEFT, &["docs", "apple.txt", "apple.txt2", "berry.txt"]);

    window.click_file(RIGHT, "berry.txt");
    window.press("f2");
    type_name(&mut window, "docs");
    window.wait_until("it says why not", |window| notice(window).is_some());
    window.press("escape");
    assert!(!window.is_there("new-name"));
    assert_eq!(notice(&mut window), None);
    assert_eq!(fs::read(folder.path().join("berry.txt")).unwrap(), b"berry");
    assert_eq!(names(&folder.path().join("docs")), ["inner"]);

    // Without a name, nothing happens.
    window.choose_for_half(RIGHT, "New folder");
    window.press("enter");
    assert!(!window.is_there("new-name"));
    assert_eq!(names(folder.path()).len(), 4);
}

#[gpui_kit::test]
async fn does_not_move_over_another_file(cx: &mut TestAppContext) {
    let folder = folder();
    fs::write(folder.path().join("docs/apple.txt"), "other").unwrap();
    let mut window = show_folders(folder.path(), folder.path(), cx).await;
    window.click_file(LEFT, "docs");
    window.press("shift-down");
    let place = window.row_place(LEFT, "docs");
    window.drag_file(LEFT, "apple.txt", place);
    assert_eq!(
        notice(&mut window).as_deref(),
        Some("The folder “docs” cannot be moved into itself.")
    );
    window.click_file(LEFT, "apple.txt");
    window.press("shift-down");
    let place = window.row_place(LEFT, "docs");
    window.drag_file(LEFT, "berry.txt", place);
    window.wait_for_files(LEFT, &["docs", "apple.txt"]);
    let error = "“apple.txt” was not moved. Something with this name exists already.";
    assert_eq!(notice(&mut window).as_deref(), Some(error));
    assert_eq!(
        fs::read(folder.path().join("docs/apple.txt")).unwrap(),
        b"other"
    );
}

#[gpui_kit::test]
async fn deletes_on_a_host_for_good_after_a_question(cx: &mut TestAppContext) {
    let folder = folder();
    let host = FileHost::start(folder.path(), PASSWORD);
    let other = tempfile::tempdir().unwrap();
    let mut window = show_with_host(other.path(), &host, PASSWORD, cx).await;
    window.wait_for_files(RIGHT, &FILES);
    window.click_file(RIGHT, "apple.txt");
    window.press(DELETE);
    assert_eq!(window.dialogs(), ["Delete “apple.txt” from atlas?"]);
    window.press("escape");
    window.settle();
    assert_eq!(names(folder.path()), ["apple.txt", "berry.txt", "docs"]);

    host.refuse("/berry.txt");
    window.click_file(RIGHT, "docs");
    window.press("shift-down");
    window.press("shift-down");
    window.choose_for_file(RIGHT, "docs", "Delete…");
    let dialog = window.elements(Role::AlertDialog).remove(0);
    assert_eq!(dialog.label(), Some("Delete 3 items from atlas?"));
    assert_eq!(
        dialog.description(),
        Some("One of them is a folder. Everything in it goes as well. This cannot be undone.")
    );
    window.click("confirm-delete-files");
    window.wait_for_files(RIGHT, &["berry.txt"]);
    assert_eq!(
        notice(&mut window).as_deref(),
        Some("“berry.txt” was not deleted. Permission denied.")
    );
    assert_eq!(names(folder.path()), ["berry.txt"]);
}

#[gpui_kit::test]
async fn deletes_nothing_when_the_vault_locks_meanwhile(cx: &mut TestAppContext) {
    let folder = folder();
    let host = FileHost::start(folder.path(), PASSWORD);
    let other = tempfile::tempdir().unwrap();
    let mut window = show_with_host(other.path(), &host, PASSWORD, cx).await;
    window.wait_for_files(RIGHT, &FILES);
    window.click_file(RIGHT, "docs");
    window.press(DELETE);
    assert_eq!(window.dialogs(), ["Delete the folder “docs” from atlas?"]);
    window.press_lock();
    window.unlock();
    window.settle();
    assert_eq!(window.dialogs(), Vec::<String>::new());
    assert_eq!(names(folder.path()), ["apple.txt", "berry.txt", "docs"]);
}

#[gpui_kit::test]
async fn moves_the_files_of_this_device_to_its_trash(cx: &mut TestAppContext) {
    // Next to it, so that nothing really goes to the trash of this computer.
    let trash = |path: &Path| {
        let name = path.file_name().unwrap();
        fs::rename(path, path.with_file_name("trash").join(name)).unwrap();
        Ok(())
    };
    cx.update(|cx| cx.set_global(TrashForTests(trash)));
    let folder = folder();
    fs::create_dir(folder.path().join("trash")).unwrap();
    let mut window = show_folders(folder.path(), folder.path(), cx).await;
    window.click_file(LEFT, "docs");
    window.press(DELETE);
    let dialog = window.elements(Role::AlertDialog).remove(0);
    let title = "Move the folder “docs” to the trash of this computer?";
    assert_eq!(dialog.label(), Some(title));
    assert_eq!(dialog.description(), Some("Everything in it goes as well."));
    window.click("confirm-delete-files");
    window.wait_for_files(RIGHT, &["trash", "apple.txt", "berry.txt"]);
    assert_eq!(names(&folder.path().join("trash")), ["docs"]);
}

#[gpui_kit::test]
async fn copies_the_paths(cx: &mut TestAppContext) {
    let folder = folder();
    let mut window = show_folders(folder.path(), folder.path(), cx).await;
    window.click_file(LEFT, "apple.txt");
    window.press("shift-down");
    window.choose_for_file(LEFT, "berry.txt", "Copy path");
    let path = |name: &str| folder.path().join(name).to_str().unwrap().to_owned();
    let paths = [path("apple.txt"), path("berry.txt")].join("\n");
    assert_eq!(window.copied(), Some(paths));
}

#[cfg(unix)]
#[gpui_kit::test]
async fn does_not_copy_a_path_with_a_line_break(cx: &mut TestAppContext) {
    let folder = folder();
    let mut window = show_folders(folder.path(), folder.path(), cx).await;
    fs::write(folder.path().join("cherry\nreboot"), "").unwrap();
    window.click_button_in(LEFT, "Reload");
    window.wait_until("it is there", |window| window.file_names(LEFT).len() == 4);
    window.click_file(LEFT, "berry.txt");
    window.press("shift-down");
    assert_eq!(window.selected_files(LEFT).len(), 2);
    window.choose_for_file(LEFT, "berry.txt", "Copy path");
    assert_eq!(window.copied(), None);
    assert_eq!(
        notice(&mut window).as_deref(),
        Some("The path was not copied, because its name is not plain text.")
    );
}

#[gpui_kit::test]
async fn creates_only_one_folder_with_two_presses_of_enter(cx: &mut TestAppContext) {
    let folder = folder();
    let host = FileHost::start(folder.path(), PASSWORD);
    let other = tempfile::tempdir().unwrap();
    let mut window = show_with_host(other.path(), &host, PASSWORD, cx).await;
    window.choose_for_half(RIGHT, "New folder");
    host.delay(Duration::from_millis(100));
    type_name(&mut window, "new");
    window.press("enter");
    window.wait_for_files(RIGHT, &["docs", "new", "apple.txt", "berry.txt"]);
    window.settle();
    assert_eq!(notice(&mut window), None);
}
