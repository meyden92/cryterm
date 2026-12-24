//! Browsing the files of a Host in the Area "Files", and the connections for that.

mod support;

use std::{
    fs,
    path::Path,
    time::{Duration, SystemTime},
};

use cryterm_app::{FilesState, SessionState};
use cryterm_files_testing::FileHost;
use cryterm_vault::{
    Conflict, ConflictId, Contents, EntryValue, HostId, HostLogin, HostValue, KnownHost,
};
use gpui_kit::{Role, TestAppContext, test::ElementSnapshot};
use support::{
    files::{LEFT, RIGHT, target},
    login_host::LoginHost,
    session::Window,
    vault_host::VaultHost,
};
use tempfile::TempDir;

const PASSWORD: &str = "invented password of the host";

/// Its folder has a file and two folders, each with a file.
fn file_host() -> (TempDir, FileHost) {
    let folder = tempfile::tempdir().unwrap();
    for (inner, name) in [("etc", "hosts"), ("srv", "data")] {
        fs::create_dir(folder.path().join(inner)).unwrap();
        fs::write(folder.path().join(inner).join(name), "text").unwrap();
    }
    fs::write(folder.path().join("readme"), "text").unwrap();
    let host = FileHost::start(folder.path(), PASSWORD);
    (folder, host)
}

const AT_HOME: [&str; 3] = ["etc", "srv", "readme"];

fn state(window: &mut Window, host: HostId) -> FilesState {
    window.files(|files, _, _| files.state(host))
}

fn needs_user(window: &mut Window) -> bool {
    window.files(|files, _, _| files.needs_user())
}

/// Why the connection has ended.
#[track_caller]
fn wait_for_end(window: &mut Window) -> String {
    window.wait_until("the connection is over", |window| {
        window.is_there("files-ended")
    });
    window.hint("files-ended").unwrap()
}

/// Opens a window that shows the Host on the right and has logged in.
async fn show<'a>(host: &VaultHost, cx: &'a mut TestAppContext) -> Window<'a> {
    let mut window = Window::open_with(vec![host.clone()], cx).await;
    window.click_area("Files");
    window.show_place(RIGHT, &host.name);
    window.log_in_for_files(PASSWORD);
    window.wait_for_files(RIGHT, &AT_HOME);
    window
}

#[gpui_kit::test]
async fn shows_a_host_in_both_halves_after_one_login(cx: &mut TestAppContext) {
    let (_folder, host) = file_host();
    let atlas = target(&host, "atlas");
    let mut window = show(&atlas, cx).await;
    window.show_place(LEFT, "atlas");
    window.wait_for_files(LEFT, &AT_HOME);
    window.open_file(LEFT, "etc");
    window.wait_for_files(LEFT, &["hosts"]);
    window.wait_for_files(RIGHT, &AT_HOME);
    assert_eq!(host.logins(), 1);
    assert!(window.last_used()[0].is_some());
}

#[gpui_kit::test]
async fn closes_the_connection_that_nobody_needs(cx: &mut TestAppContext) {
    let (_folder, host) = file_host();
    let atlas = target(&host, "atlas");
    let mut window = show(&atlas, cx).await;
    window.show_place(LEFT, "atlas");
    window.wait_for_files(LEFT, &AT_HOME);
    let handle = window.files(|files, _, _| files.handle(atlas.id)).unwrap();
    window.show_place(LEFT, "This computer");
    window.settle();
    assert!(state(&mut window, atlas.id) == FilesState::Connected);
    window.show_place(RIGHT, "This computer");
    window.wait_until("the connection is closed", |window| {
        state(window, atlas.id) == FilesState::Closed
    });
    window.wait_until("the host was told", |_| handle.is_ended());
}

#[gpui_kit::test]
async fn shows_the_same_folder_after_the_connection_was_lost(cx: &mut TestAppContext) {
    let (_folder, host) = file_host();
    let atlas = target(&host, "atlas");
    let mut window = show(&atlas, cx).await;
    window.open_file(RIGHT, "srv");
    window.wait_for_files(RIGHT, &["data"]);
    host.hang_up();
    let reason = wait_for_end(&mut window);
    assert!(reason.contains("connection"), "{reason}");
    assert_eq!(window.file_names(RIGHT), Vec::<String>::new());
    // Never by itself.
    window.settle();
    assert_eq!(host.logins(), 1);
    window.click("connect-files");
    window.wait_until("the password is asked for", |window| {
        window.form_dialog().is_some()
    });
    window.input(PASSWORD);
    window.press("enter");
    window.wait_for_files(RIGHT, &["data"]);
}

#[gpui_kit::test]
async fn shows_the_folder_chosen_last_of_a_slow_host(cx: &mut TestAppContext) {
    let (_folder, host) = file_host();
    let atlas = target(&host, "atlas");
    let mut window = show(&atlas, cx).await;
    host.delay(Duration::from_millis(300));
    window.open_file(RIGHT, "srv");
    window.wait_until("it takes a while", |window| {
        window.is_there("loading-files")
    });
    window.click_button_in(RIGHT, "/");
    window.wait_for_files(RIGHT, &AT_HOME);
    window.watch(Duration::from_millis(500));
    assert_eq!(window.file_names(RIGHT), AT_HOME);
}

#[gpui_kit::test]
async fn shows_no_folder_of_a_place_that_was_left(cx: &mut TestAppContext) {
    let (_folder, host) = file_host();
    let (_other, second) = file_host();
    let hosts = [target(&host, "atlas"), target(&second, "harbor")];
    type Leave = fn(&mut Window);
    let leave: [(bool, Leave); 2] = [
        (true, |window| window.open_file(RIGHT, "srv")),
        (false, |window| window.type_path(RIGHT, Path::new("/srv"))),
    ];
    for (knows_folder, leave) in leave {
        cx.update(|cx| cx.clear_key_bindings());
        let mut window = Window::open_with(hosts.to_vec(), cx).await;
        window.click_area("Files");
        if knows_folder {
            window.show_place(RIGHT, "harbor");
            window.log_in_for_files(PASSWORD);
            window.wait_for_files(RIGHT, &AT_HOME);
        }
        window.show_atlas(PASSWORD);
        window.wait_for_files(RIGHT, &AT_HOME);
        // Keeps the connection.
        window.show_place(LEFT, "atlas");
        host.delay(Duration::from_millis(200));
        leave(&mut window);
        window.show_place(RIGHT, "harbor");
        window.watch(Duration::from_secs(2));
        assert_eq!(window.file_names(RIGHT), Vec::<String>::new());
        match knows_folder {
            true => window.log_in_again(PASSWORD),
            false => window.log_in_for_files(PASSWORD),
        }
        window.wait_for_files(RIGHT, &AT_HOME);
        host.delay(Duration::ZERO);
    }
}

#[gpui_kit::test]
async fn waits_to_ask_until_the_user_is_back(cx: &mut TestAppContext) {
    let (_folder, host) = file_host();
    let atlas = target(&host, "atlas");
    let mut window = Window::open_with(vec![atlas.clone()], cx).await;
    // As a transfer does it.
    let _hold = window.files(|files, window, cx| {
        let hold = files.hold(atlas.id);
        files.connect(&atlas, window, cx);
        hold
    });
    window.wait_until("the host asks", needs_user);
    window.settle();
    assert_eq!(window.dialogs(), Vec::<String>::new());
    window.click_area("Files");
    window.log_in_for_files(PASSWORD);
    window.wait_until("it is connected", |window| {
        state(window, atlas.id) == FilesState::Connected
    });
    assert!(!needs_user(&mut window));
}

#[gpui_kit::test]
async fn asks_for_a_code_on_the_way_and_names_the_host(cx: &mut TestAppContext) {
    let (_folder, inner) = file_host();
    let (_other, gate) = file_host();
    gate.lead_to("inner.example.com", inner.port());
    gate.ask_for_code("123456");
    let gate_target = target(&gate, "gate");
    let mut atlas = target(&inner, "atlas");
    atlas.address = "inner.example.com".to_owned();
    atlas.port = 22;
    atlas.jump_host = Some(gate_target.id);
    let mut window = Window::open_with(vec![gate_target, atlas], cx).await;
    window.click_area("Files");
    window.show_place(RIGHT, "atlas");
    window.wait_until("the key of the gate is shown", |window| {
        window.is_there("host-key")
    });
    let dialog = window.elements(Role::AlertDialog).remove(0);
    let text = dialog.description().unwrap();
    assert!(text.contains("gate") && text.contains("“Files”"), "{text}");
    window.click("accept-host-key");
    window.wait_until("the password is asked for", |window| {
        window.form_dialog().as_deref() == Some("Password for alice@gate")
    });
    window.input(PASSWORD);
    window.press("enter");
    window.wait_until("the code is asked for", |window| {
        window.is_there("question-0")
    });
    window.input("123456");
    window.press("enter");
    window.log_in_for_files(PASSWORD);
    window.wait_for_files(RIGHT, &AT_HOME);
    assert_eq!((gate.logins(), inner.logins()), (1, 1));
}

fn has_password(window: &mut Window) -> bool {
    window.vault(|vault, _| match &vault.contents().unwrap().hosts[0].login {
        HostLogin::Own(login) => login.password.is_some(),
        HostLogin::Identity(_) => false,
    })
}

#[gpui_kit::test]
async fn saves_a_password_only_once_it_was_right(cx: &mut TestAppContext) {
    let (_folder, host) = file_host();
    let atlas = target(&host, "atlas");
    let mut window = Window::open_with(vec![atlas], cx).await;
    window.click_area("Files");
    window.show_place(RIGHT, "atlas");
    window.wait_until("the key is shown", |window| window.is_there("host-key"));
    window.click("accept-host-key");
    let is_asking = |window: &mut Window| window.form_dialog().is_some();
    window.wait_until("the password is asked for", is_asking);
    window.click("save-password");
    window.focus("login-password");
    window.input("wrong");
    window.press("enter");
    window.wait_until("it is asked for again", |window| {
        let reason = window.label("password-reason");
        reason.is_some_and(|reason| reason.contains("rejected"))
    });
    assert!(!has_password(&mut window));
    window.click("save-password");
    window.focus("login-password");
    window.input(PASSWORD);
    window.press("enter");
    window.wait_for_files(RIGHT, &AT_HOME);
    window.wait_until("it is saved", has_password);
}

#[gpui_kit::test]
async fn locking_ends_only_what_is_not_connected_yet(cx: &mut TestAppContext) {
    let (_folder, host) = file_host();
    let (_other, second) = file_host();
    let (atlas, harbor) = (target(&host, "atlas"), target(&second, "harbor"));
    let mut window = Window::open_with(vec![atlas.clone(), harbor.clone()], cx).await;
    window.click_area("Files");
    window.show_place(RIGHT, "atlas");
    window.log_in_for_files(PASSWORD);
    window.wait_for_files(RIGHT, &AT_HOME);
    window.show_place(LEFT, "harbor");
    window.wait_until("harbor asks", |window| window.is_there("host-key"));
    window.press_lock();
    assert_eq!(window.dialogs(), Vec::<String>::new());
    window.assert_only_the_lock_screen_is_there();
    assert!(state(&mut window, atlas.id) == FilesState::Connected);
    assert!(matches!(
        state(&mut window, harbor.id),
        FilesState::Ended { .. }
    ));
    window.unlock();
    window.wait_for_files(RIGHT, &AT_HOME);
    window.open_file(RIGHT, "etc");
    window.wait_for_files(RIGHT, &["hosts"]);
    assert!(window.is_there("files-ended"));
    assert_eq!((host.logins(), second.logins()), (1, 0));
}

#[gpui_kit::test]
async fn asks_first_if_two_devices_disagree_on_the_way(cx: &mut TestAppContext) {
    let (_folder, host) = file_host();
    let atlas = target(&host, "atlas");
    let id = atlas.id;
    let mut window = Window::open_with(vec![atlas], cx).await;
    disagree_on_the_port(&mut window, id);
    window.click_area("Files");
    window.show_place(RIGHT, "atlas");
    let title = "Connect with the current values?".to_owned();
    assert_eq!(window.dialogs(), [title]);
    assert!(state(&mut window, id) == FilesState::AwaitingAnswer);
    window.click("answer-yes");
    window.log_in_for_files(PASSWORD);
    window.wait_for_files(RIGHT, &AT_HOME);
}

fn disagree_on_the_port(window: &mut Window, host: HostId) {
    window.change_elsewhere(move |contents: &mut Contents| {
        contents.conflicts.push(Conflict {
            id: ConflictId::random(),
            at: SystemTime::now(),
            device: None,
            other: EntryValue::Host(host, HostValue::Port(2200)),
        });
    });
}

#[gpui_kit::test]
async fn waits_to_ask_which_way_until_the_user_is_back(cx: &mut TestAppContext) {
    let (_folder, host) = file_host();
    let atlas = target(&host, "atlas");
    let mut window = Window::open_with(vec![atlas.clone()], cx).await;
    disagree_on_the_port(&mut window, atlas.id);
    // As a transfer does it.
    let _hold = window.files(|files, window, cx| {
        let hold = files.hold(atlas.id);
        files.connect(&atlas, window, cx);
        hold
    });
    window.settle();
    assert_eq!(window.dialogs(), Vec::<String>::new());
    assert!(needs_user(&mut window));
    window.click_area("Files");
    let question = ["Connect with the current values?"];
    assert_eq!(window.dialogs(), question);
    window.press_lock();
    assert_eq!(window.dialogs(), Vec::<String>::new());
    assert!(state(&mut window, atlas.id) == FilesState::Closed);
    window.unlock();
    window.show_place(RIGHT, "atlas");
    assert_eq!(window.dialogs(), question);
    window.press("escape");
    assert!(state(&mut window, atlas.id) == FilesState::Closed);
    assert!(!needs_user(&mut window));
    assert_eq!(host.logins(), 0);
}

#[gpui_kit::test]
async fn says_that_a_host_does_not_offer_sftp(cx: &mut TestAppContext) {
    let (_folder, host) = file_host();
    host.without_sftp();
    let mut window = Window::open_with(vec![target(&host, "atlas")], cx).await;
    window.click_area("Files");
    window.show_place(RIGHT, "atlas");
    window.log_in_for_files(PASSWORD);
    assert_eq!(
        wait_for_end(&mut window),
        "atlas does not offer SFTP, so its files cannot be shown."
    );
}

#[gpui_kit::test]
async fn leads_to_the_host_when_its_key_has_changed(cx: &mut TestAppContext) {
    let (_folder, host) = file_host();
    let (_other, former) = file_host();
    let atlas = target(&host, "atlas");
    let port = host.port();
    let key = former.key().clone();
    let mut window = Window::open_with(vec![atlas], cx).await;
    window.change_elsewhere(move |contents| {
        contents.known_hosts.push(KnownHost {
            address: "127.0.0.1".to_owned(),
            port,
            jump_host: None,
            keys: vec![key.to_openssh()],
        });
    });
    window.click_area("Files");
    window.show_place(RIGHT, "atlas");
    let reason = wait_for_end(&mut window);
    assert!(reason.contains("key"), "{reason}");
    window.click("show-host-keys");
    assert_eq!(window.shown_area(), "Keys");
}

#[gpui_kit::test]
async fn is_reached_from_the_host_and_the_command_palette(cx: &mut TestAppContext) {
    let (_folder, host) = file_host();
    let atlas = target(&host, "atlas");
    let mut window = Window::open_with(vec![atlas.clone()], cx).await;
    window.update(|window, cx| {
        use gpui_kit::test::TestWindowExt;
        window.render_frame(cx);
        window.click(cryterm_app::host_element_id(atlas.id), cx);
    });
    window.click("browse-files");
    assert_eq!(window.shown_area(), "Files");
    window.log_in_for_files(PASSWORD);
    window.wait_for_files(RIGHT, &AT_HOME);
    // The half that shows it already gets the keyboard.
    window.show_place(LEFT, "atlas");
    window.show_place(RIGHT, "This computer");
    window.click_area("Hosts");
    window.toggle_palette();
    window.choose("Browse files on atlas");
    window.wait_for_files(LEFT, &AT_HOME);
    window.press("down");
    assert_eq!(window.selected_files(LEFT), ["etc"]);
    assert_eq!(host.logins(), 1);
}

#[gpui_kit::test]
async fn is_reached_from_a_session_that_is_not_saved(cx: &mut TestAppContext) {
    let host = LoginHost::new("browse-quick", PASSWORD);
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.toggle_palette();
    window.choose(&format!("alice@127.0.0.1:{}", host.port()));
    window.look_at_shown();
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.click("accept-host-key");
    window.wait_for_state(SessionState::AwaitingLogin);
    window.input(PASSWORD);
    window.press("enter");
    window.wait_for_state(SessionState::Connected);
    window.click("browse-files");
    assert_eq!(window.shown_area(), "Files");
    // The key is known by now.
    window.wait_until("the password is asked for", |window| {
        window.form_dialog().is_some()
    });
    window.input(PASSWORD);
    window.press("enter");
    let reason = wait_for_end(&mut window);
    assert_eq!(
        reason,
        "127.0.0.1 does not offer SFTP, so its files cannot be shown."
    );
}

#[gpui_kit::test]
async fn offers_no_host_that_nobody_can_log_in_to(cx: &mut TestAppContext) {
    let (_folder, host) = file_host();
    let mut atlas = target(&host, "atlas");
    if let HostLogin::Own(login) = &mut atlas.login {
        login.user.clear();
    }
    let harbor = target(&host, "harbor");
    let mut window = Window::open_with(vec![atlas, harbor], cx).await;
    window.click_area("Files");
    window.open_places(RIGHT);
    let options = window.elements(Role::ListItem);
    let is_atlas = |option: &&ElementSnapshot| {
        option
            .label()
            .is_some_and(|label| label.starts_with("atlas. "))
    };
    let atlas = options.iter().find(is_atlas).unwrap();
    assert!(atlas.label().unwrap().contains("user"), "{atlas:?}");
    window.input("atlas");
    window.press("enter");
    window.settle();
    assert!(window.is_there("no-place"));
}
