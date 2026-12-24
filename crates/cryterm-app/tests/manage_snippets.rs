//! Making, changing, finding and deleting Snippets.

mod support;

use std::{
    collections::BTreeMap,
    time::{Duration, SystemTime},
};

use cryterm_vault::{Conflict, ConflictId, Contents, EntryValue, Snippet, SnippetId, SnippetValue};
use gpui_kit::{Role, TestAppContext, px, test::TestWindowExt};
use support::{
    session::{Window, data_dir_with_vault},
    target,
};

fn snippet(name: &str, command: &str, group: Option<&str>) -> Snippet {
    Snippet {
        id: SnippetId::random(),
        name: name.to_owned(),
        command: command.to_owned(),
        group: group.map(str::to_owned),
        defaults: BTreeMap::new(),
        deleted_at: None,
    }
}

/// Opens a window that shows these Snippets.
async fn open(snippets: Vec<Snippet>, cx: &mut TestAppContext) -> Window<'_> {
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.change_elsewhere(|contents| contents.snippets = snippets);
    window.click_area("Snippets");
    window
}

fn contents<R>(window: &mut Window, read: impl FnOnce(&Contents) -> R) -> R {
    window.vault(|vault, _| read(vault.contents().unwrap()))
}

fn stored(window: &mut Window, name: &str) -> Snippet {
    contents(window, |contents| {
        let mut snippets = contents.snippets.iter();
        let snippet = snippets.find(|snippet| snippet.name == name);
        snippet
            .unwrap_or_else(|| panic!("no snippet {name}"))
            .clone()
    })
}

/// What the rows are called, in the order in which they are shown.
fn names(window: &mut Window) -> Vec<String> {
    let rows = window.elements(Role::ListBoxOption).into_iter();
    rows.map(|row| row.label().unwrap().to_owned()).collect()
}

fn groups(window: &mut Window) -> Vec<String> {
    let mut headings = window.elements(Role::Heading);
    headings.retain(|heading| heading.path().contains(&"snippets".into()));
    let headings = headings.into_iter();
    headings
        .map(|heading| heading.label().unwrap().to_owned())
        .collect()
}

fn select(window: &mut Window, name: &str) {
    let rows = window.elements(Role::ListBoxOption).into_iter();
    let mut rows = rows.filter(|row| row.label() == Some(name));
    let row = rows.next().unwrap().path().last().unwrap().clone();
    window.update(|window, cx| window.click(row, cx));
    window.advance_clock(Duration::ZERO);
}

fn focused_row(window: &mut Window) -> Option<String> {
    let mut rows = window.elements(Role::ListBoxOption).into_iter();
    let row = rows.find(|row| row.focused() == Some(true))?;
    Some(row.label().unwrap().to_owned())
}

fn is_focused(window: &mut Window, id: &'static str) -> bool {
    window.draw();
    window.update(|window, _| window.find(id).focused()) == Some(true)
}

/// Replaces what is in the field that has the keyboard.
fn type_anew(window: &mut Window, text: &str) {
    window.press("secondary-a");
    window.press("backspace");
    window.input(text);
}

fn fill(window: &mut Window, field: &'static str, text: &str) {
    window.click(field);
    type_anew(window, text);
}

/// What the fields for the default values are called.
fn default_fields(window: &mut Window) -> Vec<String> {
    let fields = window.elements(Role::TextInput).into_iter();
    let names = fields.filter_map(|field| field.label().map(str::to_owned));
    let prefix = "Default value for ";
    names
        .filter_map(|name| name.strip_prefix(prefix).map(str::to_owned))
        .collect()
}

/// Opens the menu of a Group with the keyboard and chooses the entry at this position.
fn choose_for_group(window: &mut Window, group: &str, position: usize) {
    let label = format!("Group {group}");
    window.wait_until("the menu has the keyboard", |window| {
        window.press("tab");
        let mut buttons = window.elements(Role::Button).into_iter();
        buttons.any(|button| button.focused() == Some(true) && button.label() == Some(&label))
    });
    window.press("enter");
    for _ in 0..=position {
        window.press("down");
    }
    window.press("enter");
}

#[gpui_kit::test]
async fn keeps_a_snippet_with_all_its_details_after_a_restart(cx: &mut TestAppContext) {
    let dir = data_dir_with_vault();
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    window.click_area("Snippets");
    assert_eq!(window.label("no-snippets").unwrap(), "No snippets yet");
    assert_eq!(
        window.label("no-snippet-selected").unwrap(),
        "Nothing selected"
    );

    window.focus("new-snippet");
    window.press("enter");
    assert_eq!(window.label("snippet-form-title").unwrap(), "New snippet");
    window.input(" Container logs ");
    window.press("tab");
    window.input("cd [[dir]]");
    window.press("enter");
    window.input("docker logs [[container]] | grep [[dir]]  ");
    assert_eq!(default_fields(&mut window), ["dir", "container"]);
    // Tab leaves the command, and nothing goes into it.
    window.press("tab");
    window.input("docker");
    window.press("tab");
    window.input(" /srv ");
    window.press("enter");

    let expected = |id| Snippet {
        id,
        name: "Container logs".to_owned(),
        command: "cd [[dir]]\ndocker logs [[container]] | grep [[dir]]".to_owned(),
        group: Some("docker".to_owned()),
        defaults: BTreeMap::from([("dir".to_owned(), " /srv ".to_owned())]),
        deleted_at: None,
    };
    assert_eq!(names(&mut window), ["Container logs"]);
    assert_eq!(focused_row(&mut window).unwrap(), "Container logs");
    let snippet = stored(&mut window, "Container logs");
    assert!(snippet == expected(snippet.id));
    window.close();

    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    window.click_area("Snippets");
    assert_eq!(groups(&mut window), ["docker"]);
    assert_eq!(window.label("more-lines").unwrap(), "+1 line");
    select(&mut window, "Container logs");
    assert!(stored(&mut window, "Container logs") == expected(snippet.id));
    let shown = window.label("snippet-command").unwrap();
    assert_eq!(shown, expected(snippet.id).command);
    assert!(window.is_there("snippet-details") && window.is_there("snippet-defaults"));
}

#[gpui_kit::test]
async fn keeps_default_values_only_of_variables_in_the_command(cx: &mut TestAppContext) {
    let mut logs = snippet("logs", "tail [[file]] [[lines]] [[file]]", None);
    let defaults = [("file", "/var/log/syslog"), ("lines", "-20")];
    let defaults = defaults.map(|(name, value)| (name.to_owned(), value.to_owned()));
    logs.defaults = defaults.into();
    let mut window = open(vec![logs], cx).await;
    select(&mut window, "logs");
    window.click("edit-snippet");
    assert_eq!(default_fields(&mut window), ["file", "lines"]);

    fill(&mut window, "snippet-command-field", "uptime");
    assert!(default_fields(&mut window).is_empty());
    assert!(!window.is_there("default-values"));
    // What was typed for it is still there when it comes back.
    fill(&mut window, "snippet-command-field", "tail [[lines]]");
    assert_eq!(default_fields(&mut window), ["lines"]);
    window.click("save-snippet");
    let logs = stored(&mut window, "logs");
    assert_eq!(logs.command, "tail [[lines]]");
    let expected = BTreeMap::from([("lines".to_owned(), "-20".to_owned())]);
    assert_eq!(logs.defaults, expected);
}

#[gpui_kit::test]
async fn names_what_is_missing_and_saves_nothing(cx: &mut TestAppContext) {
    let mut window = open(Vec::new(), cx).await;
    window.click("new-snippet");
    window.press("enter");
    let name = Some("The name is missing.".to_owned());
    let command = Some("The command is missing.".to_owned());
    assert_eq!(window.label("name-problem"), name);
    assert_eq!(window.label("command-problem"), command);
    assert!(is_focused(&mut window, "snippet-name"));

    window.input("logs");
    window.click("save-snippet");
    assert_eq!(window.label("name-problem"), None);
    assert_eq!(window.label("command-problem"), command);
    window.copy_elsewhere_and_paste(&"ä".repeat(10_001));
    window.click("save-snippet");
    assert_eq!(
        window.label("command-problem").unwrap(),
        "The command has at most 10,000 characters."
    );
    assert!(contents(&mut window, |contents| contents
        .snippets
        .is_empty()));
    window.press("backspace");
    window.click("save-snippet");
    assert_eq!(names(&mut window), ["logs"]);
}

/// Neither a row nor the side panel may grow with the command.
#[gpui_kit::test]
async fn keeps_its_shape_with_a_long_command(cx: &mut TestAppContext) {
    let long = [
        snippet("line", &"x".repeat(10_000), None),
        snippet("lines", &"y\n".repeat(5_000), None),
        snippet("name ".repeat(100).trim(), "ls", None),
    ];
    let mut window = open(long.to_vec(), cx).await;
    window.resize(880., 540.);
    let rows = window.elements(Role::ListBoxOption);
    assert_eq!(rows.len(), 3);
    for row in rows {
        assert_eq!(row.bounds().size.height, px(36.));
        assert!(row.bounds().right() <= window.bounds("side-panel").left());
    }
    for name in ["line", "lines"] {
        select(&mut window, name);
        for button in ["edit-snippet", "delete-snippet"] {
            assert!(window.bounds(button).bottom() <= px(540.), "{name}");
            assert!(window.bounds(button).right() <= px(880.), "{name}");
        }
        window.click("edit-snippet");
        assert!(window.bounds("save-snippet").bottom() <= px(540.), "{name}");
        window.click("cancel-snippet");
    }
}

#[gpui_kit::test]
async fn deletes_and_brings_back(cx: &mut TestAppContext) {
    let snippets = vec![
        snippet("logs", "ls", None),
        snippet("uptime", "uptime", None),
    ];
    let mut window = open(snippets, cx).await;
    select(&mut window, "logs");
    window.click("delete-snippet");
    assert_eq!(names(&mut window), ["uptime"]);
    assert!(stored(&mut window, "logs").deleted_at.is_some());
    let notice = "Moved to trash: “logs”";
    assert_eq!(window.label("deleted-notice").unwrap(), notice);
    window.click("undo-delete");
    assert_eq!(names(&mut window), ["logs", "uptime"]);
    assert!(stored(&mut window, "logs").deleted_at.is_none());

    select(&mut window, "logs");
    window.click("delete-snippet");
    window.click_area("Hosts");
    window.click_area("Snippets");
    assert!(!window.is_there("deleted-notice"));
}

#[gpui_kit::test]
async fn saves_a_snippet_again_that_was_deleted_elsewhere(cx: &mut TestAppContext) {
    let logs = snippet("logs", "ls", Some("files"));
    let id = logs.id;
    let mut window = open(vec![logs], cx).await;
    select(&mut window, "logs");
    window.click("edit-snippet");
    fill(&mut window, "snippet-command-field", "ls -l");
    window.change_elsewhere(move |contents| contents.purge_snippet(id));
    assert_eq!(
        window.label("entry-gone").unwrap(),
        "This snippet was deleted meanwhile."
    );
    assert_eq!(window.label("save-snippet").unwrap(), "Save as new");
    window.click("save-snippet");
    let saved = stored(&mut window, "logs");
    assert!(saved.id != id && saved.deleted_at.is_none());
    assert_eq!(saved.command, "ls -l");
    assert_eq!(saved.group.as_deref(), Some("files"));
}

#[gpui_kit::test]
async fn asks_before_what_was_typed_is_lost(cx: &mut TestAppContext) {
    let snippets = vec![
        snippet("logs", "ls", None),
        snippet("uptime", "uptime", None),
    ];
    let mut window = open(snippets, cx).await;
    select(&mut window, "logs");
    window.click("edit-snippet");
    // Without a change there is nothing to ask for.
    select(&mut window, "uptime");
    assert_eq!(window.label("side-panel-snippet").unwrap(), "uptime");

    window.click("edit-snippet");
    fill(&mut window, "snippet-name", "load");
    select(&mut window, "logs");
    assert_eq!(window.dialogs(), ["Discard your changes?"]);
    window.click("answer-no");
    assert!(window.is_there("snippet-form-title"));

    window.press_close_button();
    assert!(window.is_open());
    assert_eq!(window.dialogs().len(), 1);
    window.press("escape");

    window.click("new-snippet");
    window.click("answer-yes");
    assert_eq!(window.label("snippet-form-title").unwrap(), "New snippet");
    window.press("escape");
    assert_eq!(names(&mut window), ["logs", "uptime"]);
}

#[gpui_kit::test]
async fn shows_a_disputed_command_in_full_and_an_earlier_one(cx: &mut TestAppContext) {
    let mut logs = snippet("logs", "cd /srv\nls", None);
    let id = logs.id;
    let mut window = open(vec![logs.clone()], cx).await;
    logs.command = "cd /srv\nls -l".to_owned();
    let change =
        window.vault(|vault, cx| vault.change(move |contents| contents.snippets[0] = logs, cx));
    change.await.unwrap();
    window.change_elsewhere(move |contents| {
        let other = SnippetValue::Command("cd /tmp\nls".to_owned());
        contents.conflicts.push(Conflict {
            id: ConflictId::random(),
            at: SystemTime::now(),
            device: None,
            other: EntryValue::Snippet(id, other),
        });
    });
    assert_eq!(names(&mut window), ["logs, has a conflict"]);
    select(&mut window, "logs, has a conflict");
    let labels = window.elements(Role::Label).into_iter();
    let labels: Vec<_> = labels
        .filter_map(|label| label.label().map(str::to_owned))
        .collect();
    for both in ["Now:\ncd /srv\nls -l", "Other:\ncd /tmp\nls"] {
        assert!(labels.iter().any(|label| label == both), "{labels:?}");
    }
    window.click("keep-current");
    assert_eq!(names(&mut window), ["logs"]);

    window.click("bring-back");
    assert_eq!(stored(&mut window, "logs").command, "cd /srv\nls");
}

#[gpui_kit::test]
async fn finds_snippets_with_the_keyboard(cx: &mut TestAppContext) {
    let snippets = vec![
        snippet("Logs", "tail /var/log/nginx/error.log", Some("web")),
        snippet("restart", "systemctl restart nginx", Some("web")),
        snippet("dump", "pg_dump harbor", Some("Database")),
        snippet("uptime", "uptime", None),
    ];
    let mut window = open(snippets, cx).await;
    let all = ["dump", "Logs", "restart", "uptime"];
    assert_eq!(names(&mut window), all);
    assert_eq!(groups(&mut window), ["Database", "web", "No group"]);
    select(&mut window, "uptime");
    for (text, found) in [
        ("LOGS", ["Logs"].as_slice()),
        ("pg_", &["dump"]),
        ("data", &["dump"]),
        ("nginx web", &["Logs", "restart"]),
    ] {
        fill(&mut window, "filter", text);
        assert_eq!(names(&mut window), found, "{text}");
        assert_eq!(window.label("side-panel-snippet").unwrap(), "uptime");
    }
    assert_eq!(groups(&mut window), ["web"]);
    window.press("down");
    assert_eq!(focused_row(&mut window).unwrap(), "Logs");
    window.press("down");
    assert_eq!(focused_row(&mut window).unwrap(), "restart");
    assert_eq!(window.label("side-panel-snippet").unwrap(), "restart");

    fill(&mut window, "filter", "nginx");
    window.press("enter");
    assert_eq!(window.label("side-panel-snippet").unwrap(), "Logs");
    window.click_area("Hosts");
    window.click_area("Snippets");
    assert_eq!(names(&mut window), ["Logs", "restart"]);

    window.click("new-snippet");
    window.input("hidden");
    fill(&mut window, "snippet-command-field", "true");
    window.click("save-snippet");
    let notice = "“hidden” is hidden by the filter";
    assert_eq!(window.label("hidden-notice").unwrap(), notice);
    window.click("show-hidden");
    assert_eq!(names(&mut window).len(), 5);

    fill(&mut window, "filter", "nothing like this");
    assert_eq!(window.label("no-match").unwrap(), "No snippet matches");
    window.click("clear-filter");
    assert_eq!(names(&mut window).len(), 5);
    assert!(is_focused(&mut window, "filter"));

    window.input("nginx");
    window.press_lock();
    window.unlock();
    assert_eq!(names(&mut window).len(), 5);
}

#[gpui_kit::test]
async fn renames_merges_and_dissolves_groups(cx: &mut TestAppContext) {
    let mut trashed = snippet("trashed", "ls", Some("Homelab"));
    trashed.deleted_at = Some(SystemTime::now());
    let snippets = vec![
        snippet("logs", "ls", Some("Homelab")),
        snippet("dump", "ls", Some("Studio")),
        trashed,
    ];
    let mut host = target("snippet-groups", 22);
    host.group = Some("Homelab".to_owned());
    let mut window = Window::open_with(vec![host], cx).await;
    window.change_elsewhere(|contents| contents.snippets = snippets);
    window.click_area("Snippets");
    choose_for_group(&mut window, "Homelab", 0);
    assert_eq!(window.form_dialog().unwrap(), "Rename “Homelab”");
    type_anew(&mut window, "Lab");
    window.press("enter");
    assert_eq!(groups(&mut window), ["Lab", "Studio"]);
    let group = stored(&mut window, "trashed").group;
    assert_eq!(group.as_deref(), Some("Lab"));
    let host = contents(&mut window, |contents| contents.hosts[0].group.clone());
    assert_eq!(host.as_deref(), Some("Homelab"));

    choose_for_group(&mut window, "Lab", 0);
    type_anew(&mut window, "Studio");
    window.press("enter");
    assert_eq!(window.dialogs(), ["Merge “Lab” into “Studio”?"]);
    window.click("answer-yes");
    assert_eq!(groups(&mut window), ["Studio"]);

    choose_for_group(&mut window, "Studio", 1);
    assert_eq!(groups(&mut window), [""; 0]);
    assert_eq!(names(&mut window), ["dump", "logs"]);
    assert!(stored(&mut window, "trashed").group.is_none());
}
