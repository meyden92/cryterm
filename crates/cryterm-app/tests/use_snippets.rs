//! Snippets beside a terminal: inserting them, running them and filling in Variables.

mod support;

use std::{collections::BTreeMap, time::Duration};

use cryterm_app::{Need, SessionState};
use cryterm_vault::{Snippet, SnippetId};
use gpui_kit::{Role, TestAppContext, px, test::TestWindowExt};
use support::{login_host::LoginHost, session::Window, vault_host::VaultHost};

const PASSWORD: &str = "invented password of the host";

/// Long enough for an input that should not come.
const WHILE: Duration = Duration::from_millis(200);

fn snippet(name: &str, command: &str) -> Snippet {
    Snippet {
        id: SnippetId::random(),
        name: name.to_owned(),
        command: command.to_owned(),
        group: None,
        defaults: BTreeMap::new(),
        deleted_at: None,
    }
}

/// Opens another tab with a Session and logs in there.
fn connect(window: &mut Window, host: &VaultHost) {
    window.sessions(|sessions, window, cx| sessions.open_another(host, window, cx));
    window.look_at_shown();
    window.wait_until("the host answers", |window| {
        window.state() != SessionState::Connecting
    });
    if window.state() == SessionState::AwaitingHostKey {
        window.click("accept-host-key");
        window.wait_for_state(SessionState::AwaitingLogin);
    }
    window.input(PASSWORD);
    window.press("enter");
    window.wait_for_state(SessionState::Connected);
}

/// Shows these Snippets beside a connected Session.
async fn open<'a>(
    host: &LoginHost,
    snippets: Vec<Snippet>,
    cx: &'a mut TestAppContext,
) -> Window<'a> {
    let atlas = host.target("atlas");
    let mut window = Window::open_with(vec![atlas.clone()], cx).await;
    window.change_elsewhere(|contents| contents.snippets = snippets);
    connect(&mut window, &atlas);
    window.click("show-snippets");
    window
}

fn wait_for_input(window: &mut Window, host: &LoginHost, expected: &str) {
    window.wait_until("the host has got the input", |_| {
        host.typed().len() >= expected.len()
    });
    assert_eq!(host.typed(), expected);
}

fn names(window: &mut Window) -> Vec<String> {
    let rows = window.elements(Role::ListBoxOption).into_iter();
    let rows = rows.filter(|row| row.path().contains(&"panel-snippets".into()));
    rows.map(|row| row.label().unwrap().to_owned()).collect()
}

fn select(window: &mut Window, name: &str) {
    let mut rows = window.elements(Role::ListBoxOption).into_iter();
    let row = rows.find(|row| row.label() == Some(name)).unwrap();
    let row = row.path().last().unwrap().clone();
    window.update(|window, cx| window.click(row, cx));
    window.settle();
}

fn is_disabled(window: &mut Window, button: &'static str) -> bool {
    window.draw();
    window.update(|window, _| window.find(button).disabled() == Some(true))
}

#[gpui_kit::test]
async fn inserts_and_runs_with_the_mouse_and_the_keyboard(cx: &mut TestAppContext) {
    let host = LoginHost::new("use-snippets-keyboard", PASSWORD);
    let snippets = vec![snippet("load", "uptime\n"), snippet("users", "who")];
    let mut window = open(&host, snippets, cx).await;
    assert_eq!(names(&mut window), ["load", "users"]);
    assert!(!window.is_there("insert-snippet"));

    select(&mut window, "load");
    window.click("insert-snippet");
    // Typing goes on behind it.
    assert_eq!(window.terminal_focused(), Some(true));
    window.input(" -p");
    wait_for_input(&mut window, &host, "uptime -p");
    window.click("run-snippet");
    assert_eq!(window.terminal_focused(), Some(true));
    wait_for_input(&mut window, &host, "uptime -puptime\r");

    // Enter never runs it.
    window.click("filter");
    window.press("down");
    window.press("down");
    window.press("enter");
    wait_for_input(&mut window, &host, "uptime -puptime\rwho");
    window.click("filter");
    window.press("enter");
    window.input("LOAD");
    assert_eq!(names(&mut window), ["load"]);
    window.hold_enter();
    window.input("!");
    wait_for_input(&mut window, &host, "uptime -puptime\rwhouptime!");
}

#[gpui_kit::test]
async fn sends_the_command_that_the_dialog_shows(cx: &mut TestAppContext) {
    let host = LoginHost::new("use-snippets-variables", PASSWORD);
    let mut logs = snippet("logs", "cd [[dir]] && docker logs [[name]] > [[dir]]/log");
    logs.defaults = BTreeMap::from([("dir".to_owned(), "/srv".to_owned())]);
    let mut window = open(&host, vec![logs], cx).await;
    select(&mut window, "logs");
    window.click("insert-snippet");
    assert_eq!(window.form_dialog().unwrap(), "Insert “logs”");
    let preview = window.label("snippet-preview").unwrap();
    assert_eq!(preview, "cd /srv && docker logs [[name]] > /srv/log");

    // The first field without a value has the keyboard.
    window.input("  ");
    window.press("enter");
    let problem = "Give “name” a value.";
    assert_eq!(window.label("value-problem").unwrap(), problem);
    window.input("web");
    let preview = window.label("snippet-preview").unwrap();
    assert_eq!(preview, "cd /srv && docker logs   web > /srv/log");
    // What the user reads counts, whatever becomes of the Snippet.
    window.change_elsewhere(|contents| contents.snippets.clear());
    window.press("enter");
    assert_eq!(window.form_dialog(), None);
    assert_eq!(window.terminal_focused(), Some(true));
    wait_for_input(&mut window, &host, &preview);
}

#[gpui_kit::test]
async fn cancels_without_an_input(cx: &mut TestAppContext) {
    let host = LoginHost::new("use-snippets-cancel", PASSWORD);
    let mut window = open(&host, vec![snippet("logs", "tail [[file]]")], cx).await;
    select(&mut window, "logs");
    window.click("run-snippet");
    assert_eq!(window.form_dialog().unwrap(), "Run “logs”");
    window.input("a.log");
    window.press("escape");
    assert_eq!(window.form_dialog(), None);
    window.watch(WHILE);
    assert_eq!(host.typed(), "");
}

#[gpui_kit::test]
async fn runs_lines_that_cannot_be_inserted(cx: &mut TestAppContext) {
    let host = LoginHost::new("use-snippets-lines", PASSWORD);
    let mut window = open(&host, vec![snippet("both", "cd /srv\nls")], cx).await;
    select(&mut window, "both");
    assert!(is_disabled(&mut window, "insert-snippet"));
    assert_eq!(
        window.label("insert-obstacle").unwrap(),
        "The shell would run these lines right away. Use Run instead."
    );
    window.press("enter");
    window.watch(WHILE);
    assert_eq!(host.typed(), "");
    window.click("run-snippet");
    wait_for_input(&mut window, &host, "{\rcd /srv\rls\r}\r");
}

#[gpui_kit::test]
async fn sends_nothing_once_the_connection_is_lost(cx: &mut TestAppContext) {
    let host = LoginHost::new("use-snippets-ended", PASSWORD);
    let mut window = open(&host, vec![snippet("logs", "tail [[file]]")], cx).await;
    assert!(!window.is_there("snippets-obstacle"));
    select(&mut window, "logs");
    window.click("run-snippet");
    window.input("a.log");
    host.hang_up();
    window.wait_for_state(SessionState::NeedsUser(Need::Password));
    assert_eq!(
        window.label("snippet-obstacle").unwrap(),
        "The session is not connected."
    );
    window.press("enter");
    assert_eq!(window.form_dialog().unwrap(), "Run “logs”");
    assert_eq!(window.label("snippet-preview").unwrap(), "tail a.log");
    window.press("escape");

    let obstacle = "Connect to use snippets.";
    assert_eq!(window.label("snippets-obstacle").unwrap(), obstacle);
    assert!(is_disabled(&mut window, "insert-snippet"));
    assert!(is_disabled(&mut window, "run-snippet"));
    window.watch(WHILE);
    assert_eq!(host.typed(), "");
}

#[gpui_kit::test]
async fn keeps_the_chosen_half_but_no_dialog_when_it_locks(cx: &mut TestAppContext) {
    let host = LoginHost::new("use-snippets-lock", PASSWORD);
    let snippets = vec![snippet("load", "uptime"), snippet("logs", "tail [[file]]")];
    let mut window = open(&host, snippets, cx).await;
    window.click("filter");
    window.input("logs");
    window.press("enter");
    window.input("a.log");
    window.press_lock();
    window.unlock();
    assert_eq!(window.form_dialog(), None);
    assert_eq!(names(&mut window), ["load", "logs"]);
    window.watch(WHILE);
    assert_eq!(host.typed(), "");

    // It is the same half beside every terminal.
    connect(&mut window, &host.target("another"));
    assert_eq!(names(&mut window), ["load", "logs"]);
    window.click("show-subject");
    assert_eq!(window.label("side-panel-host").unwrap(), "another");
    window.click_tab(1);
    assert_eq!(window.label("side-panel-host").unwrap(), "atlas");
    window.click_tab(0);
    assert!(!window.is_there("side-panel-switch"));
}

#[gpui_kit::test]
async fn inserts_from_the_palette(cx: &mut TestAppContext) {
    let host = LoginHost::new("use-snippets-palette", PASSWORD);
    let mut load = snippet("load", "uptime");
    load.group = Some("health".to_owned());
    let snippets = vec![
        snippet("logs", "tail [[file]]"),
        snippet("both", "cd /srv\nls"),
        load,
    ];
    let mut window = open(&host, snippets, cx).await;
    window.toggle_palette();
    window.input("health");
    assert_eq!(window.palette().unwrap(), ["load"]);
    window.hold_enter();
    assert_eq!(window.terminal_focused(), Some(true));
    wait_for_input(&mut window, &host, "uptime");

    window.toggle_palette();
    window.input("tail");
    window.hold_enter();
    window.input("a");
    window.hold_enter();
    window.input("!");
    wait_for_input(&mut window, &host, "uptimetail a!");

    // The shell would run the first line at once, so the user has to say so.
    window.toggle_palette();
    window.input("both");
    window.hold_enter();
    // Whoever holds the key for long has not read it yet.
    assert_eq!(window.form_dialog().unwrap(), "Run “both”");
    let reason = "The shell would run these lines right away.";
    assert_eq!(window.label("snippet-reason").unwrap(), reason);
    window.watch(WHILE);
    assert_eq!(host.typed(), "uptimetail a!");
    window.press("enter");
    wait_for_input(&mut window, &host, "uptimetail a!{\rcd /srv\rls\r}\r");

    // Nothing takes it now, so it leads to where the snippet is.
    host.hang_up();
    window.wait_for_state(SessionState::NeedsUser(Need::Password));
    window.toggle_palette();
    window.choose("uptime");
    assert_eq!(window.shown_area(), "Snippets");
    assert_eq!(window.label("side-panel-snippet").unwrap(), "load");
}

#[gpui_kit::test]
async fn a_held_enter_goes_no_further_than_the_first_step(cx: &mut TestAppContext) {
    let host = LoginHost::new("use-snippets-held", PASSWORD);
    let mut both = snippet("both", "cd [[dir]]\nls");
    both.defaults = BTreeMap::from([("dir".to_owned(), "/srv".to_owned())]);
    let snippets = vec![both, snippet("logs", "tail [[file]]")];
    let mut window = open(&host, snippets, cx).await;
    // The dialog has a value for everything already.
    window.toggle_palette();
    window.input("both");
    window.hold_enter();
    assert_eq!(window.form_dialog().unwrap(), "Run “both”");
    window.watch(WHILE);
    assert_eq!(host.typed(), "");
    window.press("escape");

    select(&mut window, "logs");
    window.click("insert-snippet");
    window.input("a");
    window.hold_enter();
    assert_eq!(window.form_dialog(), None);
    window.input("!");
    wait_for_input(&mut window, &host, "tail a!");
}

#[gpui_kit::test]
async fn makes_a_snippet_beside_the_session(cx: &mut TestAppContext) {
    let host = LoginHost::new("use-snippets-new", PASSWORD);
    let mut window = open(&host, vec![snippet("load", "uptime")], cx).await;
    window.click("panel-new-snippet");
    assert_eq!(window.shown_area(), "Snippets");
    assert_eq!(window.label("snippet-form-title").unwrap(), "New snippet");
    window.input("typed");
    window.toggle_palette();
    window.choose("new snippet");
    assert_eq!(window.dialogs(), ["Discard your changes?"]);
    window.click("answer-no");
    window.click_tab(1);
    assert_eq!(window.state(), SessionState::Connected);
}

#[gpui_kit::test]
async fn has_room_for_long_commands_in_the_smallest_window(cx: &mut TestAppContext) {
    let host = LoginHost::new("use-snippets-long", PASSWORD);
    let line = format!("echo [[a]] [[b]] [[c]] [[d]] {}", "x".repeat(9_900));
    let lines = format!("echo [[a]]\n{}", "y\n".repeat(4_900));
    let snippets = vec![snippet("line", &line), snippet("lines", &lines)];
    let mut window = open(&host, snippets, cx).await;
    window.resize(880., 540.);
    for name in ["line", "lines"] {
        select(&mut window, name);
        let panel = window.bounds("side-panel");
        assert!(panel.right() <= px(880.) && panel.size.width == px(272.));
        assert!(window.bounds("run-snippet").bottom() <= px(540.), "{name}");
        window.click("run-snippet");
        let submit = window.bounds("submit-form");
        assert!(submit.bottom() <= px(540.) && submit.right() <= px(880.));
        window.press("escape");
    }
}

#[gpui_kit::test]
async fn leads_to_the_first_snippet(cx: &mut TestAppContext) {
    let host = LoginHost::new("use-snippets-none", PASSWORD);
    let mut window = open(&host, Vec::new(), cx).await;
    let hint = window.label("no-panel-snippets");
    assert_eq!(hint.unwrap(), "No snippets yet");
}
