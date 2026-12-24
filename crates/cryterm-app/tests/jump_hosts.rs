//! Connecting to a Host over others.

mod support;

use std::{net::TcpListener, time::Duration};

use cryterm_app::{SessionState, host_element_id};
use cryterm_ssh::EndReason;
use cryterm_vault::{Host, HostId, HostLogin, KnownHost};
use gpui_kit::{Role, TestAppContext, test::TestWindowExt};
use support::{
    login_host::LoginHost,
    network::silent_host,
    session::{Window, data_dir_with_hosts},
    target,
    test_host::TestHost,
    vault_host::VaultHost,
};

/// An address that only a Jump Host knows.
const INNER: &str = "inner.example.com";

/// A Host at that address, over this one.
fn inner(host: &LoginHost, name: &str, jump_host: &VaultHost) -> VaultHost {
    let mut inner = host.target(name);
    inner.address = INNER.to_owned();
    inner.port = 22;
    inner.jump_host = Some(jump_host.id);
    inner
}

/// The Host as it is in the Vault, also in the Trash.
fn stored(window: &mut Window, id: HostId) -> Host {
    window.vault(|vault, _| {
        let mut hosts = vault.contents().unwrap().hosts.iter();
        hosts.find(|host| host.id == id).unwrap().clone()
    })
}

fn change(window: &mut Window, id: HostId, change: impl FnOnce(&mut Host) + Send + 'static) {
    window.vault(|vault, cx| {
        let change = move |contents: &mut cryterm_vault::Contents| {
            change(contents.hosts.iter_mut().find(|h| h.id == id).unwrap());
        };
        vault.change(change, cx).detach();
    });
    window.advance_clock(Duration::ZERO);
}

fn known_hosts(window: &mut Window) -> Vec<KnownHost> {
    window.vault(|vault, _| vault.contents().unwrap().known_hosts.clone())
}

fn has_password(window: &mut Window, id: HostId) -> bool {
    match stored(window, id).login {
        HostLogin::Own(login) => login.password.is_some(),
        HostLogin::Identity(_) => false,
    }
}

fn select(window: &mut Window, host: &VaultHost) {
    window.draw();
    window.update(|window, cx| window.click(host_element_id(host.id), cx));
    window.advance_clock(Duration::ZERO);
}

fn connect(window: &mut Window, host: &VaultHost) {
    window.sessions(|sessions, window, cx| sessions.open_another(host, window, cx));
    window.look_at_shown();
}

/// Waits for the dialog about a host key, returns its text and says yes.
fn trust(window: &mut Window) -> String {
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.wait_until("the dialog is open", |window| {
        window.label("host-key").is_some()
    });
    let details = window.label("host-key").unwrap();
    window.click("accept-host-key");
    details
}

/// Waits for the dialog about a password and answers it. Returns its title and where
/// the Host is.
fn log_in(window: &mut Window, password: &str, saves: bool) -> (String, String) {
    window.wait_for_state(SessionState::AwaitingLogin);
    window.wait_until("the dialog is open", |window| {
        window.form_dialog().is_some()
    });
    let texts = (
        window.form_dialog().unwrap(),
        window.label("login-host").unwrap(),
    );
    if saves {
        window.click("save-password");
        window.focus("login-password");
    }
    window.input(password);
    window.press("enter");
    texts
}

fn notice(window: &mut Window) -> String {
    window.label("session-notice").expect("the session is over")
}

/// Opens the list of Jump Hosts in the form and returns what it offers.
fn open_choices(window: &mut Window) -> Vec<String> {
    // Only the key brings the field into view.
    window.focus("forward-agent");
    window.press("tab");
    window.click("choose-jump-host");
    window.advance_clock(Duration::ZERO);
    choices(window)
}

fn choices(window: &mut Window) -> Vec<String> {
    let options = window.elements(Role::ListItem);
    let labels = options.iter().map(|option| option.label().unwrap());
    labels.map(str::to_owned).collect()
}

/// Chooses the first one with this text.
fn search_and_choose(window: &mut Window, text: &str) {
    window.input(text);
    window.advance_clock(Duration::from_millis(500));
    window.press("down");
    window.press("enter");
    window.advance_clock(Duration::ZERO);
}

#[gpui_kit::test]
async fn offers_only_jump_hosts_without_a_loop(cx: &mut TestAppContext) {
    let [mut gateway, mut bastion, mut db, other] = ["gateway", "bastion", "db", "other"]
        .map(|name| target(&format!("choice-{name}"), 22).named(name));
    bastion.jump_host = Some(gateway.id);
    db.jump_host = Some(bastion.id);
    // Would lead in a circle once it is restored.
    let mut trashed = target("choice-trashed", 22).named("trashed");
    trashed.jump_host = Some(gateway.id);
    trashed.deleted_at = Some(std::time::SystemTime::now());
    let mut behind_trashed = target("choice-behind", 22).named("behind");
    behind_trashed.jump_host = Some(trashed.id);
    gateway.address = "gateway.example.com".to_owned();
    let all = [&gateway, &bastion, &db, &other, &trashed, &behind_trashed];
    let dir = data_dir_with_hosts(all.map(Clone::clone).to_vec());
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();

    let entry = |host: &VaultHost| format!("{} ({}@{})", host.name, host.user(), host.address);
    let offered = |window: &mut Window, host: &VaultHost| {
        select(window, host);
        window.click("edit-host");
        let offered = open_choices(window);
        window.press("escape");
        window.click("cancel-host");
        offered
    };
    assert_eq!(offered(&mut window, &gateway), ["Direct", &entry(&other)]);
    let for_bastion = [&gateway, &other, &behind_trashed].map(entry);
    let offered = offered(&mut window, &bastion);
    assert_eq!(offered[0], "Direct");
    assert_eq!(offered[1..], for_bastion);

    // A Host is found by its address, too.
    select(&mut window, &other);
    assert_eq!(window.label("host-details").unwrap().find("Through"), None);
    window.click("edit-host");
    open_choices(&mut window);
    window.input("gateway.exa");
    window.advance_clock(Duration::from_millis(500));
    assert_eq!(choices(&mut window), [entry(&gateway)]);
    window.press("escape");
    open_choices(&mut window);
    search_and_choose(&mut window, "db (");
    window.click("save-host");
    assert!(stored(&mut window, other.id).jump_host == Some(db.id));
    let details = window.label("host-details").unwrap();
    let way = "Through: gateway → bastion → db";
    assert!(details.contains(way), "{details}");

    // Whatever else is changed leaves the way alone.
    window.click("edit-host");
    window.input("new ");
    window.click("save-host");
    assert!(stored(&mut window, other.id).jump_host == Some(db.id));
    window.click("edit-host");
    open_choices(&mut window);
    search_and_choose(&mut window, "Direct");
    window.click("save-host");
    assert!(stored(&mut window, other.id).jump_host.is_none());
}

/// Every obstacle, with what the side panel says about the way and about the reason.
/// The Host itself would answer.
#[gpui_kit::test]
async fn never_connects_directly_if_the_way_is_blocked(cx: &mut TestAppContext) {
    let (listener, port) = silent_host();
    listener.set_nonblocking(true).unwrap();
    let mut db = target("blocked-db", port).named("db");
    let mut bastion = target("blocked-bastion", 22).named("bastion");
    let mut gateway = target("blocked-gateway", 22).named("gateway");
    bastion.jump_host = Some(gateway.id);
    db.jump_host = Some(bastion.id);
    gateway.host.login = HostLogin::Own(cryterm_vault::Login {
        user: String::new(),
        key: None,
        password: None,
    });
    let all = vec![db.clone(), bastion.clone(), gateway.clone()];
    let mut window = Window::open_with(all, cx).await;
    let nobody = HostId::random();
    let (bastion_id, gateway_id, db_id) = (bastion.id, gateway.id, db.id);
    type Change = Box<dyn FnOnce(&mut Window)>;
    let obstacles: [(Change, &str, &str); 5] = [
        (
            Box::new(|_| {}),
            "gateway → bastion",
            "gateway has no user to log in as.",
        ),
        (
            Box::new(move |window| {
                change(window, gateway_id, |host| {
                    host.deleted_at = Some(std::time::SystemTime::now());
                });
            }),
            "gateway (in the trash) → bastion",
            "The jump host gateway is in the trash.",
        ),
        (
            Box::new(move |window| {
                change(window, bastion_id, move |host| {
                    host.jump_host = Some(nobody)
                });
            }),
            "Missing host → bastion",
            "A jump host on the way to this host is no longer in the vault.",
        ),
        (
            Box::new(move |window| {
                change(window, bastion_id, move |host| host.jump_host = Some(db_id));
            }),
            "db → bastion",
            "The jump hosts of this host lead in a circle.",
        ),
        (
            // A circle that the Host itself is not a part of.
            Box::new(move |window| {
                change(window, gateway_id, move |host| {
                    host.deleted_at = None;
                    host.jump_host = Some(bastion_id);
                });
                change(window, bastion_id, move |host| {
                    host.jump_host = Some(gateway_id);
                });
            }),
            "bastion → gateway → bastion",
            "The jump hosts of this host lead in a circle.",
        ),
    ];
    for (block, way, reason) in obstacles {
        block(&mut window);
        select(&mut window, &db);
        let details = window.label("host-details").unwrap();
        assert!(details.contains(&format!("Through: {way}\n")), "{details}");
        assert_eq!(window.label("connect-obstacle").unwrap(), reason);
        let is_disabled = window.update(|window, _| window.find("connect").disabled());
        assert_eq!(is_disabled, Some(true));
        window.press("enter");
        window.draw();
        window.update(|window, cx| window.double_click(host_element_id(db_id), cx));
        window.advance_clock(Duration::ZERO);
        window.toggle_palette();
        window.choose("db");
        assert_eq!(window.tabs().len(), 1, "{reason}");

        // Not even if something gets around all that.
        connect(&mut window, &db);
        assert_eq!(window.state(), SessionState::WithoutKey);
        assert_eq!(notice(&mut window), reason);
        let is_disabled = window.update(|window, _| window.find("reconnect").disabled());
        assert_eq!(is_disabled, Some(true));
        window.close_tab(1);
    }
    assert_nobody_came(&listener);

    // The form shows what cannot be, so that it can be taken away.
    change(&mut window, db_id, move |host| {
        host.jump_host = Some(nobody)
    });
    window.click("edit-host");
    assert_eq!(open_choices(&mut window)[..2], ["Direct", "Missing host"]);
    window.press("escape");
    window.click("save-host");
    assert!(stored(&mut window, db_id).jump_host == Some(nobody));
}

#[track_caller]
fn assert_nobody_came(listener: &TcpListener) {
    let error = listener.accept().map(|_| ()).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
}

/// The whole way: every Host is confirmed and asks for its password once, and after
/// a restart none does.
#[gpui_kit::test]
async fn asks_for_every_host_on_the_way_once(cx: &mut TestAppContext) {
    let last = LoginHost::new("jump-last", "last-secret");
    let second = LoginHost::leading_to("jump-second", "second-secret", vec![(INNER, last.port())]);
    let first = LoginHost::leading_to(
        "jump-first",
        "first-secret",
        vec![("second.example.com", second.port())],
    );
    let gateway = first.target("gateway");
    let mut bastion = second.target("bastion");
    bastion.address = "second.example.com".to_owned();
    bastion.jump_host = Some(gateway.id);
    let db = inner(&last, "db", &bastion);
    let dir = data_dir_with_hosts(vec![gateway.clone(), bastion.clone(), db.clone()]);
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    connect(&mut window, &db);
    let questions = [
        (&gateway, "first-secret", " It is on the way to db."),
        (&bastion, "second-secret", " It is on the way to db."),
        (&db, "last-secret", ""),
    ];
    for (index, (host, password, on_the_way)) in questions.into_iter().enumerate() {
        let details = trust(&mut window);
        let place = format!("Address: {}\nPort: {}\n", host.address, host.port);
        assert!(details.starts_with(&place), "{details}");
        let known = known_hosts(&mut window);
        assert_eq!(known.len(), index + 1);
        assert_eq!(known[index].address, host.address);
        assert!(known[index].jump_host == host.jump_host);

        let (title, place) = log_in(&mut window, password, true);
        assert_eq!(title, format!("Password for alice@{}", host.name));
        let expected = format!("The host is at {}, port {}.", host.address, host.port);
        assert_eq!(place, expected + on_the_way);
    }
    window.wait_for_state(SessionState::Connected);
    assert_eq!(first.received(), ["alice:first-secret"]);
    assert_eq!(second.received(), ["alice:second-secret"]);
    assert_eq!(last.received(), ["alice:last-secret"]);
    // The others are only on the way.
    assert_eq!(window.tiles("live-sessions").len(), 0);
    window.click_tab(0);
    assert_eq!(window.tiles("live-sessions").len(), 1);
    for (host, is_used) in [(&gateway, false), (&bastion, false), (&db, true)] {
        assert_eq!(stored(&mut window, host.id).last_used.is_some(), is_used);
        assert!(has_password(&mut window, host.id));
    }

    window.close();
    cx.update(|cx| cx.clear_key_bindings());
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    connect(&mut window, &db);
    window.wait_until("there is no question", |window| {
        let state = window.state();
        assert!(!matches!(
            state,
            SessionState::AwaitingHostKey | SessionState::AwaitingLogin
        ));
        state == SessionState::Connected
    });

    // Another way counts from the next connection on.
    change(&mut window, db.id, |host| host.jump_host = None);
    assert_eq!(window.state(), SessionState::Connected);
    let through = "Through: gateway → bastion";
    assert!(window.label("host-details").unwrap().contains(through));
    window.click_tab(0);
    select(&mut window, &db);
    assert!(!window.label("host-details").unwrap().contains("Through"));

    // The end of one session leaves the others over the same Jump Host alone.
    change(&mut window, db.id, move |host| {
        host.jump_host = Some(bastion.id)
    });
    connect(&mut window, &db);
    window.wait_for_state(SessionState::Connected);
    window.close_tab(1);
    assert_eq!(window.state(), SessionState::Connected);
    window.watch(Duration::from_millis(300));
    assert_eq!(window.state(), SessionState::Connected);
}

/// Both networks have a Host at the same address.
#[gpui_kit::test]
async fn tells_hosts_at_the_same_address_apart(cx: &mut TestAppContext) {
    let inners = ["same-1", "same-2"].map(|name| LoginHost::new(name, "secret"));
    let jumps = [("same-3", &inners[0]), ("same-4", &inners[1])]
        .map(|(name, next)| LoginHost::leading_to(name, "secret", vec![(INNER, next.port())]));
    let [left, right] =
        [("left", &jumps[0]), ("right", &jumps[1])].map(|(name, host)| host.target(name));
    let hosts = [
        inner(&inners[0], "db left", &left),
        inner(&inners[1], "db right", &right),
    ];
    let left_id = left.id;
    let all = vec![left, right, hosts[0].clone(), hosts[1].clone()];
    let mut window = Window::open_with(all, cx).await;
    for _ in 0..2 {
        for host in &hosts {
            connect(&mut window, host);
            window.wait_until("the way is open", |window| {
                match window.state() {
                    SessionState::AwaitingHostKey => {
                        trust(window);
                    }
                    SessionState::AwaitingLogin => {
                        log_in(window, "secret", true);
                    }
                    SessionState::Connecting => {}
                    state => assert_eq!(state, SessionState::Connected),
                }
                window.state() == SessionState::Connected
            });
        }
        // The second time, nobody is asked, because nothing has changed.
        assert_eq!(known_hosts(&mut window).len(), 4);
    }
    let inner = known_hosts(&mut window);
    let inner: Vec<_> = inner
        .iter()
        .filter(|known| known.address == INNER)
        .collect();
    assert_eq!(inner.len(), 2);
    assert!(inner[0].keys != inner[1].keys);

    // Only the key on the way of the selected one is forgotten.
    let kept = inner[1].clone();
    window.click_tab(0);
    select(&mut window, &hosts[0]);
    window.click("forget-host-key");
    let question = window.elements(Role::AlertDialog).remove(0);
    let place = format!("connect to {INNER}, port 22 through left, CryTerm");
    let text = question.description().unwrap();
    assert!(text.contains(&place), "{text}");
    window.click("answer-yes");
    let mut known = known_hosts(&mut window);
    known.retain(|known| known.address == INNER);
    assert!(known == [kept]);

    // Another way counts for connecting again, and there is no known key on it.
    change(&mut window, hosts[1].id, move |host| {
        host.jump_host = Some(left_id);
    });
    inners[1].hang_up();
    window.click_tab(4);
    window.wait_until("the session is over", |window| {
        matches!(window.state(), SessionState::Ended(_))
    });
    window.click("reconnect");
    let logins = inners[0].received().len();
    trust(&mut window);
    window.wait_for_state(SessionState::Connected);
    assert_eq!(inners[0].received().len(), logins + 1);
}

#[gpui_kit::test]
async fn names_the_host_that_is_the_reason(cx: &mut TestAppContext) {
    let closed = LoginHost::new("reason-closed", "secret");
    let open = LoginHost::leading_to("reason-open", "secret", Vec::new());
    let hosts = [("bastion", &closed), ("gateway", &open)].map(|(name, host)| {
        let jump = host.target(name);
        let target = inner(host, &format!("behind {name}"), &jump);
        (jump, target)
    });
    let all = hosts
        .iter()
        .flat_map(|(jump, host)| [jump.clone(), host.clone()]);
    let mut window = Window::open_with(all.collect(), cx).await;
    let ends = [
        (
            EndReason::JumpRefused,
            "bastion does not allow connections to other hosts.".to_owned(),
        ),
        (
            EndReason::UnreachableFromJumpHost,
            format!("gateway cannot reach {INNER}, port 22."),
        ),
    ];
    for ((jump, host), (reason, text)) in hosts.iter().zip(ends) {
        connect(&mut window, host);
        window.wait_for_state(SessionState::AwaitingHostKey);
        window.click("reject-host-key");
        window.wait_for_end(EndReason::HostKeyRejected);
        let rejected = format!(
            "You did not trust {}, so CryTerm did not log in.",
            jump.name
        );
        assert_eq!(notice(&mut window), rejected);

        window.click("reconnect");
        trust(&mut window);
        log_in(&mut window, "wrong", true);
        window.wait_until("it asks again", |window| {
            window.state() == SessionState::AwaitingLogin
        });
        assert!(!has_password(&mut window, jump.id));
        log_in(&mut window, "secret", true);
        window.wait_for_end(reason);
        assert_eq!(notice(&mut window), text);
        // It has been accepted, even though the way ends there.
        window.wait_until("the password is saved", |window| {
            has_password(window, jump.id)
        });
        assert!(!has_password(&mut window, host.id));
    }

    // Another key of the Jump Host leads to its own one, not to that of the target.
    let (jump, host) = hosts[0].clone();
    window.vault(|vault, cx| {
        let change = |contents: &mut cryterm_vault::Contents| {
            let keys = contents.known_hosts[1].keys.clone();
            contents.known_hosts[0].keys = keys;
        };
        vault.change(change, cx).detach();
    });
    connect(&mut window, &host);
    window.wait_for_end(EndReason::HostKeyChanged);
    let text = notice(&mut window);
    assert!(text.starts_with("bastion has another key"), "{text}");
    assert!(!text.contains("side panel"), "{text}");
    window.click("show-host-keys");
    let details = window.label("host-key-details").unwrap();
    let place = format!("Address: {}\nPort: {}\n", jump.address, jump.port);
    assert!(details.starts_with(&place), "{details}");
}

/// The same with OpenSSH, and with a command that runs there.
/// The one question that is open, with its text.
fn question(window: &mut Window) -> (String, String) {
    let dialogs = window.elements(Role::AlertDialog);
    let [dialog] = dialogs.as_slice() else {
        panic!("{} questions", dialogs.len());
    };
    let text = |text: Option<&str>| text.unwrap().to_owned();
    (text(dialog.label()), text(dialog.description()))
}

fn can_connect(window: &mut Window, host: &VaultHost) -> bool {
    select(window, host);
    window.update(|window, _| window.find("connect").disabled() != Some(true))
}

/// Deletes for good what is selected in the Trash, or all of it, and returns the
/// question.
fn purge(window: &mut Window, button: &'static str) -> (String, String) {
    window.click(button);
    let question = question(window);
    window.click("confirm-delete-for-good");
    window.advance_clock(Duration::ZERO);
    question
}

#[gpui_kit::test]
async fn names_the_hosts_behind_a_jump_host_before_it_is_deleted(cx: &mut TestAppContext) {
    let new = |name: &str| target(&format!("behind-{name}"), 22).named(name);
    let [mut bastion, gateway, other] = ["bastion", "gateway", "other"].map(new);
    let mut behind = ["db", "cache", "mail", "web", "wiki", "build", "chat"].map(new);
    for host in &mut behind {
        host.jump_host = Some(bastion.id);
    }
    bastion.jump_host = Some(gateway.id);
    // One in the Trash loses nothing.
    let mut trashed = new("trashed");
    trashed.jump_host = Some(gateway.id);
    trashed.deleted_at = Some(std::time::SystemTime::now());
    let db = behind[0].clone();
    let mut all = behind.to_vec();
    all.extend([&bastion, &gateway, &other, &trashed].map(Clone::clone));
    let mut window = Window::open_with(all, cx).await;
    let known = |jump_host| KnownHost {
        address: INNER.to_owned(),
        port: 22,
        jump_host,
        keys: vec!["ssh-ed25519 invented".to_owned()],
    };
    let entries = [None, Some(gateway.id), Some(bastion.id)].map(known);
    window.vault(|vault, cx| {
        let entries = entries.to_vec();
        let change = |contents: &mut cryterm_vault::Contents| contents.known_hosts = entries;
        vault.change(change, cx).detach();
    });
    window.advance_clock(Duration::ZERO);
    let contents = |window: &mut Window| window.vault(|vault, _| vault.contents().unwrap().clone());
    let before = contents(&mut window);

    select(&mut window, &gateway);
    window.click("delete-host");
    let text = "bastion connects through gateway. It cannot connect until it is restored or you \
                choose another way.";
    let title = "Delete “gateway”?".to_owned();
    assert_eq!(question(&mut window), (title, text.to_owned()));
    // The keyboard starts at the button that changes nothing.
    window.press("enter");
    assert!(window.dialogs().is_empty());
    assert!(contents(&mut window) == before);

    select(&mut window, &bastion);
    window.click("delete-host");
    let text = "db, cache, mail, web, wiki and 2 more connect through bastion. They cannot \
                connect until it is restored or you choose another way.";
    let title = "Delete “bastion”?".to_owned();
    assert_eq!(question(&mut window), (title, text.to_owned()));
    window.click("confirm-delete-host");
    assert!(!can_connect(&mut window, &db));
    window.click("undo-delete");
    assert!(can_connect(&mut window, &db));
    assert!(contents(&mut window) == before);

    // Nobody needs this one.
    select(&mut window, &other);
    window.click("delete-host");
    assert!(window.dialogs().is_empty());
    assert!(stored(&mut window, other.id).deleted_at.is_some());

    select(&mut window, &bastion);
    window.click("delete-host");
    window.click("confirm-delete-host");
    for host in &behind[2..] {
        let id = host.id;
        change(&mut window, id, |host| host.jump_host = None);
    }
    window.click_area("Trash");
    let (_, text) = purge(&mut window, "empty-trash");
    assert_eq!(
        text,
        "There is no way back, except from a backup. db and cache connect through bastion. They \
         cannot connect until you choose another way."
    );
    assert!(known_hosts(&mut window) == entries[..2]);

    // Another way makes it usable again.
    window.click_area("Hosts");
    assert!(!can_connect(&mut window, &db));
    window.click("edit-host");
    assert_eq!(open_choices(&mut window)[..2], ["Direct", "Missing host"]);
    search_and_choose(&mut window, "gateway");
    window.click("save-host");
    assert!(can_connect(&mut window, &db));
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn runs_a_command_on_a_host_behind_two_others(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let atlas = host.named("atlas");
    let cellar = host.hidden("cellar", &atlas);
    let attic = host.hidden("attic", &cellar);
    let dir = data_dir_with_hosts(vec![atlas.clone(), cellar.clone(), attic.clone()]);
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    for (index, (target, new_ones)) in [(&cellar, 2), (&attic, 1)].into_iter().enumerate() {
        connect(&mut window, target);
        for _ in 0..new_ones {
            trust(&mut window);
        }
        window.wait_for_state(SessionState::Connected);
        window.wait_for_prompt();
        window.run_command("hostname");
        window.wait_until("the name is there", |window| {
            let screen = window.screen();
            screen.lines().any(|line| line.trim() == "hidden-host")
        });
        assert_eq!(known_hosts(&mut window).len(), index + 2);
    }

    // Nothing depends on the other session, although both use the same Jump Host.
    window.close_tab(1);
    window.run_command("echo still-$((20 + 22))");
    window.wait_until("the shell answers", |window| {
        window.screen().contains("still-42")
    });
    window.close_tab(1);
    window.close();
    cx.update(|cx| cx.clear_key_bindings());

    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    connect(&mut window, &attic);
    window.wait_until("it is connected without a question", |window| {
        let state = window.state();
        assert_ne!(state, SessionState::AwaitingHostKey);
        state == SessionState::Connected
    });
    window.wait_for_prompt();
}
