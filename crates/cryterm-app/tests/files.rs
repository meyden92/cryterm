//! Browsing the files of this device in the Area "Files".

mod support;

use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

use gpui_kit::{Role, TestAppContext};
use support::{
    files::{LEFT, RIGHT},
    session::Window,
};
use tempfile::TempDir;

/// A folder with files of different sizes and ages, and with folders.
fn folder() -> TempDir {
    let folder = tempfile::tempdir().unwrap();
    let file = |name: &str, size: usize, age: u64| {
        let path = folder.path().join(name);
        fs::write(&path, vec![0; size]).unwrap();
        let file = fs::File::options().write(true).open(path).unwrap();
        let modified = std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000 - age);
        file.set_modified(modified).unwrap();
    };
    file("log10", 10, 3);
    file("Log2", 3000, 1);
    file("apple", 200, 2);
    file(".hidden", 1, 0);
    fs::create_dir_all(folder.path().join("src/inner")).unwrap();
    fs::create_dir(folder.path().join("Docs")).unwrap();
    folder
}

async fn show<'a>(folder: &Path, cx: &'a mut TestAppContext) -> Window<'a> {
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click_area("Files");
    window.type_path(LEFT, folder);
    window
}

#[gpui_kit::test]
async fn shows_the_files_of_this_device(cx: &mut TestAppContext) {
    let folder = folder();
    let mut window = show(folder.path(), cx).await;
    window.wait_for_files(LEFT, &["Docs", "src", "apple", "Log2", "log10"]);
    let rows = window.file_rows(LEFT);
    assert!(rows[1].label().unwrap().starts_with("src, folder, "));
    assert_eq!(
        rows[3].label(),
        Some("Log2, file, 3.0 kB, 2023-11-14, 22:13")
    );
}

#[gpui_kit::test]
async fn sorts_by_name_size_and_date(cx: &mut TestAppContext) {
    let folder = folder();
    let mut window = show(folder.path(), cx).await;
    window.wait_for_files(LEFT, &["Docs", "src", "apple", "Log2", "log10"]);
    let sort = |window: &mut Window, by: &str, expected: &[&str]| {
        window.click_button_in(LEFT, by);
        window.wait_for_files(LEFT, expected);
    };
    // Folders have no size, so their names count.
    let by_size = ["Docs", "src", "log10", "apple", "Log2"];
    sort(&mut window, "Sort by Size", &by_size);
    let by_size = ["Docs", "src", "Log2", "apple", "log10"];
    sort(&mut window, "Sort by Size, ascending", &by_size);
    sort(
        &mut window,
        "Sort by Name",
        &["Docs", "src", "apple", "Log2", "log10"],
    );
    sort(
        &mut window,
        "Sort by Name, ascending",
        &["src", "Docs", "log10", "Log2", "apple"],
    );
    window.click_button_in(LEFT, "Sort by Modified (UTC)");
    let files = window.file_names(LEFT);
    assert_eq!(files[2..], ["log10", "apple", "Log2"]);
}

#[gpui_kit::test]
async fn hides_hidden_files_until_asked_for_both_halves(cx: &mut TestAppContext) {
    let folder = folder();
    let mut window = show(folder.path(), cx).await;
    window.show_place(RIGHT, "This computer");
    window.type_path(RIGHT, folder.path());
    let without = ["Docs", "src", "apple", "Log2", "log10"];
    window.wait_for_files(LEFT, &without);
    window.wait_for_files(RIGHT, &without);
    window.click_button_in(LEFT, "More");
    window.choose_in_menu("Show hidden files");
    let with = ["Docs", "src", ".hidden", "apple", "Log2", "log10"];
    window.wait_for_files(LEFT, &with);
    window.wait_for_files(RIGHT, &with);
}

#[gpui_kit::test]
async fn goes_through_folders_with_the_mouse(cx: &mut TestAppContext) {
    let folder = folder();
    let mut window = show(folder.path(), cx).await;
    window.wait_for_files(LEFT, &["Docs", "src", "apple", "Log2", "log10"]);
    window.show_place(RIGHT, "This computer");
    window.type_path(RIGHT, folder.path());
    window.wait_for_files(RIGHT, &["Docs", "src", "apple", "Log2", "log10"]);
    window.open_file(LEFT, "src");
    window.wait_for_files(LEFT, &["inner"]);
    window.open_file(LEFT, "inner");
    window.wait_until("the folder is empty", |window| {
        window.is_there("empty-folder")
    });
    // The other half stays where it was.
    window.wait_for_files(RIGHT, &["Docs", "src", "apple", "Log2", "log10"]);
    let name = folder.path().file_name().unwrap().to_str().unwrap();
    window.click_button_in(LEFT, name);
    window.wait_for_files(LEFT, &["Docs", "src", "apple", "Log2", "log10"]);
    assert_eq!(window.selected_files(LEFT), ["src"]);
}

#[gpui_kit::test]
async fn can_be_used_with_the_keyboard_alone(cx: &mut TestAppContext) {
    let folder = folder();
    let mut window = show(folder.path(), cx).await;
    window.wait_for_files(LEFT, &["Docs", "src", "apple", "Log2", "log10"]);
    window.show_place(RIGHT, "This computer");
    window.type_path(RIGHT, folder.path());
    window.wait_for_files(RIGHT, &["Docs", "src", "apple", "Log2", "log10"]);
    // From the right half to the left one.
    window.press("tab");
    for key in ["down", "down", "enter"] {
        window.press(key);
    }
    window.wait_for_files(LEFT, &["inner"]);
    window.press("backspace");
    window.wait_for_files(LEFT, &["Docs", "src", "apple", "Log2", "log10"]);
    assert_eq!(window.selected_files(LEFT), ["src"]);
    window.press("shift-down");
    assert_eq!(window.selected_files(LEFT), ["src", "apple"]);
    window.press("l");
    assert_eq!(window.selected_files(LEFT), ["Log2"]);
    window.press("l");
    assert_eq!(window.selected_files(LEFT), ["log10"]);
    window.advance_clock(Duration::from_millis(1));
    window.press("tab");
    window.press("a");
    assert_eq!(window.selected_files(RIGHT), ["apple"]);
    assert_eq!(window.selected_files(LEFT), ["log10"]);
}

#[gpui_kit::test]
async fn keeps_a_wrong_path_and_says_why(cx: &mut TestAppContext) {
    let folder = folder();
    let mut window = show(folder.path(), cx).await;
    window.wait_for_files(LEFT, &["Docs", "src", "apple", "Log2", "log10"]);
    window.type_path(LEFT, &folder.path().join("nowhere"));
    window.wait_until("the path is refused", |window| {
        window.label("path-problem").as_deref() == Some("It does not exist.")
    });
    window.wait_for_files(LEFT, &["Docs", "src", "apple", "Log2", "log10"]);
    window.press("secondary-a");
    window.input("src");
    window.press("enter");
    let problem = "Type the whole path, or one that begins with “~”.";
    assert_eq!(window.label("path-problem").as_deref(), Some(problem));
    window.press("escape");
    assert!(!window.is_there("path-field"));
    window.press("down");
    assert_eq!(window.selected_files(LEFT), ["Docs"]);
}

#[gpui_kit::test]
async fn opens_a_file_with_the_program_for_it(cx: &mut TestAppContext) {
    let folder = folder();
    let mut window = show(folder.path(), cx).await;
    window.wait_for_files(LEFT, &["Docs", "src", "apple", "Log2", "log10"]);
    window.open_file(LEFT, "apple");
    assert_eq!(window.opened_file(), Some(folder.path().join("apple")));
}

#[gpui_kit::test]
async fn shows_the_folder_chosen_last(cx: &mut TestAppContext) {
    let folder = folder();
    let mut window = show(folder.path(), cx).await;
    window.wait_for_files(LEFT, &["Docs", "src", "apple", "Log2", "log10"]);
    let name = folder.path().file_name().unwrap().to_str().unwrap();
    // Nothing in the background gets a turn between these.
    window.open_file_and_go_on(LEFT, "src");
    window.click_button_in_and_go_on(LEFT, name);
    window.wait_for_files(LEFT, &["Docs", "src", "apple", "Log2", "log10"]);
    window.settle();
    assert_eq!(
        window.file_names(LEFT),
        ["Docs", "src", "apple", "Log2", "log10"]
    );
}

#[gpui_kit::test]
async fn reloading_keeps_what_is_selected(cx: &mut TestAppContext) {
    let folder = folder();
    let mut window = show(folder.path(), cx).await;
    window.wait_for_files(LEFT, &["Docs", "src", "apple", "Log2", "log10"]);
    window.click_file(LEFT, "Log2");
    fs::write(folder.path().join("aaa"), "").unwrap();
    fs::remove_file(folder.path().join("log10")).unwrap();
    window.click_button_in(LEFT, "Reload");
    window.wait_for_files(LEFT, &["Docs", "src", "aaa", "apple", "Log2"]);
    assert_eq!(window.selected_files(LEFT), ["Log2"]);
}

#[cfg(unix)]
#[gpui_kit::test]
async fn tells_why_a_folder_cannot_be_shown(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt as _;

    let folder = folder();
    let docs = folder.path().join("Docs");
    fs::set_permissions(&docs, fs::Permissions::from_mode(0o000)).unwrap();
    let mut window = show(folder.path(), cx).await;
    window.wait_for_files(LEFT, &["Docs", "src", "apple", "Log2", "log10"]);
    window.open_file(LEFT, "Docs");
    window.wait_until("the reason is there", |window| {
        window.hint("no-files").as_deref() == Some("Permission denied.")
    });
    fs::set_permissions(&docs, fs::Permissions::from_mode(0o700)).unwrap();
    window.click("try-again");
    window.wait_until("the folder is shown", |window| {
        window.is_there("empty-folder")
    });
}

#[gpui_kit::test]
async fn shows_many_files_without_a_pause(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    for index in 0..20_000 {
        fs::write(folder.path().join(format!("file{index}")), "").unwrap();
    }
    let mut window = show(folder.path(), cx).await;
    window.wait_until("the files are shown", |window| {
        window.file_names(LEFT).first().map(String::as_str) == Some("file0")
    });
    // Only the rows in view are drawn, and the last one is as near as the first.
    assert!(window.file_rows(LEFT).len() < 100);
    let started = Instant::now();
    window.press("end");
    window.draw();
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(window.selected_files(LEFT), ["file19999"]);
}

#[gpui_kit::test]
async fn keeps_three_columns_in_view_in_a_small_window(cx: &mut TestAppContext) {
    let folder = folder();
    let mut window = show(folder.path(), cx).await;
    window.show_place(RIGHT, "This computer");
    window.resize(880., 540.);
    window.wait_for_files(LEFT, &["Docs", "src", "apple", "Log2", "log10"]);
    for half in [LEFT, RIGHT] {
        let pane = window.bounds(half);
        let heads = window.elements(Role::ColumnHeader);
        let heads = heads
            .iter()
            .filter(|head| head.path().contains(&half.into()));
        let heads: Vec<_> = heads.map(|head| head.bounds()).collect();
        assert!(heads[0].size.width >= gpui_kit::px(120.), "{heads:?}");
        assert!(heads[2].right() <= pane.right(), "{heads:?} in {pane:?}");
    }
}

#[gpui_kit::test]
async fn describes_the_files_to_a_screen_reader(cx: &mut TestAppContext) {
    let folder = folder();
    let mut window = show(folder.path(), cx).await;
    window.wait_for_files(LEFT, &["Docs", "src", "apple", "Log2", "log10"]);
    window.click_file(LEFT, "apple");
    window.connect_screen_reader();
    let tree = window.accessibility_tree();
    for expected in ["Modified (UTC)", "apple, file, 200 B", "\"selected\":true"] {
        let tree = tree.replace(": ", ":");
        assert!(tree.contains(expected), "no {expected} in {tree}");
    }
}
