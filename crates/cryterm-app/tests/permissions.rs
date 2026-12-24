//! The dialog for the rights of files in the Area "Files".

mod support;

use std::fs;

use cryterm_files_testing::FileHost;
use gpui_kit::{Role, TestAppContext};
use support::{
    files::{RIGHT, show_with_host},
    session::Window,
};
use tempfile::TempDir;

const PASSWORD: &str = "invented password of the host";

/// Read, write and execute for the owner, the group and all others. A dash stands for a
/// box that stays unchanged.
fn boxes(window: &mut Window) -> String {
    let boxes = window.elements(Role::CheckBox).into_iter();
    let boxes = boxes.filter(|it| it.label().is_some_and(|label| label.contains(": ")));
    let texts = boxes.map(|it| {
        if it.indeterminate() == Some(true) {
            return '?';
        }
        match it.label().unwrap().rsplit(' ').next() {
            _ if it.checked() != Some(true) => '-',
            Some("Read") => 'r',
            Some("Write") => 'w',
            _ => 'x',
        }
    });
    texts.collect()
}

fn number(window: &mut Window) -> String {
    let fields = window.elements(Role::TextInput).into_iter();
    let mut numbers = fields.filter(|field| field.label() == Some("Number"));
    numbers
        .next()
        .unwrap()
        .value()
        .unwrap_or_default()
        .to_owned()
}

fn type_number(window: &mut Window, number: &str) {
    window.click("mode");
    window.press("secondary-a");
    window.input(number);
}

fn folder() -> TempDir {
    let folder = tempfile::tempdir().unwrap();
    fs::create_dir_all(folder.path().join("site/inner")).unwrap();
    for file in ["site/page", "site/run", "one", "two"] {
        fs::write(folder.path().join(file), "x").unwrap();
    }
    folder
}

#[gpui_kit::test]
async fn shows_the_same_rights_as_boxes_and_as_a_number(cx: &mut TestAppContext) {
    let folder = folder();
    let host = FileHost::start(folder.path(), PASSWORD);
    host.set_mode("/one", 0o4644);
    let mut window = show_with_host(tempfile::tempdir().unwrap().path(), &host, PASSWORD, cx).await;
    window.choose_for_file(RIGHT, "one", "Permissions…");
    assert_eq!(
        window.form_dialog().as_deref(),
        Some("Permissions of “one”")
    );
    assert_eq!(
        (boxes(&mut window), number(&mut window)),
        ("rw-r--r--".into(), "644".into())
    );
    let special = window.label("special-rights");
    assert_eq!(special.as_deref(), Some("Stays as it is: setuid."));
    assert!(!window.is_there("with-contents"));

    window.click("Group: Write");
    window.click("Others: Read");
    assert_eq!(
        (boxes(&mut window), number(&mut window)),
        ("rw-rw----".into(), "660".into())
    );
    type_number(&mut window, "75");
    let problem = "The number needs three digits from 0 to 7, such as 644.";
    assert_eq!(window.problem().as_deref(), Some(problem));
    window.press("enter");
    type_number(&mut window, "758");
    window.click("submit-form");
    assert_eq!(window.problem().as_deref(), Some(problem));
    type_number(&mut window, "751");
    assert_eq!(boxes(&mut window), "rwxr-x--x");
    assert_eq!(window.problem(), None);
    window.press("enter");
    assert_eq!(window.form_dialog(), None);
    window.wait_until("the rights have changed", |_| host.mode("/one") == 0o4751);

    window.choose_for_file(RIGHT, "one", "Permissions…");
    type_number(&mut window, "777");
    window.press("escape");
    assert_eq!(window.form_dialog(), None);
    window.choose_for_file(RIGHT, "one", "Permissions…");
    window.press_lock();
    window.assert_only_the_lock_screen_is_there();
    window.unlock();
    assert_eq!(window.form_dialog(), None);
    assert_eq!(host.mode("/one"), 0o4751);
}

#[gpui_kit::test]
async fn changes_only_what_the_user_has_chosen(cx: &mut TestAppContext) {
    let folder = folder();
    let host = FileHost::start(folder.path(), PASSWORD);
    host.set_mode("/one", 0o644);
    host.set_mode("/two", 0o750);
    let mut window = show_with_host(tempfile::tempdir().unwrap().path(), &host, PASSWORD, cx).await;
    window.click_file(RIGHT, "one");
    window.press("shift-down");
    window.choose_for_file(RIGHT, "two", "Permissions…");
    assert_eq!(
        window.form_dialog().as_deref(),
        Some("Permissions of 2 items")
    );
    assert_eq!(
        (boxes(&mut window), number(&mut window)),
        ("rw?r-??--".into(), String::new())
    );
    window.click("Group: Write");
    // Now they agree about this one.
    window.click("Others: Read");
    assert_eq!(
        (boxes(&mut window), number(&mut window)),
        ("rw?rw?r--".into(), String::new())
    );
    window.click("submit-form");
    window.wait_until("the rights have changed", |_| {
        (host.mode("/one"), host.mode("/two")) == (0o664, 0o774)
    });
}

#[gpui_kit::test]
async fn changes_a_folder_with_its_contents(cx: &mut TestAppContext) {
    let folder = folder();
    let host = FileHost::start(folder.path(), PASSWORD);
    let modes = [
        ("/site", 0o700),
        ("/site/inner", 0o700),
        ("/site/page", 0o600),
        ("/site/run", 0o700),
    ];
    for (path, mode) in modes {
        host.set_mode(path, mode);
    }
    host.set_owner("/site/page", 0, 0);
    let mut window = show_with_host(tempfile::tempdir().unwrap().path(), &host, PASSWORD, cx).await;
    window.choose_for_file(RIGHT, "site", "Permissions…");
    window.click("with-contents");
    window.click("submit-form");
    let problem = "Change a box or type a number first.";
    assert_eq!(window.problem().as_deref(), Some(problem));
    type_number(&mut window, "644");
    window.click("submit-form");
    window.wait_until("it names the file that has not changed", |window| {
        window.label("files-notice").is_some()
    });
    let notice = window.label("files-notice").unwrap();
    assert!(notice.starts_with("“page” was not changed. "), "{notice}");
    let after = modes.map(|(path, _)| host.mode(path));
    assert_eq!(after, [0o755, 0o755, 0o600, 0o644]);
}
