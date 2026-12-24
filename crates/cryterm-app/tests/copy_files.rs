//! Copying files in the Area "Files", between this device and Hosts.

mod support;

use std::{
    fs,
    path::Path,
    time::{Duration, SystemTime},
};

use cryterm_app::FilesState;
use cryterm_files_testing::FileHost;
use cryterm_ssh::SessionTimings;
use gpui_kit::{Role, TestAppContext};
use support::{
    files::{LEFT, RIGHT, names, show_folders, show_with_host, target},
    session::Window,
    test_host::TestHost,
};
use tempfile::TempDir;

const PASSWORD: &str = "invented password of the host";

/// Large enough that a break comes in the middle of it.
const BIG: u32 = 512 * 1024 * 1024;

/// A folder with two files and a folder, and an empty one.
fn folders() -> (TempDir, TempDir) {
    let from = tempfile::tempdir().unwrap();
    fs::create_dir(from.path().join("docs")).unwrap();
    fs::write(from.path().join("docs/inner"), "inner text").unwrap();
    fs::write(from.path().join("apple"), "apple text").unwrap();
    fs::write(from.path().join("berry"), "berry text").unwrap();
    (from, tempfile::tempdir().unwrap())
}

const FROM: [&str; 3] = ["docs", "apple", "berry"];

fn text(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path).unwrap()
}

/// Copies one file of the left half to the right one.
fn copy(window: &mut Window, file: &str) {
    window.click_file(LEFT, file);
    window.press("f5");
}

#[gpui_kit::test]
async fn copies_what_is_dragged_to_the_other_half(cx: &mut TestAppContext) {
    let (from, to) = folders();
    let mut window = show_folders(from.path(), to.path(), cx).await;
    window.wait_for_files(LEFT, &FROM);
    window.click_file(LEFT, "docs");
    window.press("shift-down");
    assert_eq!(window.selected_files(LEFT), ["docs", "apple"]);
    let place = window.free_place(RIGHT);
    window.drag_file(LEFT, "apple", place);
    window.wait_for_transfers(&["Done"]);
    assert!(window.transfers()[0].starts_with("2 items, From this computer to "));
    window.wait_for_files(RIGHT, &["docs", "apple"]);
    assert_eq!(text(to.path().join("docs/inner")), "inner text");
    assert_eq!(text(to.path().join("apple")), "apple text");
    // What is not selected comes alone.
    let folder = window.row_place(RIGHT, "docs");
    window.drag_file(LEFT, "berry", folder);
    window.wait_for_transfers(&["Done", "Done"]);
    assert_eq!(names(&to.path().join("docs")), ["berry", "inner"]);
    assert_eq!(names(to.path()), ["apple", "docs"]);

    window.click_button("Clear finished");
    assert_eq!(window.transfers(), Vec::<String>::new());
}

#[gpui_kit::test]
async fn copies_what_comes_from_another_program_and_goes_to_the_path(cx: &mut TestAppContext) {
    let (from, to) = folders();
    let deep = to.path().join("deep");
    fs::create_dir(&deep).unwrap();
    let mut window = show_folders(&deep, from.path(), cx).await;
    let place = window.free_place(LEFT);
    let (apple, docs) = (from.path().join("apple"), from.path().join("docs"));
    window.drop_from_outside(&[&apple, &docs], place);
    window.wait_for_transfers(&["Done"]);
    window.wait_for_files(LEFT, &["docs", "apple"]);
    let place = window.row_place(LEFT, "docs");
    window.drop_from_outside(&[&apple], place);
    window.wait_for_transfers(&["Done", "Done"]);
    assert_eq!(names(&deep.join("docs")), ["apple", "inner"]);

    let parent = to.path().file_name().unwrap().to_str().unwrap();
    let place = window.part_place(LEFT, parent);
    window.drag_file(RIGHT, "berry", place);
    window.wait_for_transfers(&["Done", "Done", "Done"]);
    assert_eq!(names(to.path()), ["berry", "deep"]);
}

#[gpui_kit::test]
async fn says_why_it_does_not_copy(cx: &mut TestAppContext) {
    let (from, _to) = folders();
    let mut window = show_folders(from.path(), from.path(), cx).await;
    let place = window.free_place(RIGHT);
    window.drag_file(LEFT, "apple", place);
    assert_eq!(
        window.label("files-notice").as_deref(),
        Some("“apple” is already in this folder.")
    );
    window.click("dismiss-files-notice");
    let place = window.row_place(RIGHT, "docs");
    window.drag_file(LEFT, "docs", place);
    assert_eq!(
        window.label("files-notice").as_deref(),
        Some("The folder “docs” cannot be copied into itself.")
    );
    assert_eq!(window.transfers(), Vec::<String>::new());
    assert_eq!(names(from.path()), ["apple", "berry", "docs"]);
}

#[gpui_kit::test]
async fn drops_nothing_when_the_vault_locks(cx: &mut TestAppContext) {
    let (from, to) = folders();
    let mut window = show_folders(from.path(), to.path(), cx).await;
    let start = window.row_place(LEFT, "apple");
    let place = window.free_place(RIGHT);
    window.start_dragging(start);
    window.move_dragged(place);
    assert!(window.is_dragging());
    window.press_lock();
    assert!(!window.is_dragging());
    window.release_mouse();
    window.unlock();
    window.settle();
    assert_eq!(window.transfers(), Vec::<String>::new());
    assert_eq!(names(to.path()), Vec::<String>::new());
}

/// More than fits into what is on the way at the same time.
const LARGE: usize = 24 << 20;

fn write_large(folder: &Path, names: &[&str]) {
    for (index, name) in names.iter().enumerate() {
        let text: Vec<_> = (0..LARGE).map(|at| (at / 7 + index) as u8).collect();
        fs::write(folder.join(name), text).unwrap();
    }
}

fn is_same(one: &Path, other: &Path) -> bool {
    fs::read(one).unwrap() == fs::read(other).unwrap()
}

/// The files on the way in this folder.
fn parts(folder: &Path) -> Vec<String> {
    let mut names = names(folder);
    names.retain(|name| name.starts_with(".cryterm-"));
    names
}

#[gpui_kit::test]
async fn copies_three_at_once_while_the_user_does_something_else(cx: &mut TestAppContext) {
    let (from, there) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let files = ["one", "two", "three", "four"];
    write_large(from.path(), &files);
    fs::create_dir(there.path().join("etc")).unwrap();
    fs::write(there.path().join("etc/hosts"), "").unwrap();
    let host = FileHost::start(there.path(), PASSWORD);
    let mut window = show_with_host(from.path(), &host, PASSWORD, cx).await;
    host.delay(Duration::from_millis(100));
    for file in files {
        copy(&mut window, file);
    }
    window.wait_until("the fourth one waits", |window| {
        let transfers = window.transfers();
        transfers.len() == 4
            && transfers[3].ends_with("Waiting for its turn")
            && transfers[..3].iter().all(|it| it.contains(" of "))
    });
    assert_eq!(
        window.transfers_in_title().as_deref(),
        Some("4 transfers are running")
    );
    // Browsing goes on.
    window.open_file(RIGHT, "etc");
    window.wait_for_files(RIGHT, &["hosts"]);
    window.click_area("Hosts");
    window.press_lock();
    host.delay(Duration::ZERO);
    window.wait_until("everything is copied", |_| {
        files.iter().all(|file| there.path().join(file).exists())
    });
    window.unlock();
    window.wait_until("the title bar says nothing", |window| {
        window.transfers_in_title().is_none()
    });
    window.click_area("Files");
    window.wait_for_transfers(&["Done"; 4]);
    for file in files {
        assert!(is_same(&from.path().join(file), &there.path().join(file)));
    }
}

#[gpui_kit::test]
async fn leaves_nothing_behind_after_it_was_cancelled(cx: &mut TestAppContext) {
    let (from, there) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    write_large(from.path(), &["one"]);
    let host = FileHost::start(there.path(), PASSWORD);
    let mut window = show_with_host(from.path(), &host, PASSWORD, cx).await;
    host.delay(Duration::from_millis(100));
    copy(&mut window, "one");
    window.wait_until("it has begun", |_| !parts(there.path()).is_empty());
    window.click_in_transfer(0, "Cancel");
    assert_eq!(window.transfers(), Vec::<String>::new());
    window.wait_until("nothing is left", |_| names(there.path()).is_empty());
}

/// Two folders of this device in which some names are the same.
fn with_same_names() -> (TempDir, TempDir) {
    let (from, to) = folders();
    fs::write(to.path().join("apple"), "older").unwrap();
    fs::write(to.path().join("berry"), "older").unwrap();
    for name in ["apple", "berry"] {
        let file = fs::File::options().write(true).open(to.path().join(name));
        let modified = SystemTime::now() - Duration::from_secs(100_000);
        file.unwrap().set_modified(modified).unwrap();
    }
    (from, to)
}

fn is_asked(window: &mut Window) -> bool {
    window.is_there("existing-files")
}

#[gpui_kit::test]
async fn asks_about_every_existing_file(cx: &mut TestAppContext) {
    let (from, to) = with_same_names();
    let mut window = show_folders(from.path(), to.path(), cx).await;
    window.click_file(LEFT, "apple");
    window.press("shift-down");
    window.press("f5");
    window.wait_until("it asks", is_asked);
    let dialog = window.elements(Role::AlertDialog).remove(0);
    let title = dialog.label().unwrap().to_owned();
    let folder = |path: &Path| path.to_str().unwrap().to_owned();
    let description = dialog.description().unwrap();
    assert!(title.contains("already exists"), "{title}");
    assert!(description.contains(&folder(from.path())), "{description}");
    assert!(description.contains(&folder(to.path())), "{description}");
    let details = window.label("existing-files").unwrap();
    let (existing, new) = details.split_once('\n').unwrap();
    assert!(existing.contains("5 B, ") && !existing.contains("newer"));
    assert!(new.contains("10 B, ") && new.ends_with("newer"), "{new}");

    window.click("keep-both-files");
    window.wait_until("it asks again", is_asked);
    window.click("replace-file");
    window.wait_for_transfers(&["Done"]);
    let (first, second) = match title.contains("apple") {
        true => ("apple", "berry"),
        false => ("berry", "apple"),
    };
    assert_eq!(text(to.path().join(first)), "older");
    assert_eq!(
        text(to.path().join(format!("{first} (2)"))),
        format!("{first} text")
    );
    assert_eq!(text(to.path().join(second)), format!("{second} text"));
}

#[gpui_kit::test]
async fn answers_only_one_question_with_a_double_click(cx: &mut TestAppContext) {
    let (from, to) = with_same_names();
    let mut window = show_folders(from.path(), to.path(), cx).await;
    window.click_file(LEFT, "apple");
    window.press("shift-down");
    window.press("f5");
    window.wait_until("it asks", is_asked);
    window.click("replace-file");
    window.wait_until("it asks again", is_asked);
    window.click_again();
    window.settle();
    assert!(is_asked(&mut window));
    window.click("skip-file");
    window.wait_for_transfers(&["Done"]);
}

#[gpui_kit::test]
async fn gives_one_answer_for_all(cx: &mut TestAppContext) {
    let (from, to) = with_same_names();
    let mut window = show_folders(from.path(), to.path(), cx).await;
    window.click_file(LEFT, "apple");
    window.press("shift-down");
    window.press("f5");
    window.wait_until("it asks", is_asked);
    window.click("answer-for-all");
    window.click("replace-file");
    window.wait_for_transfers(&["Done"]);
    assert_eq!(text(to.path().join("apple")), "apple text");
    assert_eq!(text(to.path().join("berry")), "berry text");
}

#[gpui_kit::test]
async fn asks_only_while_the_files_are_shown(cx: &mut TestAppContext) {
    let (from, to) = with_same_names();
    let mut window = show_folders(from.path(), to.path(), cx).await;
    copy(&mut window, "apple");
    window.wait_until("it asks", is_asked);
    window.press_lock();
    assert!(!is_asked(&mut window));
    window.unlock();
    window.wait_until("it asks again", is_asked);
    // Escape skips the file.
    window.press("escape");
    window.wait_for_transfers(&["Done"]);
    assert_eq!(text(to.path().join("apple")), "older");
}

#[gpui_kit::test]
async fn asks_for_one_transfer_after_the_other(cx: &mut TestAppContext) {
    let (from, there) = with_same_names();
    let host = FileHost::start(there.path(), PASSWORD);
    let mut window = show_with_host(from.path(), &host, PASSWORD, cx).await;
    host.delay(Duration::from_millis(100));
    copy(&mut window, "apple");
    copy(&mut window, "berry");
    for _ in 0..2 {
        window.wait_until("it asks", is_asked);
        assert_eq!(window.dialogs().len(), 1);
        window.click("replace-file");
    }
    window.wait_for_transfers(&["Done"; 2]);
    assert_eq!(text(there.path().join("apple")), "apple text");
    assert_eq!(text(there.path().join("berry")), "berry text");
}

#[gpui_kit::test]
async fn others_go_ahead_of_one_that_waits_for_an_answer(cx: &mut TestAppContext) {
    let (from, there) = with_same_names();
    write_large(from.path(), &["one", "two", "three"]);
    let elsewhere = tempfile::tempdir().unwrap();
    let host = FileHost::start(there.path(), PASSWORD);
    let other = FileHost::start(elsewhere.path(), PASSWORD);
    let hosts = vec![target(&host, "atlas"), target(&other, "harbor")];
    let harbor = hosts[1].id;
    let mut window = Window::open_with(hosts, cx).await;
    window.click_area("Files");
    window.show_folder(LEFT, from.path());
    window.show_atlas(PASSWORD);
    host.delay(Duration::from_secs(1));
    copy(&mut window, "apple");
    window.show_place(RIGHT, "harbor");
    window.log_in_for_files(PASSWORD);
    window.wait_until("harbor is connected", |window| {
        window.files(|files, _, _| files.state(harbor)) == FilesState::Connected
    });
    other.delay(Duration::from_millis(100));
    for file in ["one", "two", "three"] {
        copy(&mut window, file);
    }
    assert!(window.transfers()[3].ends_with("Waiting for its turn"));
    // Nothing else happens when the first one begins to wait.
    window.wait_until("the other three are copied", |window| {
        let transfers = window.transfers();
        transfers[1..].iter().all(|it| it.contains(" of "))
    });
    assert!(is_asked(&mut window));
    window.click("replace-file");
    assert!(window.transfers()[0].ends_with("Waiting for its turn"));
    host.delay(Duration::ZERO);
    window.settle();
    assert_eq!(text(there.path().join("apple")), "older");
    other.delay(Duration::ZERO);
    window.wait_for_transfers(&["Done"; 4]);
    assert_eq!(text(there.path().join("apple")), "apple text");
}

#[gpui_kit::test]
async fn waits_with_a_question_until_the_user_is_back(cx: &mut TestAppContext) {
    let (from, there) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    fs::write(from.path().join("one"), "new").unwrap();
    fs::write(there.path().join("one"), "old").unwrap();
    let host = FileHost::start(there.path(), PASSWORD);
    let mut window = show_with_host(from.path(), &host, PASSWORD, cx).await;
    host.delay(Duration::from_millis(100));
    copy(&mut window, "one");
    window.click_area("Hosts");
    window.wait_until("the title bar says it", |window| {
        window.is_there("needs-user")
    });
    window.settle();
    assert_eq!(window.dialogs(), Vec::<String>::new());
    window.click("show-transfers");
    assert_eq!(window.shown_area(), "Files");
    window.wait_until("it asks", is_asked);
    window.click("skip-file");
    window.wait_for_transfers(&["Done"]);
    assert!(!window.is_there("needs-user"));
    assert_eq!(text(there.path().join("one")), "old");
}

#[gpui_kit::test]
async fn resumes_after_the_connection_was_lost(cx: &mut TestAppContext) {
    let (from, there) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    write_large(from.path(), &["one", "two"]);
    let host = FileHost::start(there.path(), PASSWORD);
    let mut window = show_with_host(from.path(), &host, PASSWORD, cx).await;
    host.delay(Duration::from_millis(100));
    copy(&mut window, "one");
    copy(&mut window, "two");
    window.wait_until("both have begun", |_| parts(there.path()).len() == 2);
    // Before one of them can be complete, even if the other still waits for the old delay.
    host.hang_up_after(LARGE as u64 / 2);
    host.delay(Duration::ZERO);
    window.wait_until("both have stopped", |window| {
        let transfers = window.transfers();
        transfers
            .iter()
            .filter(|it| it.contains("Stopped. "))
            .count()
            == 2
    });
    assert!(window.transfers()[0].contains("connection"));
    assert_eq!(
        window.transfers_in_title().as_deref(),
        Some("2 transfers have stopped")
    );
    assert!(!parts(there.path()).is_empty());
    let before = host.transferred();
    window.click_in_transfer(0, "Resume");
    // Its dialog would cover the other button.
    window.log_in_again(PASSWORD);
    window.click_in_transfer(1, "Resume");
    window.wait_for_transfers(&["Done", "Done"]);
    assert_eq!(host.logins(), 2);
    // It has not begun anew.
    assert!(host.transferred() - before < 2 * LARGE as u64);
    for file in ["one", "two"] {
        assert!(is_same(&from.path().join(file), &there.path().join(file)));
    }
    assert_eq!(names(there.path()), ["one", "two"]);
}

#[gpui_kit::test]
async fn stops_when_the_host_falls_silent(cx: &mut TestAppContext) {
    let (from, there) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    write_large(from.path(), &["one"]);
    let host = FileHost::start(there.path(), PASSWORD);
    let atlas = target(&host, "atlas");
    let mut window = Window::open_with(vec![atlas], cx).await;
    window.files(|files, _, _| {
        files.set_timings(SessionTimings {
            keepalive_interval: Duration::from_millis(200),
            ..SessionTimings::default()
        });
    });
    window.click_area("Files");
    window.show_folder(LEFT, from.path());
    window.show_place(RIGHT, "atlas");
    window.log_in_for_files(PASSWORD);
    window.wait_until("the folder is shown", |window| {
        window.is_there("empty-folder")
    });
    host.delay(Duration::from_millis(100));
    copy(&mut window, "one");
    window.wait_until("it has begun", |_| !parts(there.path()).is_empty());
    host.fall_silent();
    window.wait_until("it has stopped", |window| {
        window.transfers()[0].contains("Stopped. ")
    });
}

#[gpui_kit::test]
async fn retries_only_what_was_not_copied(cx: &mut TestAppContext) {
    let (here, there) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    fs::create_dir(there.path().join("docs")).unwrap();
    for name in ["one", "two", "three"] {
        fs::write(there.path().join("docs").join(name), name).unwrap();
    }
    let host = FileHost::start(there.path(), PASSWORD);
    host.refuse("/docs/two");
    let mut window = show_with_host(here.path(), &host, PASSWORD, cx).await;
    window.click_file(RIGHT, "docs");
    window.press("f5");
    window.wait_for_transfers(&["Done, 1 file was not copied"]);
    window.click_in_transfer(0, "Show details");
    let problem = window.elements(Role::ListItem).pop().unwrap();
    assert_eq!(problem.label(), Some("two: Permission denied."));
    // What is there already must stay as it is.
    fs::write(here.path().join("docs/one"), "changed").unwrap();
    window.click_in_transfer(0, "Retry");
    window.wait_for_transfers(&["Done, 1 file was not copied"]);
    assert_eq!(text(here.path().join("docs/one")), "changed");
    assert_eq!(names(&here.path().join("docs")), ["one", "three"]);
}

#[gpui_kit::test]
async fn removes_what_is_half_done_when_it_is_given_up(cx: &mut TestAppContext) {
    let (from, there) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    write_large(from.path(), &["one"]);
    let host = FileHost::start(there.path(), PASSWORD);
    let mut window = show_with_host(from.path(), &host, PASSWORD, cx).await;
    host.hang_up_after(LARGE as u64 / 2);
    copy(&mut window, "one");
    window.wait_until("it has stopped", |window| {
        window.transfers()[0].contains("Stopped. ")
    });
    assert!(!parts(there.path()).is_empty());
    window.click("connect-files");
    window.log_in_again(PASSWORD);
    window.wait_until("the files are shown", |window| {
        window.is_there("empty-folder") || !window.file_names(RIGHT).is_empty()
    });
    window.click_in_transfer(0, "Clear");
    window.wait_until("nothing is left", |_| names(there.path()).is_empty());
}

#[gpui_kit::test]
async fn asks_before_it_quits_and_cleans_up(cx: &mut TestAppContext) {
    let (from, there) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    write_large(from.path(), &["one"]);
    fs::write(from.path().join("small"), "").unwrap();
    let host = FileHost::start(there.path(), PASSWORD);
    let mut window = show_with_host(from.path(), &host, PASSWORD, cx).await;
    host.delay(Duration::from_millis(20));
    copy(&mut window, "small");
    window.press_quit();
    assert_eq!(window.dialogs(), ["Stop 1 transfer?"]);
    window.wait_until("there is no reason to ask any more", |window| {
        window.dialogs().is_empty()
    });
    assert!(window.is_open());
    copy(&mut window, "one");
    window.wait_until("it has begun", |_| !parts(there.path()).is_empty());
    window.press_quit();
    window.click_and_go_on("close-sessions");
    window.wait_until("the window has closed", |window| !window.is_open());
    assert_eq!(names(there.path()), ["small"]);
}

/// The keys that confirm quitting would answer that question if it took the place of this one.
#[gpui_kit::test]
async fn asks_about_quitting_before_what_a_host_asks(cx: &mut TestAppContext) {
    let (from, there) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    write_large(from.path(), &["one"]);
    let host = FileHost::start(there.path(), PASSWORD);
    let second = FileHost::start(there.path(), PASSWORD);
    let mut window = show_with_host(from.path(), &host, PASSWORD, cx).await;
    let harbor = window.add(target(&second, "harbor")).await;
    host.delay(Duration::from_millis(100));
    copy(&mut window, "one");
    let _hold = window.files(|files, window, cx| {
        let hold = files.hold(harbor.id);
        files.connect(&harbor, window, cx);
        hold
    });
    window.press_quit();
    assert_eq!(window.dialogs(), ["Stop 1 transfer?"]);
    window.wait_until("the host asks", |window| {
        window.files(|files, _, _| files.state(harbor.id) == FilesState::AwaitingAnswer)
    });
    host.delay(Duration::ZERO);
    window.wait_for_transfers(&["Done"]);
    assert_eq!(window.dialogs(), ["Quit CryTerm?"]);
    window.press("escape");
    assert_eq!(window.dialogs(), ["Trust this host?"]);
}

#[gpui_kit::test]
async fn waits_only_for_a_while_for_a_host_that_does_not_answer(cx: &mut TestAppContext) {
    let (from, there) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    write_large(from.path(), &["one"]);
    let host = FileHost::start(there.path(), PASSWORD);
    let mut window = show_with_host(from.path(), &host, PASSWORD, cx).await;
    host.delay(Duration::from_millis(100));
    copy(&mut window, "one");
    window.wait_until("it has begun", |_| !parts(there.path()).is_empty());
    host.fall_silent();
    window.press_quit();
    window.click_and_go_on("close-sessions");
    let limit = Duration::from_secs(8);
    window.wait_until_within(limit, "the window has closed", |window| !window.is_open());
}

/// Up to a Host, on to one behind it, and down from there.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn copies_through_real_hosts_and_goes_on_after_a_break(cx: &mut TestAppContext) {
    // Alone, because everybody loses the connection.
    let host = TestHost::exclusive();
    let atlas = host.named("atlas");
    let cellar = host.hidden("cellar", &atlas);
    let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    // Both Hosts keep their files from one run to the next.
    let copied = &format!("copied-{}", std::process::id())[..];
    let folder = from.path().join(copied);
    fs::create_dir(&folder).unwrap();
    let content: Vec<u8> = (0..BIG / 4).flat_map(u32::to_le_bytes).collect();
    fs::write(folder.join("big"), &content).unwrap();
    fs::write(folder.join("small"), "small text").unwrap();
    let mut window = Window::open_with(vec![atlas, cellar], cx).await;
    window.click_area("Files");
    window.show_folder(LEFT, from.path());
    show_real_host(&mut window, RIGHT, "atlas");
    copy(&mut window, copied);
    window.wait_for_transfers(&["Done"]);

    show_real_host(&mut window, LEFT, "cellar");
    window.click_file(RIGHT, copied);
    window.press("f5");
    window.wait_until("some of it is copied", |window| {
        window.transfers()[1].contains(" MB of ")
    });
    host.hang_up();
    window.wait_until("the transfer has stopped", |window| {
        window.transfers()[1].contains("Stopped. ")
    });
    window.click_in_transfer(1, "Resume");
    window.wait_for_transfers(&["Done", "Done"]);

    window.show_place(RIGHT, "This computer");
    window.show_folder(RIGHT, to.path());
    window.click_button_in(LEFT, "Reload");
    window.click_file(LEFT, copied);
    window.press("f5");
    window.wait_for_transfers(&["Done", "Done", "Done"]);
    let arrived = to.path().join(copied);
    assert_eq!(names(&arrived), ["big", "small"]);
    assert!(fs::read(arrived.join("big")).unwrap() == content);
    assert_eq!(text(arrived.join("small")), "small text");

    for name in ["cellar", "atlas"] {
        window.show_place(LEFT, name);
        window.type_path(LEFT, Path::new("/tmp"));
        window.wait_until("the copy is there", |window| {
            window.file_names(LEFT).iter().any(|it| it == copied)
        });
        window.choose_for_file(LEFT, copied, "Delete…");
        window.click("confirm-delete-files");
        window.wait_until("the copy is gone", |window| {
            !window.file_names(LEFT).iter().any(|it| it == copied)
        });
    }
}

/// Shows `/tmp` of a Host that lets the user in with their key.
fn show_real_host(window: &mut Window, half: &'static str, name: &str) {
    window.show_place(half, name);
    window.wait_until("the host key is asked for", |window| {
        window.is_there("host-key")
    });
    window.click("accept-host-key");
    window.wait_until("the home folder is shown", |window| {
        window.file_names(half).iter().any(|it| it == "nginx.conf")
    });
    window.type_path(half, Path::new("/tmp"));
    window.wait_until("the folder is shown", |window| {
        !window.file_names(half).iter().any(|it| it == "nginx.conf")
    });
}
