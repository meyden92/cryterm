//! Making, changing, copying and deleting Port Forwards.

mod support;

use std::time::{Duration, SystemTime};

use cryterm_vault::{Contents, Endpoint, ForwardRule, HostId, PortForward, PortForwardId};
use gpui_kit::{Role, TestAppContext, test::TestWindowExt};
use support::{
    session::{Window, data_dir_with_hosts},
    vault_host::{VaultHost, VaultKey},
};

/// Something that the user does.
type Step = fn(&mut Window);

/// A Host that nobody connects to. Every test uses a name of its own.
fn host(test: &str, name: &str) -> VaultHost {
    let key = VaultKey::generate(&format!("port-forwards-{test}-{name}"));
    VaultHost::new("192.0.2.10", 22, "alice", key).named(name)
}

fn endpoint(address: &str, port: u16) -> Endpoint {
    Endpoint {
        address: address.to_owned(),
        port,
    }
}

fn local(name: &str, host: HostId) -> PortForward {
    PortForward {
        id: PortForwardId::random(),
        name: name.to_owned(),
        host,
        rule: ForwardRule::Local {
            bind: endpoint("127.0.0.1", 5432),
            destination: endpoint("db.internal", 5432),
        },
        reconnects: true,
        deleted_at: None,
    }
}

fn change(window: &mut Window, change: impl FnOnce(&mut Contents) + Send + 'static) {
    window.vault(|vault, cx| vault.change(change, cx).detach());
    window.advance_clock(Duration::ZERO);
}

fn stored(window: &mut Window) -> Vec<PortForward> {
    window.vault(|vault, _| {
        let contents = vault.contents().expect("the vault is open");
        contents.port_forwards.clone()
    })
}

/// Opens the unlocked window with these in the Vault and the Area "Forwarding".
async fn open<'a>(
    hosts: Vec<VaultHost>,
    forwards: Vec<PortForward>,
    cx: &'a mut TestAppContext,
) -> Window<'a> {
    let mut window = Window::open_with(hosts, cx).await;
    change(&mut window, |contents| contents.port_forwards = forwards);
    window.click_area("Forwarding");
    window
}

/// Every row of the list with its cells, and whether it is selected.
fn rows(window: &mut Window) -> Vec<(Vec<String>, bool)> {
    let cells = window.elements(Role::Label);
    let rows = window.elements(Role::ListBoxOption).into_iter();
    rows.filter(|row| row.path().contains(&"port-forwards".into()))
        .map(|row| {
            let cells = cells
                .iter()
                .filter(|cell| cell.path().starts_with(row.path()));
            let cells = cells.map(|cell| cell.label().unwrap().to_owned()).collect();
            (cells, row.selected() == Some(true))
        })
        .collect()
}

/// The names in the list, the selected one with a star.
fn names(window: &mut Window) -> Vec<String> {
    let rows = rows(window).into_iter();
    rows.map(|(cells, is_selected)| format!("{}{}", cells[0], if is_selected { "*" } else { "" }))
        .collect()
}

fn select(window: &mut Window, name: &str) {
    let mut rows = window.elements(Role::ListBoxOption).into_iter();
    let row = rows.find(|row| row.label() == Some(name)).expect("the row");
    let id = row.path().last().unwrap().clone();
    window.update(|window, cx| window.click(id, cx));
    window.advance_clock(Duration::ZERO);
}

/// Replaces what is in the field.
fn fill(window: &mut Window, field: &'static str, text: &str) {
    window.focus(field);
    window.press("secondary-a");
    window.press("backspace");
    window.input(text);
}

/// Presses a button with the keyboard.
fn press(window: &mut Window, button: &'static str) {
    window.focus(button);
    window.press("enter");
}

/// Chooses the only Host whose name or login contains the text, with the keyboard.
fn choose_host(window: &mut Window, text: &str) {
    press(window, "choose-host");
    window.input(text);
    window.press("down");
    window.press("enter");
}

/// The entries and panels that show the mark of a production Host, sorted.
fn marked(window: &mut Window) -> Vec<String> {
    window.draw();
    let mut around = window.elements(Role::ListBoxOption);
    around.extend(window.elements(Role::Complementary));
    let mut marks = window.elements(Role::Label);
    marks.retain(|mark| mark.label() == Some("Production"));
    let marks = marks.iter().filter_map(|mark| {
        let mut around = around.iter();
        let around = around.find(|element| mark.path().starts_with(element.path()))?;
        Some(around.label()?.to_owned())
    });
    let mut marks: Vec<_> = marks.collect();
    marks.sort();
    marks
}

fn has_focus(window: &mut Window, field: &'static str) -> bool {
    window.draw();
    window.update(|window, _| window.find(field).focused() == Some(true))
}

/// Of every kind one, by keyboard alone.
#[gpui_kit::test]
async fn keeps_port_forwards_of_every_kind_after_a_restart(cx: &mut TestAppContext) {
    let (atlas, harbor) = (host("restart", "atlas"), host("restart", "harbor"));
    let dir = data_dir_with_hosts(vec![atlas.clone(), harbor.clone()]);
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    window.click_area("Forwarding");
    let title = Some("No port forwards yet".to_owned());
    assert_eq!(window.label("no-port-forwards"), title);
    assert!(window.is_there("no-port-forward-selected"));

    press(&mut window, "new-port-forward");
    assert_eq!(
        window.label("port-forward-form-title").unwrap(),
        "New port forward"
    );
    window.input(" database ");
    choose_host(&mut window, "atlas");
    fill(&mut window, "listen-port", " 15432 ");
    fill(&mut window, "destination-address", " db.internal ");
    fill(&mut window, "destination-port", "5432");
    window.press("enter");
    assert!(!window.is_there("port-forward-form-title"));

    window.toggle_palette();
    window.choose("New port forward");
    window.focus("kind-local");
    window.press("right");
    choose_host(&mut window, "harbor");
    fill(&mut window, "listen-port", "8080");
    fill(&mut window, "destination-address", "::1");
    fill(&mut window, "destination-port", "3000");
    press(&mut window, "save-port-forward");

    press(&mut window, "new-port-forward");
    choose_host(&mut window, "atlas");
    // What is typed here goes with the change of the kind.
    fill(&mut window, "destination-address", "db.internal");
    window.focus("kind-local");
    window.press("right");
    window.press("right");
    assert!(!window.is_there("destination-address"));
    fill(&mut window, "listen-address", "localhost");
    fill(&mut window, "listen-port", "1080");
    window.focus("forward-reconnects");
    window.press("space");
    press(&mut window, "save-port-forward");

    let created = stored(&mut window);
    let expected = [
        PortForward {
            id: created[0].id,
            rule: ForwardRule::Local {
                bind: endpoint("127.0.0.1", 15432),
                destination: endpoint("db.internal", 5432),
            },
            ..local("database", atlas.id)
        },
        PortForward {
            id: created[1].id,
            rule: ForwardRule::Remote {
                bind: endpoint("127.0.0.1", 8080),
                destination: endpoint("::1", 3000),
            },
            ..local("8080 → [::1]:3000", harbor.id)
        },
        PortForward {
            id: created[2].id,
            rule: ForwardRule::Dynamic {
                bind: endpoint("localhost", 1080),
            },
            reconnects: false,
            ..local("SOCKS5 on 1080", atlas.id)
        },
    ];
    assert_eq!(created, expected);

    window.close();
    cx.update(|cx| cx.clear_key_bindings());
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    window.click_area("Forwarding");
    assert_eq!(stored(&mut window), created);
    let cells: Vec<_> = rows(&mut window).into_iter().map(|row| row.0).collect();
    let expected = [
        [
            "8080 → [::1]:3000",
            "Stopped",
            "Remote",
            "harbor: 127.0.0.1:8080",
            "[::1]:3000",
            "harbor",
        ],
        [
            "database",
            "Stopped",
            "Local",
            "127.0.0.1:15432",
            "db.internal:5432",
            "atlas",
        ],
        [
            "SOCKS5 on 1080",
            "Stopped",
            "Dynamic",
            "localhost:1080",
            "Any (SOCKS5)",
            "atlas",
        ],
    ];
    assert_eq!(cells, expected);

    // From the button to the row above the selected one.
    window.focus("new-port-forward");
    window.press("tab");
    window.press("down");
    let details = "Kind: Local\nListens on: 127.0.0.1:15432\nDestination: db.internal:5432\n\
                   Host: atlas\nReconnect automatically: On";
    assert_eq!(window.label("port-forward-details").unwrap(), details);
    press(&mut window, "edit-port-forward");
    let title = window.label("port-forward-form-title");
    assert_eq!(title.unwrap(), "Edit port forward");
    fill(&mut window, "listen-port", "15433");
    window.press("enter");
    let changed = stored(&mut window);
    let mut expected = created[0].clone();
    expected.rule = ForwardRule::Local {
        bind: endpoint("127.0.0.1", 15433),
        destination: endpoint("db.internal", 5432),
    };
    assert_eq!(changed[0], expected);
    assert_eq!(changed[1..], created[1..]);
}

#[gpui_kit::test]
async fn follows_the_ports_until_it_gets_a_name(cx: &mut TestAppContext) {
    let atlas = host("names", "atlas");
    let forward = local("5432 → db.internal:5432", atlas.id);
    let mut window = open(vec![atlas], vec![forward], cx).await;
    select(&mut window, "5432 → db.internal:5432");
    window.click("edit-port-forward");
    fill(&mut window, "listen-port", "15432");
    window.press("enter");
    assert_eq!(names(&mut window), ["15432 → db.internal:5432*"]);

    // It gets a name elsewhere meanwhile.
    window.click("edit-port-forward");
    change(&mut window, |contents| {
        contents.port_forwards[0].name = "database".to_owned();
    });
    fill(&mut window, "listen-port", "5432");
    window.press("enter");
    assert_eq!(names(&mut window), ["database*"]);
    let rule = local("", HostId::random()).rule;
    assert!(stored(&mut window)[0].rule == rule);

    window.click("edit-port-forward");
    fill(&mut window, "forward-name", " ");
    window.press("enter");
    assert_eq!(names(&mut window), ["5432 → db.internal:5432*"]);
}

#[gpui_kit::test]
async fn names_what_is_wrong_beside_the_field(cx: &mut TestAppContext) {
    let mut window = open(vec![host("wrong", "atlas")], Vec::new(), cx).await;
    window.click("new-port-forward");
    // From the last wrong field to the first.
    let no_address = "The address is missing.";
    let no_ip = "The address to listen on is an IP address or localhost.";
    let no_port = "The port is a number from 1 to 65535.";
    fill(&mut window, "listen-address", "");
    window.press("enter");
    let problems = [
        ("host-problem", "Choose a host."),
        ("listen-address-problem", no_address),
        ("listen-port-problem", no_port),
        ("destination-address-problem", no_address),
        ("destination-port-problem", no_port),
    ];
    let shown = |window: &mut Window| -> Vec<(&str, String)> {
        let ids = problems.iter().map(|(id, _)| *id);
        ids.filter_map(|id| Some((id, window.label(id)?))).collect()
    };
    let expected = |problems: &[(&'static str, &str)]| -> Vec<(&str, String)> {
        let problems = problems.iter();
        problems
            .map(|(id, text)| (*id, (*text).to_owned()))
            .collect()
    };
    assert_eq!(shown(&mut window), expected(&problems));
    assert!(has_focus(&mut window, "choose-host"));

    choose_host(&mut window, "atlas");
    let steps: [(&str, &[&str], &str, &str); 4] = [
        (
            "listen-address",
            &["example.com", "127.0.0", "*"],
            no_ip,
            "LocalHost",
        ),
        (
            "listen-port",
            &["", "0", "65536", "ssh", "-1"],
            no_port,
            "65535",
        ),
        ("destination-address", &[" "], no_address, "db.internal"),
        ("destination-port", &["", "0", "65536"], no_port, "1"),
    ];
    for (position, (field, wrong, text, right)) in steps.into_iter().enumerate() {
        for wrong in wrong {
            fill(&mut window, field, wrong);
            press(&mut window, "save-port-forward");
            let mut problems = problems[position + 1..].to_vec();
            problems[0].1 = text;
            assert_eq!(shown(&mut window), expected(&problems), "{field} {wrong}");
            assert!(has_focus(&mut window, field), "{field} {wrong}");
            assert_eq!(stored(&mut window), []);
        }
        fill(&mut window, field, right);
    }

    // On a host, any name may stand for an address, so only the others are wrong.
    window.focus("kind-local");
    window.press("right");
    assert_eq!(shown(&mut window), []);
    fill(&mut window, "listen-address", "atlas.internal");
    press(&mut window, "save-port-forward");
    assert_eq!(stored(&mut window).len(), 1);
}

#[gpui_kit::test]
async fn tells_who_else_can_use_the_port(cx: &mut TestAppContext) {
    let atlas = host("hints", "atlas");
    let forward = local("database", atlas.id);
    let mut window = open(vec![atlas], vec![forward], cx).await;
    select(&mut window, "database");
    window.click("edit-port-forward");
    let network = "Others in the network can use this port without a password.";
    let gateway = "The host opens the port to others only if its GatewayPorts setting allows it.";
    let hint = |window: &mut Window, address| {
        fill(window, "listen-address", address);
        window.label("exposure")
    };
    let purposes = [
        "Reach a service behind the host from this device.",
        "Let the host reach a service of this device or its network.",
        "A SOCKS5 proxy on this device. Programs choose where to connect through the host.",
    ];
    for (purpose, text) in purposes.into_iter().zip([network, gateway, network]) {
        assert_eq!(window.label("forward-purpose").as_deref(), Some(purpose));
        for own in ["127.0.0.1", "127.1.2.3", "::1", "localhost", "LOCALHOST"] {
            assert_eq!(hint(&mut window, own), None, "{own}");
        }
        for open in ["0.0.0.0", "::", "192.0.2.7"] {
            let hint = hint(&mut window, open);
            assert_eq!(hint.as_deref(), Some(text), "{open}");
        }
        if purpose != purposes[2] {
            window.focus(if purpose == purposes[0] {
                "kind-local"
            } else {
                "kind-remote"
            });
            window.press("right");
        }
    }
    // What is typed survives the change of the kind.
    window.focus("kind-dynamic");
    window.press("left");
    window.press("left");
    window.focus("destination-port");
    window.press("enter");
    let ForwardRule::Local { bind, destination } = stored(&mut window)[0].rule.clone() else {
        panic!("another kind");
    };
    assert!(bind == endpoint("192.0.2.7", 5432));
    assert!(destination == endpoint("db.internal", 5432));
}

#[gpui_kit::test]
async fn copies_one_without_changing_it(cx: &mut TestAppContext) {
    let atlas = host("copy", "atlas");
    let mut database = local("database", atlas.id);
    database.reconnects = false;
    let unnamed = local("5432 → db.internal:5432", atlas.id);
    let forwards = vec![database.clone(), unnamed.clone()];
    let mut window = open(vec![atlas], forwards, cx).await;
    select(&mut window, "database");
    window.click("duplicate-port-forward");
    let title = window.label("port-forward-form-title");
    assert_eq!(title.unwrap(), "New port forward");
    window.press("enter");
    let expected = ["5432 → db.internal:5432", "database", "database copy*"];
    assert_eq!(names(&mut window), expected);

    select(&mut window, "5432 → db.internal:5432");
    window.click("duplicate-port-forward");
    fill(&mut window, "listen-port", "5433");
    window.press("enter");
    let stored = stored(&mut window);
    assert_eq!(stored[..2], [database.clone(), unnamed]);
    let copy = PortForward {
        id: stored[2].id,
        name: "database copy".to_owned(),
        ..database
    };
    assert_eq!(stored[2], copy);
    assert_eq!(stored[3].name, "5433 → db.internal:5432");
}

#[gpui_kit::test]
async fn deletes_into_the_trash_and_takes_that_back(cx: &mut TestAppContext) {
    let atlas = host("delete", "atlas");
    let forward = local("database", atlas.id);
    let mut window = open(vec![atlas], vec![forward.clone()], cx).await;
    select(&mut window, "database");
    press(&mut window, "delete-port-forward");
    assert!(window.dialogs().is_empty());
    assert!(window.is_there("no-port-forwards"));
    assert!(window.is_there("no-port-forward-selected"));
    assert!(stored(&mut window)[0].deleted_at.is_some());
    window.click("undo-delete");
    assert_eq!(stored(&mut window), [forward]);
    assert_eq!(names(&mut window), ["database*"]);

    // The hint is gone in another Area.
    press(&mut window, "delete-port-forward");
    assert!(window.is_there("undo-delete"));
    window.click_area("Trash");
    window.click_area("Forwarding");
    assert!(!window.is_there("undo-delete"));
}

#[gpui_kit::test]
async fn saves_one_as_new_that_another_device_has_deleted(cx: &mut TestAppContext) {
    let atlas = host("gone", "atlas");
    let forward = local("database", atlas.id);
    let mut window = open(vec![atlas], vec![forward.clone()], cx).await;
    select(&mut window, "database");
    window.click("edit-port-forward");
    fill(&mut window, "forward-name", "postgres");
    window.change_elsewhere(|contents| {
        contents.port_forwards[0].deleted_at = Some(SystemTime::now());
    });
    let gone = "This port forward was deleted meanwhile.";
    assert_eq!(window.label("entry-gone").as_deref(), Some(gone));
    let save = window.label("save-port-forward");
    assert_eq!(save.as_deref(), Some("Save as new"));
    window.click("save-port-forward");
    assert_eq!(names(&mut window), ["postgres*"]);
    let stored = stored(&mut window);
    assert_ne!(stored[1].id, forward.id);
    assert!(stored[0].deleted_at.is_some() && stored[1].rule == forward.rule);
}

#[gpui_kit::test]
async fn asks_before_it_discards_changes(cx: &mut TestAppContext) {
    let atlas = host("discard", "atlas");
    let forwards = ["database", "website"].map(|name| local(name, atlas.id));
    let mut window = open(vec![atlas], forwards.to_vec(), cx).await;
    let leave: [Step; 2] = [
        |window| select(window, "website"),
        |window| window.click("new-port-forward"),
    ];
    let edit = |window: &mut Window| {
        select(window, "database");
        window.click("edit-port-forward");
    };
    for leave in leave {
        // Without changes there is nothing to ask.
        edit(&mut window);
        leave(&mut window);
        assert!(window.dialogs().is_empty());
        window.press("escape");

        edit(&mut window);
        window.focus("forward-reconnects");
        window.press("space");
        leave(&mut window);
        assert_eq!(window.dialogs(), ["Discard your changes?"]);
        // The first button changes nothing.
        window.press("enter");
        let title = window.label("port-forward-form-title");
        assert_eq!(title.unwrap(), "Edit port forward");
        leave(&mut window);
        window.click("answer-yes");
        let title = window.label("port-forward-form-title");
        assert_ne!(title.as_deref(), Some("Edit port forward"));
        window.press("escape");
    }
    assert_eq!(stored(&mut window), forwards);

    // The window does not close either.
    edit(&mut window);
    fill(&mut window, "forward-name", "postgres");
    window.press_close_button();
    assert_eq!(window.dialogs().len(), 1);
    assert!(window.is_open());
}

#[gpui_kit::test]
async fn tells_that_the_host_is_not_there(cx: &mut TestAppContext) {
    let mut trashed = host("no-host", "atlas");
    trashed.deleted_at = Some(SystemTime::now());
    let harbor = host("no-host", "harbor");
    let forwards = vec![
        local("behind the trash", trashed.id),
        local("nowhere", HostId::random()),
    ];
    let mut window = open(vec![trashed, harbor.clone()], forwards, cx).await;
    for (name, host) in [
        ("behind the trash", "atlas (in the trash)"),
        ("nowhere", "Missing host"),
    ] {
        select(&mut window, name);
        let mut rows = rows(&mut window).into_iter();
        let (cells, _) = rows.find(|(cells, _)| cells[0] == name).unwrap();
        assert_eq!(cells[5], host);
        let details = window.label("port-forward-details").unwrap();
        assert!(details.contains(&format!("\nHost: {host}\n")), "{details}");
        window.click("edit-port-forward");
        press(&mut window, "choose-host");
        let first = &window.elements(Role::ListItem)[0];
        assert_eq!((first.label(), first.selected()), (Some(host), Some(true)));
        window.press("escape");
        choose_host(&mut window, "harbor");
        press(&mut window, "save-port-forward");
    }
    let hosts = stored(&mut window).into_iter().map(|forward| forward.host);
    assert_eq!(hosts.collect::<Vec<_>>(), [harbor.id; 2]);
}

/// The title and the text of the open question.
fn question(window: &mut Window) -> (String, String) {
    let dialogs = window.elements(Role::AlertDialog);
    let [dialog] = dialogs.as_slice() else {
        panic!("{} questions", dialogs.len());
    };
    let text = |text: Option<&str>| text.unwrap().to_owned();
    (text(dialog.label()), text(dialog.description()))
}

#[gpui_kit::test]
async fn names_what_needs_a_host_before_it_is_deleted(cx: &mut TestAppContext) {
    let new = |name| host("needs-a-host", name);
    let [atlas, mut behind, harbor, other] = ["atlas", "behind", "harbor", "other"].map(new);
    behind.jump_host = Some(atlas.id);
    let mut trashed = local("trashed", other.id);
    trashed.deleted_at = Some(SystemTime::now());
    let mut forwards: Vec<_> = ["a", "b", "c", "d", "e", "f", "g"]
        .map(|name| local(name, harbor.id))
        .into();
    forwards.push(local("postgres", atlas.id));
    forwards.push(trashed);
    let hosts = vec![atlas, behind, harbor, other];
    let mut window = open(hosts, forwards, cx).await;
    window.click_area("Hosts");
    select(&mut window, "atlas");
    window.click("delete-host");
    let title = "Delete “atlas”?".to_owned();
    let text = "behind connects through atlas. It cannot connect until atlas is restored or you \
                choose another way. The port forward postgres needs it and cannot start until \
                atlas is restored or you choose another host.";
    assert_eq!(question(&mut window), (title, text.to_owned()));
    window.click("confirm-delete-host");

    select(&mut window, "harbor");
    window.click("delete-host");
    let title = "Delete “harbor”?".to_owned();
    let text = "The port forwards a, b, c, d, e and 2 more need it and cannot start until harbor \
                is restored or you choose another host.";
    assert_eq!(question(&mut window), (title, text.to_owned()));
    window.click("confirm-delete-host");

    // The one in the trash loses nothing.
    select(&mut window, "other");
    window.click("delete-host");
    assert!(window.dialogs().is_empty());

    window.click_area("Trash");
    select(&mut window, "atlas");
    window.click("delete-for-good");
    let text = "There is no way back, except from a backup. behind connects through atlas. It \
                cannot connect until you choose another way. The port forward postgres needs \
                atlas and cannot start until you choose another host.";
    assert_eq!(question(&mut window).1, text);
    window.press("escape");
    window.click("empty-trash");
    let text = "There is no way back, except from a backup. behind connects through atlas. It \
                cannot connect until you choose another way. The port forwards a, b, c, d, e and \
                3 more need hosts in the trash and cannot start until you choose another host.";
    assert_eq!(question(&mut window).1, text);
}

#[gpui_kit::test]
async fn offers_to_restore_the_host_as_well(cx: &mut TestAppContext) {
    let mut atlas = host("restore-host", "atlas");
    atlas.deleted_at = Some(SystemTime::now());
    let mut forward = local("database", atlas.id);
    forward.deleted_at = atlas.deleted_at;
    for (answer, is_host_back) in [("restore-only-this", false), ("answer-yes", true)] {
        let mut window = open(vec![atlas.clone()], vec![forward.clone()], cx).await;
        change(&mut window, |contents| {
            contents.keys[0].deleted_at = contents.hosts[0].deleted_at;
        });
        window.click_area("Trash");
        select(&mut window, "database");
        window.click("restore");
        let used = window.label("used-from-trash").unwrap();
        let mut used: Vec<_> = used.lines().collect();
        used.sort_unstable();
        let key = "SSH key: test";
        assert_eq!(used, ["Host: atlas", key]);
        window.click(answer);
        window.advance_clock(Duration::ZERO);
        assert_eq!(stored(&mut window)[0].deleted_at, None);
        let is_there = window.vault(|vault, _| {
            let contents = vault.contents().unwrap();
            [contents.hosts[0].deleted_at, contents.keys[0].deleted_at].map(|at| at.is_none())
        });
        assert_eq!(is_there, [is_host_back; 2]);
        window.close();
        cx.update(|cx| cx.clear_key_bindings());
    }
}

/// The Vault decides, not what it was when the window opened.
#[gpui_kit::test]
async fn marks_those_of_production_hosts(cx: &mut TestAppContext) {
    let hosts = ["atlas", "cellar"].map(|name| host("production", name));
    let forwards = [("postgres", hosts[0].id), ("preview", hosts[1].id)];
    let forwards = forwards.map(|(name, host)| local(name, host)).into();
    let mut window = open(hosts.into(), forwards, cx).await;
    select(&mut window, "postgres");
    assert!(marked(&mut window).is_empty());

    window.change_elsewhere(|contents| contents.hosts[0].is_production = true);
    let in_window = ["Side panel", "postgres, production"];
    assert_eq!(marked(&mut window), in_window);
    window.toggle_palette();
    window.input("production");
    let mut everywhere = marked(&mut window);
    everywhere.retain(|place| !in_window.contains(&place.as_str()));
    assert_eq!(everywhere, ["Browse files on atlas", "atlas", "postgres"]);
}
