//! Importing the ways to Hosts from an SSH config.

mod support;

use std::fs;

use cryterm_app::SessionState;
use cryterm_vault::{Host, KnownHost};
use gpui_kit::{Role, TestAppContext, test::TestWindowExt};
use support::{generate_key, session::Window, target, test_host::TestHost, vault_host::VaultHost};

fn write(window: &Window, name: &str, content: &str) {
    fs::write(window.ssh_dir.path().join(name), content).unwrap();
}

fn open_import(window: &mut Window) {
    let button = match window.is_there("import-first-hosts") {
        true => "import-first-hosts",
        false => "import-hosts",
    };
    window.click(button);
    window.wait_until("the preview is there", |window| {
        window.is_there("start-import")
    });
}

fn import(window: &mut Window) -> String {
    window.click("start-import");
    window.wait_until("it is imported", |window| window.is_there("import-summary"));
    window.label("import-summary").unwrap()
}

fn click_row(window: &mut Window, index: usize) {
    window.draw();
    window.update(|window, cx| window.click(("found-host", index), cx));
}

/// The name, the target and the notes of every row, after an `x` if it is chosen.
fn preview(window: &mut Window) -> Vec<String> {
    let labels = window.elements(Role::Label);
    let mut rows = window.elements(Role::ListBoxOption);
    rows.retain(|row| row.path().contains(&"found-hosts".into()));
    let rows = rows.into_iter().map(|row| {
        let cell = |id: &'static str| {
            let mut cells = labels.iter().filter(|cell| {
                cell.path().starts_with(row.path()) && cell.path().last() == Some(&id.into())
            });
            cells.next().unwrap().label().unwrap()
        };
        let chosen = if row.selected() == Some(true) {
            "x"
        } else {
            "-"
        };
        [chosen, cell("name"), cell("target"), cell("notes")].join(" | ")
    });
    rows.collect()
}

fn hosts(window: &mut Window) -> Vec<Host> {
    window.vault(|vault, _| vault.contents().unwrap().hosts.clone())
}

fn known_hosts(window: &mut Window) -> Vec<KnownHost> {
    window.vault(|vault, _| vault.contents().unwrap().known_hosts.clone())
}

/// Every Host with its Jump Host.
fn ways(window: &mut Window) -> Vec<(String, Option<String>)> {
    let hosts = hosts(window);
    let ways = hosts.iter().map(|host| {
        let jump_host = host.jump_host.map(|id| {
            let mut hosts = hosts.iter();
            hosts.find(|host| host.id == id).unwrap().name.clone()
        });
        (host.name.clone(), jump_host)
    });
    ways.collect()
}

fn stored(name: &str, address: &str) -> VaultHost {
    let mut host = target(&format!("import-jump-{name}"), 22).named(name);
    host.address = address.to_owned();
    host
}

#[gpui_kit::test]
async fn gives_every_host_one_way(cx: &mut TestAppContext) {
    let gateway = stored("gateway", "10.0.0.9");
    let mut bastion = stored("bastion", "10.0.0.1");
    bastion.jump_host = Some(gateway.id);
    let mut window = Window::open_with(vec![gateway, bastion.clone()], cx).await;
    let user = match &bastion.login {
        cryterm_vault::HostLogin::Own(login) => login.user.clone(),
        cryterm_vault::HostLogin::Identity(_) => unreachable!(),
    };
    write(
        &window,
        "config",
        &format!(
            "User {user}\n\
             Host db\n  ProxyJump a,b\n\
             Host a\n\
             Host b\n\
             Host cache\n  ProxyJump root@edge.example.com:2200\n\
             Host web\n  ProxyJump a,10.0.0.1\n\
             Host other\n  ProxyJump cache,b\n\
             Host one\n  ProxyJump two\n\
             Host two\n  ProxyJump one\n\
             Host odd\n  ProxyJump a:b:c\n"
        ),
    );
    open_import(&mut window);
    let edge = "root@edge.example.com:2200";
    let all = [
        format!("x | db | {user}@db through a → b | "),
        format!("x | a | {user}@a | "),
        format!("x | b | {user}@b through a | "),
        format!("x | cache | {user}@cache through {edge} | "),
        format!(
            "x | web | {user}@web through gateway → bastion | Reached through gateway instead of a"
        ),
        format!("x | other | {user}@other through a → b | Reached through a instead of cache"),
        format!("x | one | {user}@one through two | "),
        format!("x | two | {user}@two | ProxyJump leads in a circle and is left out"),
        format!("x | odd | {user}@odd | ProxyJump cannot be read and is left out"),
        format!("x | {edge} | {edge} | "),
        format!("- | 10.0.0.1 | {user}@10.0.0.1 | Already in the vault"),
    ];
    assert_eq!(preview(&mut window), all);

    // Another one still needs it.
    click_row(&mut window, 2);
    let needed = format!("x | b | {user}@b through a | Needed by db");
    assert_eq!(preview(&mut window)[2], needed);
    click_row(&mut window, 0);
    // The way of the other one counts now.
    let shown = preview(&mut window);
    assert_eq!(
        shown[2],
        format!("x | b | {user}@b through {edge} → cache | Needed by other")
    );
    assert_eq!(
        shown[5],
        format!("x | other | {user}@other through {edge} → cache → b | ")
    );
    click_row(&mut window, 5);
    let shown = preview(&mut window);
    assert_eq!(shown[2], format!("- | b | {user}@b | "));
    for row in [0, 2, 5] {
        click_row(&mut window, row);
    }
    assert_eq!(preview(&mut window), all);

    // Those that others need come along on their own.
    for row in [1, 2, 9] {
        click_row(&mut window, row);
    }
    let summary = import(&mut window);
    assert!(summary.starts_with("Imported: 10\n"), "{summary}");
    let (_, notes) = summary.split_once("With notes: 4\n").unwrap();
    let expected = "web: Reached through gateway instead of a\n\
                    other: Reached through a instead of cache\n\
                    two: ProxyJump leads in a circle and is left out\n\
                    odd: ProxyJump cannot be read and is left out\n\
                    Skipped: 1 (10.0.0.1)";
    assert_eq!(notes, expected);
    let expected = [
        ("gateway", None),
        ("bastion", Some("gateway")),
        ("db", Some("b")),
        ("a", None),
        ("b", Some("a")),
        ("cache", Some(edge)),
        ("web", Some("bastion")),
        ("other", Some("b")),
        ("one", Some("two")),
        ("two", None),
        ("odd", None),
        (edge, None),
    ];
    let expected = expected.map(|(name, way)| (name.to_owned(), way.map(str::to_owned)));
    assert_eq!(ways(&mut window), expected);
}

/// The Jump Host in the Vault keeps its way, whatever the config says.
#[gpui_kit::test]
async fn tells_when_a_jump_host_in_the_vault_has_another_way(cx: &mut TestAppContext) {
    let relay = stored("relay", "10.0.0.9");
    let direct = stored("direct", "10.0.0.1");
    let mut behind = stored("behind", "10.0.0.2");
    behind.jump_host = Some(relay.id);
    let mut outer = stored("outer", "10.0.0.3");
    outer.jump_host = Some(direct.id);
    let user = direct.user().to_owned();
    let mut window = Window::open_with(vec![relay, direct, behind, outer], cx).await;
    write(
        &window,
        "config",
        &format!(
            "User {user}\n\
             Host one\n  ProxyJump 10.0.0.1\n\
             Host two\n  ProxyJump 10.0.0.2\n\
             Host three\n  ProxyJump 10.0.0.3\n\
             Host four\n  ProxyJump 10.0.0.9\n\
             Host five\n  ProxyJump 10.0.0.2,a\n\
             Host a\n\
             Host gw\n\
             Host 10.0.0.1\n  ProxyJump gw\n\
             Host 10.0.0.3\n  ProxyJump 10.0.0.1\n"
        ),
    );
    open_import(&mut window);
    let shown = preview(&mut window);
    let expected = [
        format!("x | one | {user}@one through direct | Reached without gw"),
        format!("x | two | {user}@two through relay → behind | Reached through relay as well"),
        format!("x | three | {user}@three through direct → outer | Reached without gw"),
        format!("x | four | {user}@four through relay | "),
        format!(
            "x | five | {user}@five through relay → behind → a | Reached through relay as well"
        ),
    ];
    assert_eq!(shown[..5], expected);
}

/// `d` is needed at first, but not over `e` once the list for `x` counts.
#[gpui_kit::test]
async fn brings_along_only_what_a_chosen_host_needs(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    write(
        &window,
        "config",
        "Host db\n  ProxyJump x\nHost x\n  ProxyJump c,d\nHost c\n\
         Host d\n  ProxyJump e\nHost e\n  ProxyJump f\nHost f\n\
         Host *\n  User dev\n",
    );
    open_import(&mut window);
    for row in 1..6 {
        click_row(&mut window, row);
    }
    let shown = preview(&mut window);
    let chosen = shown.iter().map(|row| row.starts_with("x | "));
    assert_eq!(
        chosen.collect::<Vec<_>>(),
        [true, true, true, true, false, false],
        "{shown:#?}"
    );
    assert_eq!(import(&mut window).lines().next(), Some("Imported: 4"));
}

/// The same gate for every Host, also in the config for the gate itself.
#[gpui_kit::test]
async fn takes_over_host_keys_for_the_way(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    write(
        &window,
        "config",
        "Host gate\nHost db\nHost one\n  ProxyJump two\nHost two\n  ProxyJump one\n\
         Host *\n  ProxyJump gate\n",
    );
    let key = generate_key("import-jump-known", "").with_extension("pub");
    let key = fs::read_to_string(key).unwrap();
    let key = key.trim().strip_suffix(" test").unwrap();
    write(&window, "known_hosts", &format!("gate,db,two {key}\n"));
    open_import(&mut window);
    import(&mut window);
    let imported = hosts(&mut window);
    let gate = imported[0].id;
    let known = |address: &str, jump_host| KnownHost {
        address: address.to_owned(),
        port: 22,
        jump_host,
        keys: vec![key.to_owned()],
    };
    // The key of the last one belongs to a way that it does not have.
    assert!(known_hosts(&mut window) == [known("gate", None), known("db", Some(gate))]);
    window.click("finish-import");

    // The Vault has them all by now.
    open_import(&mut window);
    let shown = preview(&mut window);
    assert_eq!(shown.len(), 4);
    let mut shown = shown.iter();
    assert!(shown.all(|row| row.starts_with("- ") && row.contains("Already in the vault")));
    click_row(&mut window, 1);
    import(&mut window);
    let hosts = hosts(&mut window);
    assert_eq!(hosts.len(), 5);
    assert!(hosts[4].name == "db" && hosts[4].jump_host == Some(gate));
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn connects_over_an_imported_jump_host(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::open_with(Vec::new(), cx).await;
    let key = host.key_path().canonicalize().unwrap();
    write(
        &window,
        "config",
        &format!(
            "Host cellar\n  HostName hidden-host\n  ProxyJump atlas\n\
             Host atlas\n  HostName 127.0.0.1\n  Port 52222\n\
             Host *\n  User dev\n  IdentityFile {}\n",
            key.display()
        ),
    );
    write(
        &window,
        "known_hosts",
        &format!(
            "[127.0.0.1]:52222 {}\nhidden-host {}\n",
            host.host_key(),
            host.hidden_host_key()
        ),
    );
    open_import(&mut window);
    assert_eq!(import(&mut window), "Imported: 2");
    let cellar = hosts(&mut window).remove(0);
    window.sessions(|sessions, window, cx| sessions.connect(&cellar, window, cx));
    window.look_at_shown();
    window.wait_until("it is connected without a question", |window| {
        let state = window.state();
        assert_ne!(state, SessionState::AwaitingHostKey);
        state == SessionState::Connected
    });
}
