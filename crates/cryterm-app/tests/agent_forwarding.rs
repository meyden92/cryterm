//! Lending keys to a Host. Most of it needs the test host, whose user can log in
//! to itself with the key of the first one.

mod support;

use std::time::{Duration, SystemTime};

use cryterm_app::{SessionState, host_element_id};
use cryterm_ssh::EndReason;
use cryterm_vault::{Contents, HostLogin, Identity, IdentityId, KeyId, Login};
use gpui_kit::{Role, TestAppContext, test::TestWindowExt};
use support::{
    session::Window,
    test_host::{GUEST_PASSWORD, TestHost},
    vault_host::{VaultHost, VaultKey},
};

/// Logs in from the test host to itself.
const LOG_IN: &str = "ssh -o StrictHostKeyChecking=no -o LogLevel=ERROR dev@localhost";

/// Signs with the second key that the agent shows.
const SIGN: &str =
    "ssh-add -L | tail -1 > k.pub; echo text | ssh-keygen -q -Y sign -n git -f k.pub";

/// A click that begins on a question newer than this answers nothing.
const TIME_TO_READ: Duration = Duration::from_millis(500);

const LOG_IN_QUESTION: &str = "“atlas” wants to use the key “github” to log in as dev";
const SIGN_QUESTION: &str = "“atlas” wants to use the key “work” to sign data for git";

/// Every test uses a name of its own.
fn key(test: &str, name: &str) -> VaultKey {
    VaultKey::generate(&format!("forwarding-{test}-{name}")).named(name)
}

/// A Host that nobody connects to, for its key.
fn owner(key: VaultKey) -> VaultHost {
    let name = format!("with {}", key.name);
    VaultHost::new("192.0.2.10", 22, "alice", key).named(&name)
}

/// The test host with the keys "github", which it knows, and "work", and a third
/// key that is not for it.
fn hosts(test_host: &TestHost, test: &str) -> Vec<VaultHost> {
    let mut atlas = test_host.named("atlas");
    atlas.key.name = "github".to_owned();
    let work = key(test, "work");
    atlas.forwarded_keys = vec![atlas.key.id, work.id];
    vec![atlas, owner(work), owner(key(test, "home"))]
}

/// Opens a session with the test host and gives it these keys.
async fn connected<'a>(test_host: &TestHost, test: &str, cx: &'a mut TestAppContext) -> Window<'a> {
    let hosts = hosts(test_host, test);
    let atlas = hosts[0].clone();
    let mut window = Window::open_with(hosts, cx).await;
    window.sessions(|sessions, window, cx| sessions.connect(&atlas, window, cx));
    window.look_at_shown();
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.click("accept-host-key");
    window.wait_for_state(SessionState::Connected);
    window.wait_for_prompt();
    window
}

fn question(window: &mut Window) -> Option<String> {
    window.label("key-request")
}

#[track_caller]
fn wait_for_question(window: &mut Window, text: &str) {
    window.wait_until("the host wants a key", |window| question(window).is_some());
    assert_eq!(question(window).unwrap(), text);
    window.advance_clock(TIME_TO_READ);
}

/// Runs a command and waits for how it ends. `number` tells it from others.
fn run(window: &mut Window, number: u32, command: &str) {
    window.run_command(&format!("{command}; echo end-$(({number} + 0)):$?"));
}

/// Fails if there is a question instead.
#[track_caller]
fn wait_for_result(window: &mut Window, number: u32) -> u32 {
    let mark = format!("end-{number}:");
    window.wait_until("the command ends", |window| {
        assert_eq!(question(window), None);
        window.screen().contains(&mark)
    });
    let screen = window.screen();
    let (_, code) = screen.split_once(&mark).unwrap();
    code.lines().next().unwrap().trim().parse().unwrap()
}

fn set_deleted(window: &mut Window, key: KeyId, deleted_at: Option<SystemTime>) {
    window.vault(|vault, cx| {
        let change = move |contents: &mut Contents| {
            let mut keys = contents.keys.iter_mut();
            keys.find(|other| other.id == key).unwrap().deleted_at = deleted_at;
        };
        vault.change(change, cx).detach();
    });
    window.advance_clock(Duration::ZERO);
}

/// The names of the keys to choose from, with whether they are chosen.
fn choice(window: &mut Window) -> Vec<(String, bool)> {
    let boxes = window.elements(Role::CheckBox).into_iter();
    let boxes = boxes.filter(|key| key.path().contains(&"forwarded-keys".into()));
    boxes
        .map(|key| {
            let is_chosen = key.checked() == Some(true);
            (key.label().unwrap().to_owned(), is_chosen)
        })
        .collect()
}

fn chosen(window: &mut Window) -> Vec<String> {
    let keys = choice(window)
        .into_iter()
        .filter(|(_, is_chosen)| *is_chosen);
    keys.map(|(name, _)| name).collect()
}

fn click_key(window: &mut Window, name: &str) {
    let boxes = window.elements(Role::CheckBox);
    let key = boxes.iter().find(|key| key.label() == Some(name)).unwrap();
    let id = key.path().last().unwrap().clone();
    window.update(|window, cx| window.click(id, cx));
}

fn stored_keys(window: &mut Window, host: &VaultHost) -> Vec<KeyId> {
    window.vault(|vault, _| {
        let mut hosts = vault.contents().unwrap().hosts.iter();
        let host = hosts.find(|other| other.id == host.id).unwrap();
        host.forwarded_keys.clone()
    })
}

fn edit(window: &mut Window, host: &VaultHost) {
    window.draw();
    window.update(|window, cx| window.click(host_element_id(host.id), cx));
    window.click("edit-host");
}

#[gpui_kit::test]
async fn lends_no_key_before_the_user_has_chosen_one(cx: &mut TestAppContext) {
    let (github, work) = (key("form", "github"), key("form", "work"));
    let atlas = owner(github.clone());
    let hosts = vec![atlas.clone(), owner(work.clone())];
    let mut window = Window::open_with(hosts, cx).await;
    // The whole form fits.
    window.resize(1280., 1200.);
    edit(&mut window, &atlas);
    let off = Some("Agent forwarding: Off".to_owned());
    window.click("cancel-host");
    assert_eq!(window.label("agent-forwarding"), off);

    // It begins with the key of the login, and saves nothing without a choice.
    window.click("edit-host");
    assert!(choice(&mut window).is_empty());
    window.click("forward-agent");
    assert_eq!(
        choice(&mut window),
        [("github".to_owned(), true), ("work".to_owned(), false)]
    );
    click_key(&mut window, "github");
    window.click("save-host");
    let problem = Some("Choose at least one key.".to_owned());
    assert_eq!(window.label("forwarding-problem"), problem);
    click_key(&mut window, "work");
    click_key(&mut window, "github");
    window.click("save-host");
    assert_eq!(stored_keys(&mut window, &atlas), [github.id, work.id]);
    let names = Some("Agent forwarding: github, work".to_owned());
    assert_eq!(window.label("agent-forwarding"), names);

    // Another login changes nothing about it.
    window.click("edit-host");
    assert_eq!(chosen(&mut window), ["github", "work"]);
    click_key(&mut window, "work");
    window.focus("choose-key");
    for key in ["enter", "down", "down", "down", "enter"] {
        window.press(key);
    }
    assert_eq!(window.label("choose-key").unwrap(), "Key: work");
    assert_eq!(chosen(&mut window), ["github"]);
    window.click("save-host");
    assert_eq!(stored_keys(&mut window, &atlas), [github.id]);

    // The rest can be changed while a chosen key is in the trash.
    set_deleted(&mut window, github.id, Some(SystemTime::now()));
    window.click("edit-host");
    assert_eq!(chosen(&mut window), ["github (in the trash)"]);
    window.click("host-group");
    window.input("work");
    window.click("save-host");
    assert_eq!(stored_keys(&mut window, &atlas), [github.id]);

    window.click("edit-host");
    window.click("forward-agent");
    assert!(choice(&mut window).is_empty());
    window.click("save-host");
    assert_eq!(stored_keys(&mut window, &atlas), []);
    assert_eq!(window.label("agent-forwarding"), off);
}

#[gpui_kit::test]
async fn begins_with_the_key_of_the_identity(cx: &mut TestAppContext) {
    let (github, work) = (key("identity", "github"), key("identity", "work"));
    let mut atlas = owner(github);
    let admin = Identity {
        id: IdentityId::random(),
        name: "admin".to_owned(),
        login: Login {
            user: "root".to_owned(),
            key: Some(work.id),
            password: None,
        },
        deleted_at: None,
    };
    atlas.login = HostLogin::Identity(admin.id);
    let mut window = Window::open_with(vec![atlas.clone(), owner(work)], cx).await;
    window.vault(|vault, cx| {
        vault
            .change(|contents| contents.identities.push(admin), cx)
            .detach();
    });
    window.advance_clock(Duration::ZERO);
    edit(&mut window, &atlas);
    window.click("forward-agent");
    assert_eq!(chosen(&mut window), ["work"]);
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn asks_once_for_each_key_and_session(cx: &mut TestAppContext) {
    let test_host = TestHost::shared();
    let mut window = connected(&test_host, "asks-once", cx).await;
    // Looking at the keys needs no answer.
    run(&mut window, 1, "ssh-add -l | wc -l");
    assert_eq!(wait_for_result(&mut window, 1), 0);
    assert!(window.screen().contains("\n2\n"), "{}", window.screen());

    run(&mut window, 2, &format!("{LOG_IN} true"));
    wait_for_question(&mut window, LOG_IN_QUESTION);
    window.click("allow-key-request");
    assert_eq!(wait_for_result(&mut window, 2), 0);
    run(&mut window, 3, &format!("{LOG_IN} true"));
    assert_eq!(wait_for_result(&mut window, 3), 0);

    // The other key is another question, and no only counts once.
    window.run_command("clear");
    run(&mut window, 4, SIGN);
    wait_for_question(&mut window, SIGN_QUESTION);
    window.click("deny-key-request");
    assert_ne!(wait_for_result(&mut window, 4), 0);
    run(&mut window, 5, SIGN);
    wait_for_question(&mut window, SIGN_QUESTION);
    window.click("allow-key-request");
    assert_eq!(wait_for_result(&mut window, 5), 0);
    assert!(window.screen().contains("BEGIN SSH SIGNATURE"));

    window.run_command("exit");
    window.wait_until("the session has ended", |window| {
        matches!(window.state(), SessionState::Ended(_))
    });
    window.click("reconnect");
    window.wait_for_state(SessionState::Connected);
    window.wait_for_prompt();
    run(&mut window, 6, &format!("{LOG_IN} true"));
    wait_for_question(&mut window, LOG_IN_QUESTION);
    // The question goes with its session.
    window.click("disconnect");
    window.wait_for_end(EndReason::ClosedByUser);
    assert_eq!(question(&mut window), None);
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn takes_neither_the_keyboard_nor_space_from_the_terminal(cx: &mut TestAppContext) {
    let test_host = TestHost::shared();
    let mut window = connected(&test_host, "keyboard", cx).await;
    window.toggle_palette();
    assert!(!window.offers("Answer key request"));
    window.press("escape");
    let size = window.size();
    window.run_command(&format!("({LOG_IN} true; echo from-$((40 + 2)):$?) &"));
    wait_for_question(&mut window, LOG_IN_QUESTION);
    assert_eq!(window.terminal_focused(), Some(true));
    window.press("enter");
    window.press("space");
    window.run_command("clear; read -r -s -n 1 key; echo typed:$key.");
    window.press("space");
    window.wait_until("the space arrives", |window| {
        window.screen().contains("typed:.")
    });
    window.wait_for_size_on_host();
    assert_eq!(window.size(), size);
    assert_eq!(question(&mut window).unwrap(), LOG_IN_QUESTION);

    // The same goes for a program that fills the screen.
    window.run_command("vim -u NONE");
    window.wait_until("the program is there", |window| {
        window.screen().contains("\n~\n")
    });
    window.input("i");
    window.input("a line");
    window.press("enter");
    window.input("another");
    window.wait_until("the text is there", |window| {
        window.screen().starts_with("a line\nanother")
    });
    assert_eq!(window.size(), size);
    window.press("escape");
    assert!(question(&mut window).is_some());
    window.run_command(":q!");
    window.wait_for_prompt();

    // Escape gives the keyboard back without an answer.
    let answer = |window: &mut Window| {
        window.toggle_palette();
        window.choose("Answer key request");
        window.draw();
        let has_focus =
            window.update(|window, _| window.find("deny-key-request").focused() == Some(true));
        assert!(has_focus);
    };
    answer(&mut window);
    window.press("escape");
    assert_eq!(window.terminal_focused(), Some(true));
    assert!(question(&mut window).is_some());
    answer(&mut window);
    window.press("tab");
    window.press("enter");
    assert_eq!(question(&mut window), None);
    assert_eq!(window.terminal_focused(), Some(true));
    window.wait_until("the login works", |window| {
        window.screen().contains("from-42:0")
    });
}

/// The Host decides when a question appears, so a click may have been meant for
/// what was there before.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn ignores_a_click_on_a_question_that_has_just_appeared(cx: &mut TestAppContext) {
    let test_host = TestHost::shared();
    let mut window = connected(&test_host, "just-appeared", cx).await;
    window.run_command(&format!("({LOG_IN} true; echo from-$((40 + 2)):$?) &"));
    window.wait_until("the host wants a key", |window| question(window).is_some());
    window.click("allow-key-request");
    assert_eq!(question(&mut window).unwrap(), LOG_IN_QUESTION);
    // The pointer is still on the button. When it is let go does not matter.
    window.press_mouse();
    window.advance_clock(TIME_TO_READ);
    window.release_mouse();
    assert_eq!(question(&mut window).unwrap(), LOG_IN_QUESTION);
    // The next one waits behind it.
    window.run_command(&format!(
        "({SIGN} > signature; echo signed-$((3 + 4)):$?) &"
    ));
    window.watch(Duration::from_secs(1));
    assert_eq!(question(&mut window).unwrap(), LOG_IN_QUESTION);
    window.click("allow-key-request");
    assert_eq!(question(&mut window).unwrap(), SIGN_QUESTION);
    window.click("allow-key-request");
    assert_eq!(question(&mut window).unwrap(), SIGN_QUESTION);
    // A click beside the buttons takes the keyboard from nobody.
    window.click("key-request");
    assert_eq!(window.terminal_focused(), Some(true));
    window.advance_clock(TIME_TO_READ);
    window.click("deny-key-request");
    assert_eq!(question(&mut window), None);
    window.wait_until("both have ended", |window| {
        let screen = window.screen();
        screen.contains("from-42:0") && screen.contains("signed-7:")
    });
    assert!(!window.screen().contains("signed-7:0"));
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn marks_a_tab_in_the_background_whose_host_wants_a_key(cx: &mut TestAppContext) {
    let test_host = TestHost::shared();
    let mut window = connected(&test_host, "background", cx).await;
    window.run_command(&format!("{LOG_IN} true"));
    window.click_tab(0);
    let mark = Some("Needs an answer".to_owned());
    window.wait_until("the tab has a mark", |window| window.tabs()[1].1 == mark);
    assert_eq!(question(&mut window), None);
    window.click_tab(1);
    assert_eq!(question(&mut window).unwrap(), LOG_IN_QUESTION);
    // The host gives up.
    window.press("ctrl-c");
    window.wait_until("the question is gone", |window| question(window).is_none());
    assert_eq!(window.tabs()[1].1, Some("Live".to_owned()));
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn lends_nothing_while_the_vault_is_locked_or_the_key_is_gone(cx: &mut TestAppContext) {
    let test_host = TestHost::shared();
    let mut window = connected(&test_host, "locked", cx).await;
    let log_in = format!("{LOG_IN} true");
    run(&mut window, 1, &log_in);
    wait_for_question(&mut window, LOG_IN_QUESTION);
    window.click("allow-key-request");
    assert_eq!(wait_for_result(&mut window, 1), 0);
    // One question is open, and a key that is allowed is wanted later.
    window.run_command(&format!("({SIGN}; echo signed-$((3 + 4)):$?) &"));
    wait_for_question(&mut window, SIGN_QUESTION);
    run(&mut window, 2, &format!("sleep 1; {log_in}"));
    window.press_lock();
    window.assert_only_the_lock_screen_is_there();
    window.wait_until("both have failed", |window| {
        let screen = window.screen();
        screen.contains("signed-7:") && screen.contains("end-2:")
    });
    window.unlock();
    assert_eq!(question(&mut window), None);
    assert_ne!(wait_for_result(&mut window, 2), 0);
    assert!(!window.screen().contains("signed-7:0"));
    window.run_command("clear");
    run(&mut window, 3, &log_in);
    assert_eq!(wait_for_result(&mut window, 3), 0);

    let host = window.vault(|vault, _| vault.contents().unwrap().hosts[0].clone());
    let [github, work] = host.forwarded_keys[..] else {
        panic!("two keys are forwarded");
    };
    set_deleted(&mut window, github, Some(SystemTime::now()));
    run(&mut window, 4, &log_in);
    assert_ne!(wait_for_result(&mut window, 4), 0);
    // So does a question that is open.
    run(&mut window, 5, SIGN);
    wait_for_question(&mut window, SIGN_QUESTION);
    set_deleted(&mut window, work, Some(SystemTime::now()));
    assert_ne!(wait_for_result(&mut window, 5), 0);
    // A key that comes back is not allowed any more.
    set_deleted(&mut window, github, None);
    window.run_command("clear");
    window.run_command(&log_in);
    wait_for_question(&mut window, LOG_IN_QUESTION);
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn asks_once_for_hundreds_of_requests(cx: &mut TestAppContext) {
    let test_host = TestHost::shared();
    let mut window = connected(&test_host, "hundreds", cx).await;
    window.run_command(
        "ssh-add -L | tail -1 > k.pub; for i in $(seq 300); do \
         (echo text | ssh-keygen -q -Y sign -n git -f k.pub >/dev/null 2>&1 && echo ok >> signed) & \
         done 2>/dev/null; clear; echo all-$((100 + 200))",
    );
    window.wait_until("all are there", |window| {
        window.screen().contains("all-300")
    });
    wait_for_question(&mut window, SIGN_QUESTION);
    let slowest = window.time_turns(100).into_iter().max().unwrap();
    assert!(slowest < Duration::from_secs(1), "{slowest:?}");
    window.click("allow-key-request");
    run(&mut window, 1, "wait; [ -s signed ]");
    assert_eq!(wait_for_result(&mut window, 1), 0);
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn tells_that_the_host_forwards_no_agent(cx: &mut TestAppContext) {
    let test_host = TestHost::shared();
    let mut guest = test_host.guest();
    guest.forwarded_keys = vec![guest.key.id];
    let mut window = Window::open(guest, cx).await;
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.click("accept-host-key");
    window.wait_for_state(SessionState::AwaitingLogin);
    window.input(GUEST_PASSWORD);
    window.press("enter");
    window.wait_for_state(SessionState::Connected);
    window.wait_until("the tab tells it", |window| {
        window.is_there("forwarding-refused")
    });
    let notice = "The host does not allow agent forwarding.";
    assert_eq!(window.label("forwarding-refused").unwrap(), notice);
    window.wait_for_prompt();
    window.click("dismiss-forwarding-refused");
    assert!(!window.is_there("forwarding-refused"));
    assert_eq!(window.state(), SessionState::Connected);
}

/// A new connection is a new Session, also if CryTerm has made it by itself.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn asks_again_after_it_has_connected_by_itself(cx: &mut TestAppContext) {
    let test_host = TestHost::exclusive();
    let mut window = connected(&test_host, "by-itself", cx).await;
    run(&mut window, 31, &format!("{LOG_IN} true"));
    wait_for_question(&mut window, LOG_IN_QUESTION);
    window.click("allow-key-request");
    assert_eq!(wait_for_result(&mut window, 31), 0);
    test_host.hang_up();
    window.wait_for_state(SessionState::WaitingToReconnect);
    window.wait_for_state(SessionState::Connected);
    window.wait_for_prompt();
    run(&mut window, 32, &format!("{LOG_IN} true"));
    wait_for_question(&mut window, LOG_IN_QUESTION);
}
