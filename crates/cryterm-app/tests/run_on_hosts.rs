//! Running a Snippet on several Hosts at once.

mod support;

use std::{
    collections::BTreeMap,
    time::{Duration, SystemTime},
};

use cryterm_app::SessionState;
use cryterm_vault::{
    Conflict, ConflictId, Contents, EntryValue, HostId, HostLogin, HostValue, Login, Snippet,
    SnippetId,
};
use gpui_kit::{Role, TestAppContext, test::TestWindowExt};
use support::{login_host::LoginHost, session::Window, vault_host::VaultHost};

const PASSWORD: &str = "invented password of the host";

/// Long enough for an input that should not come.
const WHILE: Duration = Duration::from_millis(300);

fn snippet(command: &str) -> Snippet {
    Snippet {
        id: SnippetId::random(),
        name: "update".to_owned(),
        command: command.to_owned(),
        group: None,
        defaults: BTreeMap::new(),
        deleted_at: None,
    }
}

/// Selects the only Snippet and opens the dialog for its Hosts.
fn open_dialog(window: &mut Window) {
    window.click_area("Snippets");
    let row = window.elements(Role::ListBoxOption).remove(0);
    let row = row.path().last().unwrap().clone();
    window.update(|window, cx| window.click(row, cx));
    window.settle();
    window.click("run-on-hosts");
    assert_eq!(window.form_dialog().unwrap(), "Run “update” on hosts");
}

/// Opens it in a window with these Hosts.
async fn open<'a>(hosts: Vec<VaultHost>, command: &str, cx: &'a mut TestAppContext) -> Window<'a> {
    let snippet = snippet(command);
    let mut window = Window::open_with(hosts, cx).await;
    window.change_elsewhere(|contents| contents.snippets = vec![snippet]);
    window
}

/// The user trusts the Host and saves the password. All other Hosts of the Vault get
/// the same one.
fn save_logins(window: &mut Window, host: &VaultHost) {
    window.sessions(|sessions, window, cx| sessions.open_another(host, window, cx));
    window.look_at_shown();
    // A Jump Host asks first.
    while window.state() != SessionState::Connected {
        window.wait_until("the host goes on", |window| {
            window.state() != SessionState::Connecting
        });
        match window.state() {
            SessionState::AwaitingHostKey => window.click("accept-host-key"),
            SessionState::AwaitingLogin => {
                window.click("save-password");
                window.focus("login-password");
                window.input(PASSWORD);
                window.press("enter");
            }
            state => assert_eq!(state, SessionState::Connected),
        }
    }
    let id = host.id;
    window.wait_until("the password is saved", |window| {
        window.vault(|vault, _| login(vault.contents().unwrap(), id).password.is_some())
    });
    window.change_elsewhere(move |contents| {
        let saved = login(contents, id).clone();
        for host in &mut contents.hosts {
            host.login = HostLogin::Own(saved.clone());
        }
    });
}

fn login(contents: &Contents, id: HostId) -> &Login {
    let host = contents.hosts.iter().find(|host| host.id == id).unwrap();
    match &host.login {
        HostLogin::Own(login) => login,
        HostLogin::Identity(_) => panic!("has a login of its own"),
    }
}

/// What the boxes in the dialog are called, and whether they are ticked.
fn boxes(window: &mut Window) -> Vec<(String, bool)> {
    let boxes = window.elements(Role::CheckBox).into_iter();
    let boxes = boxes.filter(|it| it.path().contains(&"host-choice".into()));
    boxes
        .map(|it| {
            let is_ticked = it.checked() == Some(true);
            (it.label().unwrap().to_owned(), is_ticked)
        })
        .collect()
}

fn tick(window: &mut Window, name: &str) {
    let mut boxes = window.elements(Role::CheckBox).into_iter();
    let ticked = boxes.find(|it| it.label().is_some_and(|label| label.starts_with(name)));
    let ticked = ticked.unwrap_or_else(|| panic!("no box for {name}"));
    let id = ticked.path().last().unwrap().clone();
    window.update(|window, cx| window.click(id, cx));
    window.settle();
}

fn filter_by(window: &mut Window, text: &str) {
    window.update(|window, cx| window.within("choose-hosts").click("filter", cx));
    window.press("secondary-a");
    window.press("backspace");
    window.input(text);
}

fn main_button(window: &mut Window) -> String {
    window.label("submit-form").unwrap()
}

fn states(window: &mut Window) -> Vec<SessionState> {
    window.sessions(|sessions, _, cx| {
        let terminals = sessions.terminals(cx);
        let panes = terminals.map(|it| it.session().unwrap().read(cx).state());
        panes.collect()
    })
}

#[gpui_kit::test]
async fn runs_once_on_exactly_the_chosen_hosts(cx: &mut TestAppContext) {
    let host = LoginHost::new("run-on-hosts-once", PASSWORD);
    let names = ["atlas", "birch", "cedar", "delta"];
    let hosts = names.map(|name| host.target(name)).to_vec();
    let mut window = open(hosts.clone(), "apt [[what]]", cx).await;
    save_logins(&mut window, &hosts[0]);
    window.click_tab(0);
    open_dialog(&mut window);
    window.input("upgrade");
    assert_eq!(window.label("snippet-preview").unwrap(), "apt upgrade");
    window.press("enter");
    assert_eq!(
        window.label("no-host-chosen").unwrap(),
        "Choose at least one host."
    );
    tick(&mut window, "atlas");
    assert_eq!(main_button(&mut window), "Run on 1 host");
    tick(&mut window, "cedar");
    tick(&mut window, "delta");
    tick(&mut window, "delta");
    assert_eq!(main_button(&mut window), "Run on 2 hosts");
    window.click("submit-form");

    assert_eq!(window.form_dialog(), None);
    assert_eq!(window.shown_area(), "Hosts");
    assert_eq!(window.titles(), ["Vault", "atlas", "atlas 2", "cedar"]);
    window.wait_until("both have run it", |_| {
        host.typed().matches("apt upgrade\r").count() == 2
    });
    window.watch(WHILE);
    assert_eq!(host.typed(), "apt upgrade\r".repeat(2));
    assert_eq!(states(&mut window), [SessionState::Connected; 3]);
}

#[gpui_kit::test]
async fn chooses_hosts_with_the_filter_and_by_group(cx: &mut TestAppContext) {
    let host = LoginHost::new("run-on-hosts-filter", PASSWORD);
    let target = |name, group: Option<&str>, tag: &str| {
        let mut target = host.target(name);
        target.group = group.map(str::to_owned);
        target.tags = vec![tag.to_owned()];
        target
    };
    let mut blocked = target("blocked", Some("web"), "prod");
    blocked.login = HostLogin::Own(Login {
        user: String::new(),
        key: None,
        password: None,
    });
    let hosts = vec![
        target("web 1", Some("web"), "prod"),
        target("web 2", Some("web"), "test"),
        target("db", None, "prod"),
        blocked,
    ];
    let mut window = open(hosts.clone(), "uptime", cx).await;
    open_dialog(&mut window);
    let labels: Vec<_> = boxes(&mut window).into_iter().map(|(it, _)| it).collect();
    let blocked = "blocked, 127.0.0.1, This host has no user to log in as.";
    assert_eq!(labels[0], "All shown in web");
    assert_eq!(labels[1], "web 1, alice@127.0.0.1");
    assert_eq!(labels[3], blocked);
    assert_eq!(labels[4], "All shown in No group");

    filter_by(&mut window, "prod web");
    tick(&mut window, "All shown in web");
    assert_eq!(main_button(&mut window), "Run on 1 host");
    filter_by(&mut window, "db");
    assert_eq!(
        window.label("hidden-hosts").unwrap(),
        "1 chosen host is hidden by the filter."
    );
    // Runs nothing on the one that is hidden.
    window.press("enter");
    assert_eq!(main_button(&mut window), "Run on 1 host");
    filter_by(&mut window, "");
    assert!(!window.is_there("hidden-hosts"));
    let ticked = boxes(&mut window).into_iter().filter(|(_, ticked)| *ticked);
    let ticked: Vec<_> = ticked.map(|(label, _)| label).collect();
    assert_eq!(ticked, ["web 1, alice@127.0.0.1"]);
    tick(&mut window, "All shown in web");
    assert_eq!(main_button(&mut window), "Run on 2 hosts");

    // Another device deletes one of them.
    let deleted = hosts[1].id;
    window.change_elsewhere(move |contents| contents.purge_host(deleted));
    assert_eq!(main_button(&mut window), "Run on 1 host");
    assert_eq!(
        window.label("left-out-hosts").unwrap(),
        "Left out, because CryTerm cannot connect to it any more: web 2"
    );
    filter_by(&mut window, "nothing like this");
    assert_eq!(
        window.label("no-host-to-choose").unwrap(),
        "No host matches"
    );
    window.press("escape");
    window.press("escape");
    assert_eq!(window.form_dialog(), None);
    assert_eq!(host.connections(), 0);
}

#[gpui_kit::test]
async fn runs_nothing_after_an_attempt_that_has_failed(cx: &mut TestAppContext) {
    let host = LoginHost::new("run-on-hosts-failed", PASSWORD);
    let atlas = host.target("atlas");
    let mut hosts = vec![atlas.clone()];
    hosts.extend(["birch", "cedar", "delta", "elm", "fir"].map(|name| host.target(name)));
    let mut window = open(hosts, "uptime", cx).await;
    save_logins(&mut window, &atlas);
    window.click_tab(0);
    host.set_answers(false);
    open_dialog(&mut window);
    tick(&mut window, "All shown in All hosts");
    window.click("submit-form");
    window.wait_until("four reach the host", |_| host.unfinished_logins() == 4);
    // The user gives up one, for which another one begins. The Vault ends those and the
    // one that still waits for its turn.
    window.click_tab(2);
    window.click("cancel-connecting");
    // The first one was for the login that is saved.
    window.wait_until("the next one begins", |_| host.connections() == 6);
    window.press_lock();
    host.set_answers(true);
    window.unlock();
    for tab in 2..=7 {
        window.click_tab(tab);
        assert_eq!(
            window.label("snippet-not-run").unwrap(),
            "The snippet has not run."
        );
        window.look_at_shown();
        window.click("reconnect");
        window.wait_for_state(SessionState::Connected);
        assert!(!window.is_there("snippet-not-run"));
    }
    window.watch(WHILE);
    assert_eq!(host.typed(), "");
}

#[gpui_kit::test]
async fn runs_on_the_others_if_a_host_cannot_be_reached(cx: &mut TestAppContext) {
    let host = LoginHost::new("run-on-hosts-unreachable", PASSWORD);
    let atlas = host.target("atlas");
    let mut nowhere = host.target("nowhere");
    // Nothing listens there.
    nowhere.port = 1;
    let mut window = open(vec![atlas.clone(), nowhere], "uptime", cx).await;
    save_logins(&mut window, &atlas);
    window.click_tab(0);
    open_dialog(&mut window);
    tick(&mut window, "All shown in All hosts");
    window.click("submit-form");
    window.wait_until("atlas has run it", |_| host.typed() == "uptime\r");
    window.click_tab(3);
    window.wait_until("the other one fails", |window| {
        window.is_there("snippet-not-run")
    });
}

#[gpui_kit::test]
async fn tells_that_it_has_not_run_if_there_is_no_way_any_more(cx: &mut TestAppContext) {
    let host = LoginHost::new("run-on-hosts-no-way", PASSWORD);
    let jump_host = host.target("gateway");
    let mut atlas = host.target("atlas");
    atlas.jump_host = Some(jump_host.id);
    let (atlas_id, gateway_id) = (atlas.id, jump_host.id);
    let mut window = open(vec![atlas, jump_host], "uptime", cx).await;
    window.change_elsewhere(move |contents| {
        contents.conflicts.push(Conflict {
            id: ConflictId::random(),
            at: SystemTime::now(),
            device: None,
            other: EntryValue::Host(atlas_id, HostValue::Address("192.0.2.1".to_owned())),
        });
    });
    open_dialog(&mut window);
    tick(&mut window, "atlas");
    window.click("submit-form");
    window.change_elsewhere(move |contents| {
        let mut hosts = contents.hosts.iter_mut();
        let gateway = hosts.find(|host| host.id == gateway_id).unwrap();
        gateway.deleted_at = Some(SystemTime::now());
    });
    window.click("answer-yes");
    window.click_tab(1);
    assert_eq!(
        window.label("snippet-not-run").unwrap(),
        "The snippet has not run."
    );
}

#[gpui_kit::test]
async fn runs_after_the_user_has_answered_in_the_tab(cx: &mut TestAppContext) {
    let host = LoginHost::new("run-on-hosts-answers", PASSWORD);
    let hosts = ["atlas", "birch"].map(|name| host.target(name)).to_vec();
    let mut window = open(hosts, "uptime", cx).await;
    open_dialog(&mut window);
    tick(&mut window, "All shown in All hosts");
    window.press("enter");
    window.wait_until("both ask", |window| {
        states(window) == [SessionState::AwaitingHostKey; 2]
    });
    assert_eq!(window.dialogs(), [""; 0]);
    window.click_tab(1);
    window.look_at_shown();
    window.click("accept-host-key");
    window.wait_for_state(SessionState::AwaitingLogin);
    window.input(PASSWORD);
    window.press("enter");
    window.wait_until("the first one has run it", |_| host.typed() == "uptime\r");
    host.hang_up();
    window.wait_until("the session has ended", |window| {
        window.is_there("reconnect")
    });
    // It has run already.
    assert!(!window.is_there("snippet-not-run"));
    window.click("reconnect");
    window.wait_for_state(SessionState::AwaitingLogin);
    window.input(PASSWORD);
    window.press("enter");
    window.wait_for_state(SessionState::Connected);
    window.watch(WHILE);
    assert_eq!(host.typed(), "uptime\r");
}

#[gpui_kit::test]
async fn sets_up_only_four_of_twelve_sessions_behind_a_jump_host_at_once(cx: &mut TestAppContext) {
    let host = LoginHost::new("run-on-hosts-behind", PASSWORD);
    let neighbours = vec![("hidden.example.com", host.port())];
    let gateway = LoginHost::leading_to("run-on-hosts-gateway", PASSWORD, neighbours);
    let jump_host = gateway.target("gateway");
    let hidden = (1..=12).map(|number| {
        let mut hidden = host.target(&format!("hidden {number}"));
        hidden.address = "hidden.example.com".to_owned();
        hidden.port = 22;
        hidden.jump_host = Some(jump_host.id);
        hidden.group = Some("hidden".to_owned());
        hidden
    });
    let mut hosts: Vec<_> = hidden.collect();
    let first = hosts[0].clone();
    hosts.push(jump_host);
    let mut window = open(hosts, "uptime", cx).await;
    save_logins(&mut window, &first);
    window.click_tab(0);

    open_dialog(&mut window);
    tick(&mut window, "All shown in hidden");
    window.click("submit-form");
    window.wait_until("all have run it", |_| {
        host.typed().matches("uptime\r").count() == 12
    });
    assert_eq!(states(&mut window), [SessionState::Connected; 13]);
    assert!(gateway.most_unfinished_logins() <= 4);
}

#[gpui_kit::test]
async fn asks_for_every_host_on_which_two_devices_disagree(cx: &mut TestAppContext) {
    let host = LoginHost::new("run-on-hosts-disputed", PASSWORD);
    let hosts = ["atlas", "birch", "cedar"].map(|name| host.target(name));
    let mut window = open(hosts.to_vec(), "uptime", cx).await;
    save_logins(&mut window, &hosts[0]);
    window.click_tab(0);
    let disputed = [hosts[1].id, hosts[2].id];
    window.change_elsewhere(move |contents| {
        contents.conflicts.extend(disputed.map(|id| Conflict {
            id: ConflictId::random(),
            at: SystemTime::now(),
            device: None,
            other: EntryValue::Host(id, HostValue::Address("192.0.2.1".to_owned())),
        }));
    });
    open_dialog(&mut window);
    tick(&mut window, "All shown in All hosts");
    window.click("submit-form");
    assert_eq!(window.dialogs().len(), 2);
    window.connect_screen_reader();
    let tree = window.accessibility_tree();
    assert!(tree.contains("“birch”") && tree.contains("“cedar”"));
    // The last one is on top, and only that one does not begin.
    window.press("escape");
    let tree = window.accessibility_tree();
    assert!(tree.contains("“birch”") && !tree.contains("“cedar”"));
    window.click("answer-yes");
    window.wait_until("both have run it", |_| {
        host.typed().matches("uptime\r").count() == 2
    });
    assert_eq!(window.titles(), ["Vault", "atlas", "atlas 2", "birch"]);
}
