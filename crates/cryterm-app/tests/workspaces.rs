//! Keeping the terminals of a tab as a Workspace, and opening them again.

mod support;

use std::{
    mem,
    time::{Duration, SystemTime},
};

use cryterm_app::{Need, SessionState, workspace_element_id};
use cryterm_vault::{
    Conflict, ConflictId, Contents, Device, DeviceKeys, EntryValue, Host, HostId, HostLogin,
    HostValue, Identity, IdentityId, Layout, LayoutPart, SavedTerminal, SplitAxis, Workspace,
    WorkspaceId, WorkspaceValue, WorkspaceView,
};
use gpui_kit::{Role, TestAppContext, point, px, test::TestWindowExt};
use support::{
    login_host::LoginHost,
    session::{Keys, Window},
    splits::{
        FOCUS_MODE, PASSWORD, SPLIT_BELOW, SPLIT_RIGHT, log_in_once, names, place,
        split_known as split, start,
    },
    sync::{TestSync, approver, wait_until_up_to_date},
    vault_host::VaultHost,
};

const SAVE: Keys = ("cmd-s", "ctrl-shift-s");
const CHANGED: Option<&str> = Some("Changed since it was saved");

/// Opens the Vault with these Hosts and logs in to each of them once.
async fn known<'a, const N: usize>(
    hosts: &[(LoginHost, VaultHost); N],
    cx: &'a mut TestAppContext,
) -> Window<'a> {
    let targets = hosts.iter().map(|(_, target)| target.clone());
    let mut window = Window::open_with(targets.collect(), cx).await;
    log_in_once(&mut window, hosts);
    window
}

/// Names what the tab is saved as for the first time.
fn save_as(window: &mut Window, name: &str) {
    window.press_keys(SAVE);
    assert_eq!(window.form_dialog().as_deref(), Some("Save workspace"));
    window.input(name);
    window.click("submit-form");
}

/// A Workspace with these side by side.
fn workspace(name: &str, terminals: &[SavedTerminal]) -> Workspace {
    let parts = terminals.iter().map(|terminal| LayoutPart {
        share: 1000 / terminals.len() as u16,
        layout: Layout::Terminal(*terminal),
    });
    Workspace {
        id: WorkspaceId::random(),
        name: name.to_owned(),
        layout: match terminals {
            [only] => Layout::Terminal(*only),
            _ => Layout::Split {
                axis: SplitAxis::Horizontal,
                parts: parts.collect(),
            },
        },
        view: WorkspaceView::Split,
        deleted_at: None,
    }
}

/// Only a tab with several terminals can be saved.
fn split_with_shell(window: &mut Window) {
    window.sessions(|sessions, _, _| sessions.set_local_shell(vec!["cat".into()]));
    window.press_keys(SPLIT_RIGHT);
    window.choose("local shell");
}

fn workspace_of(name: &str, hosts: &[&VaultHost]) -> Workspace {
    let terminals: Vec<_> = hosts.iter().map(|it| SavedTerminal::Host(it.id)).collect();
    workspace(name, &terminals)
}

fn put(window: &mut Window, workspace: &Workspace) {
    let workspace = workspace.clone();
    window.change_elsewhere(|contents| contents.workspaces.push(workspace));
}

fn stored(window: &mut Window) -> Vec<Workspace> {
    contents(window, |contents| contents.workspaces.clone())
}

fn contents<R>(window: &mut Window, read: impl FnOnce(&Contents) -> R) -> R {
    window.vault(|vault, _| read(vault.contents().unwrap()))
}

fn delete_host(window: &mut Window, id: HostId) {
    window.change_elsewhere(move |contents| {
        let mut hosts = contents.hosts.iter_mut();
        hosts.find(|host| host.id == id).unwrap().deleted_at = Some(SystemTime::now());
    });
}

/// Another device has chosen another port for these.
fn dispute(window: &mut Window, hosts: &[&VaultHost]) {
    let hosts: Vec<_> = hosts.iter().map(|host| host.id).collect();
    window.change_elsewhere(move |contents| {
        let keys = DeviceKeys::random();
        contents.devices.push(Device {
            id: keys.id,
            name: "studio".to_owned(),
            public_key: keys.private_key.public_key(),
            added_at: SystemTime::UNIX_EPOCH,
            pushes: 0,
            removed: None,
        });
        contents
            .conflicts
            .extend(hosts.into_iter().map(|host| Conflict {
                id: ConflictId::random(),
                at: SystemTime::now(),
                device: Some(keys.id),
                other: EntryValue::Host(host, HostValue::Port(2222)),
            }));
    });
}

fn states(window: &mut Window) -> Vec<SessionState> {
    window.sessions(|sessions, _, cx| {
        let sessions = sessions.terminals(cx).filter_map(|it| it.session());
        sessions.map(|session| session.read(cx).state()).collect()
    })
}

#[track_caller]
fn wait_for_states<const N: usize>(window: &mut Window, expected: [SessionState; N]) {
    window.wait_until(&format!("the sessions are {expected:?}"), |window| {
        states(window) == expected
    });
}

fn open(window: &mut Window, workspace: &Workspace) {
    let id = workspace.id;
    window.sessions(|sessions, window, cx| sessions.open_workspace(id, window, cx));
}

/// The names in the zone of the Hosts area.
fn zone(window: &mut Window) -> Vec<String> {
    window.tile_labels("workspaces")
}

fn click_in_zone(window: &mut Window, workspace: &Workspace, button: &'static str) {
    let id = workspace_element_id(workspace.id);
    window.draw();
    window.update(|window, cx| window.within(id).click(button, cx));
    window.advance_clock(Duration::ZERO);
}

#[gpui_kit::test]
async fn opens_again_as_it_was_saved(cx: &mut TestAppContext) {
    let hosts = start("workspaces-open", ["atlas", "harbor", "delta"]);
    let mut window = known(&hosts, cx).await;
    assert!(zone(&mut window).is_empty());
    assert!(!window.is_there("workspaces-heading"));
    window.sessions(|sessions, window, cx| sessions.open_another(&hosts[0].1, window, cx));
    window.press_keys(SAVE);
    assert_eq!(window.form_dialog(), None);
    split(&mut window, SPLIT_RIGHT, "harbor");
    split(&mut window, SPLIT_BELOW, "delta");
    let atlas = place(&mut window, "atlas");
    let divider = point(atlas.right(), atlas.center().y);
    window.drag(divider, divider + point(px(-150.), px(0.)));
    let before = window.panes();

    window.press_keys(SAVE);
    window.press("enter");
    let title = "atlas · harbor · delta";
    assert_eq!(window.titles(), ["Vault", title]);
    assert_eq!(stored(&mut window)[0].name, title);
    window.click_tab(0);
    window.click_area("Hosts");
    assert_eq!(zone(&mut window), [title]);
    window.click_tab(1);
    assert_eq!(window.label("changed"), None);

    window.close_tab(1);
    window.click("answer-yes");
    assert_eq!(window.titles(), ["Vault"]);
    window.toggle_palette();
    window.choose("harbor · delta");
    assert_eq!(window.titles(), ["Vault", title]);
    wait_for_states(&mut window, [SessionState::Connected; 3]);
    assert_eq!(window.form_dialog(), None);
    assert_eq!(window.panes(), before);
    assert_eq!(window.label("changed"), None);

    // The view belongs to it as well.
    window.press_keys(FOCUS_MODE);
    window.press_keys(SAVE);
    window.close_tab(1);
    window.click("answer-yes");
    window.toggle_palette();
    window.choose(title);
    assert!(window.is_there("terminal-list"));
    wait_for_states(&mut window, [SessionState::Connected; 3]);

    let connections = hosts[0].0.connections();
    window.click_tab(0);
    window.toggle_palette();
    window.choose(title);
    assert_eq!(window.shown_tab(), title);
    assert_eq!(window.titles().len(), 2);
    assert_eq!(hosts[0].0.connections(), connections);
    assert_eq!(stored(&mut window).len(), 1);
}

#[gpui_kit::test]
async fn marks_a_tab_that_is_not_as_it_was_saved(cx: &mut TestAppContext) {
    let hosts = start("workspaces-changed", ["atlas", "harbor", "delta"]);
    let mut window = known(&hosts, cx).await;
    window.sessions(|sessions, window, cx| sessions.open_another(&hosts[0].1, window, cx));
    split(&mut window, SPLIT_RIGHT, "harbor");
    assert_eq!(window.label("changed"), None);
    save_as(&mut window, "project");
    assert_eq!(window.titles(), ["Vault", "project"]);
    assert_eq!(window.label("changed"), None);

    window.press_keys(FOCUS_MODE);
    assert_eq!(window.label("changed").as_deref(), CHANGED);
    window.press_keys(FOCUS_MODE);
    assert_eq!(window.label("changed"), None);

    split(&mut window, SPLIT_BELOW, "delta");
    assert_eq!(window.label("changed").as_deref(), CHANGED);
    window.press_keys(SAVE);
    assert_eq!(window.form_dialog(), None);
    assert_eq!(window.label("changed"), None);
    assert_eq!(stored(&mut window)[0].layout.terminals().count(), 3);

    // Another device changes the Workspace, but never the open tab.
    window.change_elsewhere(|contents| {
        let layout = &mut contents.workspaces[0].layout;
        let first = layout.terminals().next().copied();
        *layout = Layout::Terminal(first.unwrap());
        contents.workspaces[0].name = "renamed".to_owned();
    });
    assert_eq!(names(&mut window), ["atlas", "harbor", "delta"]);
    assert_eq!(window.titles(), ["Vault", "renamed"]);
    assert_eq!(window.label("changed").as_deref(), CHANGED);

    // Without the Workspace, the tab is one like any other.
    window.change_elsewhere(|contents| {
        contents.workspaces[0].deleted_at = Some(SystemTime::now());
    });
    assert_eq!(window.titles(), ["Vault", "atlas · harbor · delta"]);
    assert_eq!(window.label("changed"), None);
}

#[gpui_kit::test]
async fn stays_in_the_vault_when_its_tab_goes_into_another(cx: &mut TestAppContext) {
    let shell = SavedTerminal::LocalShell;
    let (moved, target) = (
        workspace("moved", &[shell, shell]),
        workspace("target", &[shell, shell]),
    );
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.sessions(|sessions, _, _| sessions.set_local_shell(vec!["cat".into()]));
    for workspace in [&target, &moved] {
        put(&mut window, workspace);
        open(&mut window, workspace);
    }
    window.click_tab(1);
    let first = window.panes()[0].1;
    window.start_dragging_tab(2);
    window.move_dragged(point(first.center().x, first.bottom() - px(30.)));
    window.release_mouse();
    assert_eq!(window.titles(), ["Vault", "target"]);
    assert_eq!(window.panes().len(), 4);
    assert_eq!(window.label("changed").as_deref(), CHANGED);
    assert_eq!(stored(&mut window).len(), 2);
}

#[gpui_kit::test]
async fn saves_hosts_that_are_not_in_the_vault(cx: &mut TestAppContext) {
    let hosts = start("workspaces-unsaved", ["atlas", "harbor"]);
    let mut window = known(&hosts, cx).await;
    window.sessions(|sessions, window, cx| sessions.open_another(&hosts[0].1, window, cx));
    let elsewhere = LoginHost::new("workspaces-unsaved-quick", PASSWORD);
    // Two of the same are one Host.
    for keys in [SPLIT_RIGHT, SPLIT_BELOW] {
        window.press_keys(keys);
        window.quick_connect(elsewhere.port());
        window.wait_until("the host answers", |window| {
            window.state() != SessionState::Connecting
        });
        if window.state() == SessionState::AwaitingHostKey {
            window.click("accept-host-key");
        }
        window.wait_for_state(SessionState::AwaitingLogin);
        window.input(PASSWORD);
        window.press("enter");
        window.wait_for_state(SessionState::Connected);
    }

    window.press_keys(SAVE);
    let is_listed = |window: &mut Window| {
        window.label("unsaved-hosts").as_deref() == Some("Host: bob@127.0.0.1")
    };
    assert!(is_listed(&mut window));
    window.click("cancel-form");
    assert_eq!(contents(&mut window, |it| it.hosts.len()), 2);
    assert!(stored(&mut window).is_empty());

    window.press_keys(SAVE);
    window.press("secondary-a");
    window.input("project");
    window.press("enter");
    let saved = contents(&mut window, |it| it.hosts.last().unwrap().clone());
    assert_eq!(
        (saved.address.as_str(), saved.port),
        ("127.0.0.1", elsewhere.port())
    );
    let expected = [hosts[0].1.id, saved.id, saved.id].map(SavedTerminal::Host);
    let layout = &stored(&mut window)[0].layout;
    assert!(layout.terminals().eq(&expected));
    assert_eq!(contents(&mut window, |it| it.hosts.len()), 3);
    assert_eq!(window.label("changed"), None);

    // A Host that is gone meanwhile is like one that was never saved.
    window.change_elsewhere(move |contents| contents.purge_host(saved.id));
    assert_eq!(states(&mut window), [SessionState::Connected; 3]);
    assert_eq!(window.label("changed").as_deref(), CHANGED);
    window.press_keys(SAVE);
    assert_eq!(window.dialogs(), ["Save the hosts as well?"]);
    assert!(is_listed(&mut window));
    window.click("answer-yes");
    assert_eq!(window.label("changed"), None);
    assert_eq!(contents(&mut window, |it| it.hosts.len()), 3);
}

#[gpui_kit::test]
async fn leaves_out_a_host_that_goes_while_it_gets_its_name(cx: &mut TestAppContext) {
    let hosts = start("workspaces-late", ["atlas", "harbor"]);
    let mut window = known(&hosts, cx).await;
    window.sessions(|sessions, window, cx| sessions.open_another(&hosts[0].1, window, cx));
    split(&mut window, SPLIT_RIGHT, "harbor");
    window.press_keys(SAVE);
    window.press("secondary-a");
    window.input("project");
    let [atlas, harbor] = hosts.each_ref().map(|(_, target)| target.id);
    // The window does not know of it yet.
    window.vault(|vault, cx| {
        let purge = move |contents: &mut Contents| contents.purge_host(harbor);
        vault.change(purge, cx).detach();
    });
    window.click("submit-form");
    let saved = stored(&mut window);
    assert!(
        saved[0]
            .layout
            .terminals()
            .eq(&[SavedTerminal::Host(atlas)])
    );
    window.close_tab(1);
    window.click("answer-yes");
    open(&mut window, &saved[0]);
    assert_eq!(names(&mut window), ["atlas"]);
}

/// The session goes on without them.
#[gpui_kit::test]
async fn saves_a_host_without_its_identity_that_is_gone(cx: &mut TestAppContext) {
    let hosts = start("workspaces-identity", ["atlas"]);
    let mut window = known(&hosts, cx).await;
    let crew = IdentityId::random();
    window.change_elsewhere(move |contents| {
        let login = HostLogin::Identity(crew);
        let HostLogin::Own(own) = mem::replace(&mut contents.hosts[0].login, login) else {
            panic!("it has an identity already");
        };
        contents.identities.push(Identity {
            id: crew,
            name: "crew".to_owned(),
            login: own,
            deleted_at: None,
        });
    });
    window.sessions(|sessions, window, cx| sessions.open_another(&hosts[0].1, window, cx));
    window.look_at_shown();
    window.wait_for_state(SessionState::Connected);
    split_with_shell(&mut window);
    window.change_elsewhere(move |contents| {
        contents.purge_host(contents.hosts[0].id);
        contents.purge_identity(crew);
    });
    save_as(&mut window, "project");
    let saved = contents(&mut window, |it| it.hosts[0].clone());
    let HostLogin::Own(login) = saved.login else {
        panic!("its identity is gone");
    };
    assert_eq!(login.user, "");
    assert_eq!(stored(&mut window).len(), 1);
}

/// The same address behind a Jump Host is another machine.
#[gpui_kit::test]
async fn never_takes_a_host_for_one_behind_a_jump_host_that_is_gone(cx: &mut TestAppContext) {
    let hosts = start("workspaces-behind", ["atlas"]);
    let mut window = known(&hosts, cx).await;
    window.sessions(|sessions, window, cx| sessions.open_another(&hosts[0].1, window, cx));
    let (atlas, gate) = (hosts[0].1.id, HostId::random());
    window.change_elsewhere(move |contents| {
        let direct = Host {
            id: HostId::random(),
            ..contents.hosts[0].clone()
        };
        let jump_host = Host {
            id: gate,
            address: "192.0.2.1".to_owned(),
            ..direct.clone()
        };
        contents.hosts[0].jump_host = Some(gate);
        contents.hosts.extend([direct, jump_host]);
    });
    window.change_elsewhere(move |contents| contents.purge_host(gate));
    window.change_elsewhere(move |contents| contents.purge_host(atlas));
    let host = window.sessions(|sessions, _, cx| {
        let session = sessions.active_terminal(cx).unwrap().session().cloned();
        session.unwrap().read(cx).host().id
    });
    assert!(host == atlas);
}

#[gpui_kit::test]
async fn takes_the_new_id_of_its_host(cx: &mut TestAppContext) {
    let hosts = start("workspaces-new-id", ["atlas"]);
    let mut window = known(&hosts, cx).await;
    window.sessions(|sessions, window, cx| sessions.open_another(&hosts[0].1, window, cx));
    split_with_shell(&mut window);
    let (gate, crew) = (HostId::random(), IdentityId::random());
    window.change_elsewhere(move |contents| {
        let host = &mut contents.hosts[0];
        let own = mem::replace(&mut host.login, HostLogin::Identity(crew));
        host.jump_host = Some(gate);
        let jump_host = Host {
            id: gate,
            login: own.clone(),
            address: "192.0.2.1".to_owned(),
            jump_host: None,
            ..host.clone()
        };
        contents.hosts.push(jump_host);
        let HostLogin::Own(login) = own else {
            panic!("it has an identity already");
        };
        contents.identities.push(Identity {
            id: crew,
            name: "crew".to_owned(),
            login,
            deleted_at: None,
        });
    });
    // That is what happens when this device joins a sync that has the same ones.
    let id = HostId::random();
    window.change_elsewhere(move |contents| {
        let (gate, crew) = (HostId::random(), IdentityId::random());
        contents.hosts[0].id = id;
        contents.hosts[0].jump_host = Some(gate);
        contents.hosts[0].login = HostLogin::Identity(crew);
        contents.hosts[1].id = gate;
        contents.identities[0].id = crew;
    });
    save_as(&mut window, "project");
    assert_eq!(window.dialogs(), [] as [&str; 0]);
    let layout = &stored(&mut window)[0].layout;
    assert!(
        layout
            .terminals()
            .eq(&[SavedTerminal::Host(id), SavedTerminal::LocalShell])
    );
    assert_eq!(contents(&mut window, |it| it.hosts.len()), 2);
    let host = window.sessions(|sessions, _, cx| {
        let terminal = sessions.terminals(cx).next().unwrap();
        terminal.session().unwrap().read(cx).host().id
    });
    assert_eq!(host, id);
}

#[gpui_kit::test]
async fn refuses_a_name_that_is_empty_or_too_long(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.sessions(|sessions, window, cx| {
        sessions.set_local_shell(vec!["cat".into()]);
        sessions.open_shell(window, cx);
    });
    window.press_keys(SPLIT_RIGHT);
    window.choose("local shell");
    for (name, problem) in [
        (String::new(), "The workspace needs a name."),
        ("ü".repeat(101), "The name can have at most 100 characters."),
    ] {
        window.press_keys(SAVE);
        window.press("secondary-a");
        window.press("backspace");
        window.input(&name);
        window.press("enter");
        assert_eq!(window.problem().as_deref(), Some(problem));
        window.click("cancel-form");
        assert!(stored(&mut window).is_empty());
    }
    save_as(&mut window, &"ü".repeat(100));
    assert_eq!(stored(&mut window).len(), 1);
}

#[gpui_kit::test]
async fn connects_the_others_while_a_host_is_in_the_trash(cx: &mut TestAppContext) {
    let hosts = start("workspaces-trash", ["atlas", "harbor"]);
    let mut window = known(&hosts, cx).await;
    let project = workspace_of("project", &[&hosts[1].1, &hosts[0].1]);
    put(&mut window, &project);
    delete_host(&mut window, hosts[1].1.id);
    open(&mut window, &project);
    wait_for_states(
        &mut window,
        [SessionState::NotBegun, SessionState::Connected],
    );
    let notice = window.label("session-notice");
    assert_eq!(notice.as_deref(), Some("This host is in the trash."));
    let is_disabled = |window: &mut Window| {
        window.draw();
        window.update(|window, _| window.find("reconnect").disabled())
    };
    assert_eq!(is_disabled(&mut window), Some(true));
    assert_eq!(hosts[1].0.connections(), 1);
    assert_eq!(window.label("changed"), None);

    let id = hosts[1].1.id;
    window.change_elsewhere(move |contents| contents.restore_host(id));
    window.click("reconnect");
    wait_for_states(&mut window, [SessionState::Connected; 2]);
}

#[gpui_kit::test]
async fn asks_only_for_the_hosts_with_a_disputed_way(cx: &mut TestAppContext) {
    let hosts = start("workspaces-disputed", ["atlas", "harbor", "delta"]);
    let mut window = known(&hosts, cx).await;
    let [atlas, harbor, delta] = hosts.each_ref().map(|(_, target)| target);
    let project = workspace_of("project", &[harbor, atlas, delta]);
    put(&mut window, &project);
    dispute(&mut window, &[harbor, delta]);
    open(&mut window, &project);
    let undecided = SessionState::NeedsUser(Need::Decision);
    wait_for_states(&mut window, [undecided, SessionState::Connected, undecided]);
    let question = "Connect with the current values?";
    assert_eq!(window.dialogs(), [question]);

    // One after the other, in their order.
    window.click("answer-no");
    assert_eq!(window.dialogs(), [question]);
    window.click("answer-yes");
    assert!(window.dialogs().is_empty());
    wait_for_states(
        &mut window,
        [undecided, SessionState::Connected, SessionState::Connected],
    );
    assert_eq!(window.active_pane(), "delta");

    window.click_in_pane("harbor", "reconnect");
    assert_eq!(window.dialogs(), [question]);
    window.click("answer-yes");
    wait_for_states(&mut window, [SessionState::Connected; 3]);
}

#[gpui_kit::test]
async fn is_managed_in_the_area_of_the_hosts(cx: &mut TestAppContext) {
    let hosts = start("workspaces-area", ["atlas", "harbor"]);
    let mut window = known(&hosts, cx).await;
    let shell = SavedTerminal::LocalShell;
    let (alpha, beta) = (
        workspace_of("alpha", &[&hosts[0].1, &hosts[1].1]),
        workspace("beta", &[shell, SavedTerminal::Host(hosts[0].1.id)]),
    );
    put(&mut window, &beta);
    put(&mut window, &alpha);
    window.sessions(|sessions, _, _| sessions.set_local_shell(vec!["cat".into()]));
    window.click_area("Hosts");
    assert_eq!(zone(&mut window), ["alpha", "beta"]);

    // By name and by Host.
    window.click("filter");
    for (text, found) in [
        ("harbor", vec!["alpha"]),
        ("bet", vec!["beta"]),
        ("atlas", vec!["alpha", "beta"]),
        ("nothing", vec![]),
    ] {
        window.press("secondary-a");
        window.input(text);
        assert_eq!(zone(&mut window), found, "{text}");
    }
    window.press("secondary-a");
    window.press("backspace");

    for view in ["show-list", "show-cards"] {
        window.click(view);
        assert_eq!(zone(&mut window), ["alpha", "beta"]);
        window.click_tile("workspaces", 0);
        assert_eq!(
            window.label("side-panel-workspace").as_deref(),
            Some("alpha")
        );
        window.press(if view == "show-list" { "down" } else { "right" });
        assert_eq!(
            window.label("side-panel-workspace").as_deref(),
            Some("beta")
        );
    }

    window.click("rename-workspace");
    window.press("secondary-a");
    window.input("gamma");
    window.press("enter");
    assert_eq!(zone(&mut window), ["alpha", "gamma"]);
    assert!(window.is_there("history"));

    click_in_zone(&mut window, &beta, "workspace-menu");
    window.choose_in_menu("Delete");
    assert_eq!(zone(&mut window), ["alpha"]);
    let deleted = "Moved to trash: “gamma”";
    assert_eq!(window.label("deleted-notice").as_deref(), Some(deleted));
    window.click("undo-delete");
    assert_eq!(zone(&mut window), ["alpha", "gamma"]);

    click_in_zone(&mut window, &alpha, "workspace-menu");
    window.choose_in_menu("Rename");
    assert_eq!(window.form_dialog().as_deref(), Some("Rename “alpha”"));
    window.click("cancel-form");

    window.change_elsewhere(move |contents| {
        contents.conflicts.push(Conflict {
            id: ConflictId::random(),
            at: SystemTime::now(),
            device: None,
            other: EntryValue::Workspace(alpha.id, WorkspaceValue::Name("other".to_owned())),
        });
    });
    assert_eq!(zone(&mut window), ["alpha, has a conflict", "gamma"]);

    window.double_click_tile("workspaces", 0);
    assert_eq!(window.shown_tab(), "alpha");
    window.click_tab(0);
    window.click_tile("workspaces", 1);
    window.press("enter");
    assert_eq!(window.shown_tab(), "gamma");
}

#[gpui_kit::test]
async fn brings_its_hosts_back_from_the_trash(cx: &mut TestAppContext) {
    let hosts = start("workspaces-restore", ["atlas", "harbor"]);
    let targets = hosts.iter().map(|(_, target)| target.clone());
    let mut window = Window::open_with(targets.collect(), cx).await;
    let project = workspace_of("project", &[&hosts[0].1, &hosts[1].1]);
    let mut in_trash = project.clone();
    in_trash.deleted_at = Some(SystemTime::now());
    put(&mut window, &in_trash);
    delete_host(&mut window, hosts[1].1.id);
    let is_restored = |window: &mut Window| {
        contents(window, |contents| {
            let host = contents.hosts.iter().find(|it| it.name == "harbor");
            let host = host.unwrap().deleted_at.is_none();
            (contents.workspaces[0].deleted_at.is_none(), host)
        })
    };

    window.click_area("Trash");
    let select = |window: &mut Window, name: &str| {
        let position = window.tile_labels("trash").iter().position(|it| it == name);
        window.click_tile("trash", position.unwrap());
    };
    select(&mut window, "project");
    window.click("restore");
    assert_eq!(window.dialogs(), ["Restore “project”?"]);
    window.click("restore-only-this");
    assert_eq!(is_restored(&mut window), (true, false));

    window.change_elsewhere(|contents| {
        contents.workspaces[0].deleted_at = Some(SystemTime::now());
    });
    select(&mut window, "project");
    window.click("restore");
    window.click("answer-yes");
    assert_eq!(is_restored(&mut window), (true, true));
}

#[gpui_kit::test]
async fn tells_what_is_lost_with_a_host(cx: &mut TestAppContext) {
    let hosts = start("workspaces-purge", ["atlas", "harbor"]);
    let targets = hosts.iter().map(|(_, target)| target.clone());
    let mut window = Window::open_with(targets.collect(), cx).await;
    let [atlas, harbor] = hosts.each_ref().map(|(_, target)| target);
    put(&mut window, &workspace_of("both", &[atlas, harbor]));
    put(&mut window, &workspace_of("solo", &[atlas]));
    delete_host(&mut window, atlas.id);
    window.click_area("Trash");
    window.click_tile("trash", 0);
    let question = |window: &mut Window| {
        window.draw();
        let labels = window.elements(Role::AlertDialog);
        let text = labels[0].description().unwrap().to_owned();
        window.click("answer-no");
        text
    };
    window.click("delete-for-good");
    let text = question(&mut window);
    let expected = "The workspace both loses atlas. The workspace solo only contains this host \
                    and is deleted with it.";
    assert!(text.ends_with(expected), "{text}");

    delete_host(&mut window, harbor.id);
    window.click("empty-trash");
    let text = question(&mut window);
    let expected = "The workspaces both and solo only contain these hosts and are deleted with \
                    them.";
    assert!(text.ends_with(expected), "{text}");

    window.click("empty-trash");
    window.click("confirm-delete-for-good");
    assert!(stored(&mut window).is_empty());
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn is_there_on_another_device_with_a_smaller_window(cx: &mut TestAppContext) {
    let sync = TestSync::start();
    let first = sync.first_device();
    let (device, store) = sync.another_device(&first);
    let mut window = approver(&device, &store, cx).await;
    window.sessions(|sessions, _, _| sessions.set_local_shell(vec!["cat".into()]));
    window.click_area("Settings");
    wait_until_up_to_date(&mut window);
    window.click_area("Hosts");
    let project = workspace("project", &[SavedTerminal::LocalShell; 3]);
    let id = project.id;
    first.change(|contents| contents.workspaces.push(project));
    window.wait_until("the workspace is there", |window| {
        zone(window) == ["project"]
    });
    window.resize(820., 500.);
    window.sessions(|sessions, window, cx| sessions.open_workspace(id, window, cx));
    let panes = window.panes();
    assert_eq!(panes.len(), 3);
    for pair in panes.windows(2) {
        assert!(pair[0].1.right() <= pair[1].1.left(), "{panes:?}");
        assert!(pair[1].1.size.width > px(0.), "{panes:?}");
    }
}
