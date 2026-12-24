//! What the app does with the Snippets of the Vault.

mod support;

use std::{collections::BTreeMap, time::SystemTime};

use cryterm_app::Snippets;
use cryterm_vault::{Contents, Snippet, SnippetId, VaultError};
use gpui_kit::{App, AppContext, Context, Entity, Task, TestAppContext};
use support::session::Window;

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

/// Opens a window with these Snippets in its Vault.
async fn open(snippets: Vec<Snippet>, cx: &mut TestAppContext) -> (Window<'_>, Entity<Snippets>) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    let vault = window.vault(|_, cx| cx.entity());
    let entity = window.update(|_, cx| cx.new(|cx| Snippets::new(vault, cx)));
    window.change_elsewhere(|contents| contents.snippets = snippets);
    (window, entity)
}

async fn change(
    window: &mut Window<'_>,
    snippets: &Entity<Snippets>,
    change: impl FnOnce(&Snippets, &mut Context<Snippets>) -> Task<Result<(), VaultError>>,
) {
    let saved = window.update(|_, cx| snippets.update(cx, |snippets, cx| change(snippets, cx)));
    saved.await.unwrap();
}

/// The names below every Group.
fn groups(snippets: &Snippets, text: &str, cx: &App) -> Vec<(String, Vec<String>)> {
    let groups = snippets.by_group(text, cx).into_iter();
    let names = |snippets: Vec<&Snippet>| snippets.iter().map(|it| it.name.clone()).collect();
    groups
        .map(|(group, snippets)| (group.unwrap_or("-").to_owned(), names(snippets)))
        .collect()
}

fn stored(window: &mut Window) -> Contents {
    window.vault(|vault, _| vault.contents().unwrap().clone())
}

#[gpui_kit::test]
async fn sorts_by_group_and_name_and_finds_every_word(cx: &mut TestAppContext) {
    let mut deleted = snippet("deleted", "ls", Some("web"));
    deleted.deleted_at = Some(SystemTime::now());
    let all = vec![
        snippet("uptime", "uptime", None),
        snippet("restart", "systemctl restart nginx", Some("web")),
        snippet("Logs", "tail -f /var/log/nginx/error.log", Some("web")),
        snippet("dump", "pg_dump harbor", Some("Database")),
        deleted.clone(),
    ];
    let (mut window, snippets) = open(all, cx).await;
    window.update(|_, cx| {
        let snippets = snippets.read(cx);
        let group = |group: &str, names: &[&str]| {
            let names = names.iter().map(|name| (*name).to_owned());
            (group.to_owned(), names.collect::<Vec<_>>())
        };
        let everything = [
            group("Database", &["dump"]),
            group("web", &["Logs", "restart"]),
            group("-", &["uptime"]),
        ];
        assert_eq!(groups(snippets, " ", cx), everything);
        let found = [group("web", &["Logs"])];
        assert_eq!(groups(snippets, "WEB error", cx), found);
        assert!(groups(snippets, "nothing", cx).is_empty());
        assert!(snippets.groups(cx).iter().eq(["Database", "web"]));
        assert!(snippets.get(deleted.id, cx).is_none());
    });
}

#[gpui_kit::test]
async fn changes_deletes_and_adds_again(cx: &mut TestAppContext) {
    let (mut window, snippets) = open(Vec::new(), cx).await;
    let log = snippet("log", "tail log", None);
    let added = log.clone();
    change(&mut window, &snippets, |snippets, cx| {
        snippets.add(added, cx)
    })
    .await;
    assert!(stored(&mut window).snippets == [log.clone()]);

    // Another device has renamed it while the form was open.
    window.change_elsewhere(|contents| contents.snippets[0].name = "logs".to_owned());
    let shown = log.clone();
    change(&mut window, &snippets, |snippets, cx| {
        let update = |snippet: &mut Snippet| snippet.command = "tail -f log".to_owned();
        snippets.update(shown, update, cx)
    })
    .await;
    let contents = stored(&mut window);
    assert_eq!(contents.snippets[0].name, "logs");
    assert_eq!(contents.snippets[0].command, "tail -f log");
    assert!(contents.conflicts.is_empty());

    change(&mut window, &snippets, |snippets, cx| {
        snippets.delete(log.id, cx)
    })
    .await;
    assert!(stored(&mut window).snippets[0].deleted_at.is_some());
    assert_eq!(window.update(|_, cx| snippets.read(cx).list(cx).count()), 0);

    window.change_elsewhere(move |contents| contents.purge_snippet(log.id));
    let id = SnippetId::random();
    change(&mut window, &snippets, |snippets, cx| {
        let update = |snippet: &mut Snippet| snippet.name = "again".to_owned();
        snippets.add_again(log.clone(), id, update, cx)
    })
    .await;
    let expected = Snippet {
        id,
        name: "again".to_owned(),
        ..log
    };
    assert!(stored(&mut window).snippets == [expected]);
}

#[gpui_kit::test]
async fn changes_a_group_also_in_the_trash(cx: &mut TestAppContext) {
    let mut deleted = snippet("deleted", "ls", Some("web"));
    deleted.deleted_at = Some(SystemTime::now());
    let all = vec![
        snippet("restart", "systemctl restart nginx", Some("web")),
        snippet("dump", "pg_dump harbor", Some("database")),
        deleted,
    ];
    let (mut window, snippets) = open(all, cx).await;
    let groups = |window: &mut Window| -> Vec<Option<String>> {
        let snippets = stored(window).snippets.into_iter();
        snippets.map(|snippet| snippet.group).collect()
    };
    let group = |name: &str| Some(name.to_owned());
    change(&mut window, &snippets, |snippets, cx| {
        snippets.rename_group("web".to_owned(), "server".to_owned(), cx)
    })
    .await;
    let renamed = [group("server"), group("database"), group("server")];
    assert_eq!(groups(&mut window), renamed);
    change(&mut window, &snippets, |snippets, cx| {
        snippets.dissolve_group("server".to_owned(), cx)
    })
    .await;
    assert_eq!(groups(&mut window), [None, group("database"), None]);
}
