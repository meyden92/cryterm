//! Snippets on Hosts on which a mistake is expensive.

mod support;

use std::{collections::BTreeMap, time::Duration};

use cryterm_app::SessionState;
use cryterm_vault::{HostId, Snippet, SnippetId};
use gpui_kit::{OperatingSystem, Role, TestAppContext, test::TestWindowExt};
use support::{
    login_host::LoginHost,
    session::{Keys, Window, run_on},
    splits::{PASSWORD, SPLIT_RIGHT, log_in, log_in_once, split_known, start},
};

const BROADCAST: Keys = ("cmd-shift-i", "ctrl-shift-i");
const CONFIRM: &str = "secondary-enter";
const TIME_TO_READ: Duration = Duration::from_millis(500);
/// Long enough for an input that should not come.
const WHILE: Duration = Duration::from_millis(300);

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

/// Shows these Snippets beside a Session with a production Host.
async fn open<'a>(
    host: &LoginHost,
    snippets: Vec<Snippet>,
    cx: &'a mut TestAppContext,
) -> Window<'a> {
    let mut atlas = host.target("atlas");
    atlas.is_production = true;
    let mut window = Window::open_with(vec![atlas.clone()], cx).await;
    window.change_elsewhere(|contents| contents.snippets = snippets);
    window.sessions(|sessions, window, cx| sessions.open_another(&atlas, window, cx));
    log_in(&mut window);
    window.click("show-snippets");
    window
}

/// Selects a Snippet beside the terminal or in the Area.
fn select(window: &mut Window, name: &str) {
    let mut rows = window.elements(Role::ListBoxOption).into_iter();
    let row = rows.find(|row| row.label() == Some(name)).unwrap();
    let row = row.path().last().unwrap().clone();
    window.update(|window, cx| window.click(row, cx));
    window.settle();
}

/// Opens the dialog for the Hosts of the only Snippet, "update".
fn open_hosts_dialog(window: &mut Window) {
    window.click_tab(0);
    window.click_area("Snippets");
    select(window, "update");
    window.click("run-on-hosts");
    assert_eq!(window.form_dialog().unwrap(), "Run “update” on hosts");
}

fn hosts_to_choose(window: &mut Window) -> Vec<String> {
    let boxes = window.elements(Role::CheckBox).into_iter();
    let labels = boxes.filter_map(|it| it.label().map(str::to_owned));
    labels.filter(|it| !it.starts_with("All shown")).collect()
}

fn tick(window: &mut Window, name: &str) {
    let mut boxes = window.elements(Role::CheckBox).into_iter();
    let ticked = boxes.find(|it| it.label().is_some_and(|label| label.starts_with(name)));
    let id = ticked.unwrap().path().last().unwrap().clone();
    window.update(|window, cx| window.click(id, cx));
    window.settle();
}

fn mark(window: &mut Window, id: HostId, is_production: bool) {
    window.change_elsewhere(move |contents| {
        let mut hosts = contents.hosts.iter_mut();
        let host = hosts.find(|host| host.id == id).unwrap();
        host.is_production = is_production;
    });
}

fn asks_about(window: &mut Window) -> Option<String> {
    window.label("production-hosts")
}

#[track_caller]
fn assert_typed(window: &mut Window, host: &LoginHost, expected: &str) {
    window.wait_until("the host gets the input", |_| {
        host.typed().len() >= expected.len()
    });
    window.watch(WHILE);
    assert_eq!(host.typed(), expected);
}

/// Neither Enter nor a click that comes too soon does anything.
#[track_caller]
fn assert_waits(window: &mut Window, host: &LoginHost, typed: &str) {
    window.click("submit-form");
    window.press("enter");
    window.watch(WHILE);
    assert!(window.form_dialog().is_some());
    assert_eq!(host.typed(), typed);
}

#[gpui_kit::test]
async fn asks_beside_the_terminal_whatever_the_snippet_does(cx: &mut TestAppContext) {
    let host = LoginHost::new("snippets-production-panel", PASSWORD);
    let snippets = vec![snippet("clean", "rm -rf cache"), snippet("load", "uptime")];
    let mut window = open(&host, snippets, cx).await;
    select(&mut window, "load");
    window.click("insert-snippet");
    assert_eq!(window.form_dialog().unwrap(), "Insert “load”");
    assert_eq!(
        asks_about(&mut window).unwrap(),
        "Production. This goes to atlas. Enter alone does nothing."
    );
    assert_waits(&mut window, &host, "");
    window.press("escape");
    assert_eq!(window.form_dialog(), None);

    window.click("insert-snippet");
    window.advance_clock(TIME_TO_READ);
    window.click("submit-form");
    assert_typed(&mut window, &host, "uptime");
    assert_eq!(window.terminal_focused(), Some(true));

    // Nothing asks again about a risky one.
    select(&mut window, "clean");
    window.click("run-snippet");
    assert_waits(&mut window, &host, "uptime");
    window.press(CONFIRM);
    assert_eq!(window.form_dialog(), None);
    assert!(!window.is_there("risky-input"));
    assert_typed(&mut window, &host, "uptimerm -rf cache\r");
}

#[gpui_kit::test]
async fn asks_in_the_palette_and_in_a_field(cx: &mut TestAppContext) {
    let host = LoginHost::new("snippets-production-palette", PASSWORD);
    let snippets = vec![snippet("load", "uptime"), snippet("logs", "tail [[file]]")];
    let mut window = open(&host, snippets, cx).await;
    window.toggle_palette();
    window.choose("uptime");
    assert_eq!(window.form_dialog().unwrap(), "Insert “load”");
    assert_waits(&mut window, &host, "");
    window.press(CONFIRM);
    assert_typed(&mut window, &host, "uptime");

    window.toggle_palette();
    window.choose("tail");
    // It still needs a value.
    window.press(CONFIRM);
    assert!(window.is_there("value-problem"));
    window.input("a");
    assert_waits(&mut window, &host, "uptime");
    window.press(CONFIRM);
    assert_typed(&mut window, &host, "uptimetail a");
}

#[gpui_kit::test]
async fn runs_on_no_host_until_all_are_confirmed(cx: &mut TestAppContext) {
    let hosts = start("snippets-production-hosts", ["atlas", "birch", "cedar"]);
    let targets = hosts.iter().map(|(_, target)| target.clone());
    let mut window = Window::open_with(targets.collect(), cx).await;
    log_in_once(&mut window, &hosts);
    let update = snippet("update", "apt upgrade");
    window.change_elsewhere(|contents| contents.snippets = vec![update]);
    mark(&mut window, hosts[1].1.id, true);
    open_hosts_dialog(&mut window);
    let labels = hosts_to_choose(&mut window);
    assert!(labels[0].starts_with("atlas, alice@"), "{labels:?}");
    assert!(
        labels[1].starts_with("birch, production, alice@"),
        "{labels:?}"
    );
    tick(&mut window, "atlas");
    assert_eq!(asks_about(&mut window), None);
    tick(&mut window, "birch");
    assert_eq!(
        asks_about(&mut window).unwrap(),
        "Production. This goes to birch. Enter alone does nothing."
    );
    let connections = hosts.each_ref().map(|(host, _)| host.connections());
    window.update(|window, cx| window.within("choose-hosts").click("filter", cx));
    window.input("cedar");
    assert!(window.is_there("hidden-hosts"));
    window.press(CONFIRM);
    assert!(window.form_dialog().is_some());
    window.press("secondary-a");
    window.press("backspace");
    assert_waits(&mut window, &hosts[0].0, "");
    let now = hosts.each_ref().map(|(host, _)| host.connections());
    assert_eq!(now, connections);
    window.advance_clock(TIME_TO_READ);
    window.click("submit-form");
    for (host, _) in &hosts[..2] {
        assert_typed(&mut window, host, "apt upgrade\r");
    }
    assert_eq!(hosts[2].0.typed(), "");
    assert_eq!(window.form_dialog(), None);

    // Without a production host, Enter is enough.
    open_hosts_dialog(&mut window);
    tick(&mut window, "cedar");
    window.press("enter");
    assert_typed(&mut window, &hosts[2].0, "apt upgrade\r");
}

#[gpui_kit::test]
async fn takes_no_held_enter_for_an_answer(cx: &mut TestAppContext) {
    // As X11 tells of keys that are held.
    run_on(OperatingSystem::Linux, cx);
    let host = LoginHost::new("snippets-production-held", PASSWORD);
    let mut window = open(&host, vec![snippet("load", "uptime")], cx).await;
    window.toggle_palette();
    window.input("uptime");
    window.key_down("enter");
    window.key_down(CONFIRM);
    window.watch(WHILE);
    assert_eq!(window.form_dialog().unwrap(), "Insert “load”");
    window.key_up("enter");

    window.key_down(CONFIRM);
    assert_eq!(window.form_dialog(), None);
    window.key_down("enter");
    assert_typed(&mut window, &host, "uptime");
    window.key_up("enter");
    window.press("enter");
    assert_typed(&mut window, &host, "uptime\r");
}

#[gpui_kit::test]
async fn shows_the_line_that_the_snippet_goes_into(cx: &mut TestAppContext) {
    let host = LoginHost::new("snippets-production-line", PASSWORD);
    let mut window = open(&host, vec![snippet("load", "uptime")], cx).await;
    select(&mut window, "load");
    // Output without a line break at its end.
    let mut line = "output ".repeat(100) + "$ rm";
    host.write(&line);
    window.wait_until("the terminal shows it", |window| {
        window.screen().contains("$ rm")
    });
    for button in ["insert-snippet", "run-snippet"] {
        window.click(button);
        // The host can still show what was typed before.
        host.write(" -rf");
        line += " -rf";
        window.wait_until("the dialog shows the line", |window| {
            window.label("snippet-line").as_ref() == Some(&line)
        });
        assert_eq!(window.label("snippet-preview").unwrap(), "uptime");
        let [text, shown] = window.update(|window, _| {
            let text = window.within("snippet-line").find("command-text").bounds();
            [text, window.find("snippet-line").bounds()]
        });
        assert!(text.top() < shown.top() && text.bottom() <= shown.bottom());
        window.press("escape");
    }
}

#[gpui_kit::test]
async fn waits_for_the_answer_to_an_open_question(cx: &mut TestAppContext) {
    let host = LoginHost::new("snippets-production-question", PASSWORD);
    let mut window = open(&host, vec![snippet("load", "uptime")], cx).await;
    select(&mut window, "load");
    window.click("run-snippet");
    window.press("escape");
    window.click("terminal");
    window.input("reboot");
    window.press("enter");
    assert!(window.is_there("risky-input"));
    assert_eq!(
        window.label("snippets-obstacle").unwrap(),
        "Answer the question above the terminals first."
    );
    window.click("run-snippet");
    assert_eq!(window.form_dialog(), None);
    window.press("escape");
    assert!(!window.is_there("snippets-obstacle"));
    window.click("run-snippet");
    window.press(CONFIRM);
    assert_typed(&mut window, &host, "rebootuptime\r");

    window.click("terminal");
    window.input("reboot");
    window.press("enter");
    assert!(window.is_there("risky-input"));
    window.toggle_palette();
    window.choose("uptime");
    assert_eq!(window.shown_area(), "Snippets");
    assert_typed(&mut window, &host, "rebootuptime\rreboot");
}

#[gpui_kit::test]
async fn does_not_run_beside_an_open_question(cx: &mut TestAppContext) {
    let hosts = start("snippets-production-beside", ["atlas", "birch"]);
    let targets = hosts.iter().map(|(_, target)| target.clone());
    let mut window = Window::open_with(targets.collect(), cx).await;
    log_in_once(&mut window, &hosts);
    let update = snippet("update", "apt upgrade");
    window.change_elsewhere(|contents| contents.snippets = vec![update]);
    mark(&mut window, hosts[0].1.id, true);
    hosts[1].0.set_answers(false);
    open_hosts_dialog(&mut window);
    tick(&mut window, "birch");
    window.press("enter");
    window.click_tab(1);
    split_known(&mut window, SPLIT_RIGHT, "atlas");
    window.input("reboot");
    window.press("enter");
    assert!(window.is_there("risky-input"));
    hosts[1].0.set_answers(true);
    window.wait_until("birch is connected", |window| {
        window.is_there("snippet-not-run")
    });
    assert!(window.is_there("risky-input"));
    assert_eq!(hosts[1].0.typed(), "");
}

#[gpui_kit::test]
async fn follows_a_mark_while_the_dialog_is_open(cx: &mut TestAppContext) {
    let host = LoginHost::new("snippets-production-mark", PASSWORD);
    let mut window = open(&host, vec![snippet("logs", "tail [[file]]")], cx).await;
    let atlas = window.vault(|vault, _| vault.contents().unwrap().hosts[0].clone());
    mark(&mut window, atlas.id, false);
    host.write("$ ");
    window.wait_until("the prompt is there", |window| {
        window.screen().contains('$')
    });
    select(&mut window, "logs");
    window.click("run-snippet");
    window.input("a");
    assert_eq!(asks_about(&mut window), None);
    assert_eq!(window.label("snippet-line"), None);
    window.advance_clock(TIME_TO_READ);
    mark(&mut window, atlas.id, true);
    assert_eq!(window.label("snippet-line").as_deref(), Some("$"));
    assert_waits(&mut window, &host, "");
    mark(&mut window, atlas.id, false);
    window.press("enter");
    assert_typed(&mut window, &host, "tail a\r");
}

#[gpui_kit::test]
async fn does_not_run_on_a_host_that_is_marked_while_it_connects(cx: &mut TestAppContext) {
    let hosts = start("snippets-production-late", ["atlas", "birch"]);
    let targets = hosts.iter().map(|(_, target)| target.clone());
    let mut window = Window::open_with(targets.collect(), cx).await;
    log_in_once(&mut window, &hosts);
    let update = snippet("update", "apt upgrade");
    window.change_elsewhere(|contents| contents.snippets = vec![update]);
    let [atlas, birch] = hosts.each_ref().map(|(_, target)| target);
    // The user has confirmed it for this one only.
    mark(&mut window, birch.id, true);
    for (host, _) in &hosts {
        host.set_answers(false);
    }
    open_hosts_dialog(&mut window);
    tick(&mut window, "atlas");
    tick(&mut window, "birch");
    window.press(CONFIRM);
    mark(&mut window, atlas.id, true);
    for (host, _) in &hosts {
        host.set_answers(true);
    }
    assert_typed(&mut window, &hosts[1].0, "apt upgrade\r");
    window.click_tab(1);
    window.look_at_shown();
    window.wait_for_state(SessionState::Connected);
    let notice = "The snippet has not run.";
    assert_eq!(window.label("snippet-not-run").unwrap(), notice);
    window.click("dismiss-snippet-not-run");
    assert!(!window.is_there("snippet-not-run"));
    assert_eq!(hosts[0].0.typed(), "");
}

#[gpui_kit::test]
async fn goes_only_to_the_active_terminal_of_a_broadcast(cx: &mut TestAppContext) {
    let hosts = start("snippets-production-broadcast", ["atlas", "birch"]);
    let targets = hosts.iter().map(|(_, target)| target.clone());
    let mut window = Window::open_with(targets.collect(), cx).await;
    log_in_once(&mut window, &hosts);
    let snippets = vec![snippet("load", "uptime")];
    window.change_elsewhere(|contents| contents.snippets = snippets);
    window.sessions(|sessions, window, cx| sessions.open_another(&hosts[0].1, window, cx));
    window.look_at_shown();
    window.wait_for_state(SessionState::Connected);
    split_known(&mut window, SPLIT_RIGHT, "birch");
    window.press_keys(BROADCAST);
    window.input("x");
    for (host, _) in &hosts {
        assert_typed(&mut window, host, "x");
    }
    window.click("show-snippets");
    select(&mut window, "load");
    window.click("run-snippet");
    assert_typed(&mut window, &hosts[1].0, "xuptime\r");
    assert_eq!(hosts[0].0.typed(), "x");
}
