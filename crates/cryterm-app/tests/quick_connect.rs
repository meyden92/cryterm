//! Quick Connect in the Command Palette.

mod support;

use std::time::Duration;

use cryterm_app::{SessionState, host_element_id, logging};
use cryterm_ssh::{EndReason, local_user};
use cryterm_vault::{Contents, Host, HostLogin, KeyId};
use gpui_kit::{ClipboardItem, TestAppContext, test::TestWindowExt};
use support::{
    log::Log,
    login_host::LoginHost,
    network::silent_host,
    session::{Window, data_dir_with_hosts},
    target,
    test_host::TestHost,
    vault_host::VaultHost,
};
use tracing_subscriber::util::SubscriberInitExt;

const PASSWORD: &str = "password of alice";

/// What the palette shows for this text.
fn entries(window: &mut Window, text: &str) -> Vec<String> {
    window.toggle_palette();
    window.input(text);
    let entries = window.palette().unwrap();
    window.press("escape");
    entries
}

fn quick_connect(window: &mut Window, text: &str) {
    window.toggle_palette();
    window.choose(text);
}

fn contents<R>(window: &mut Window, read: impl FnOnce(&Contents) -> R) -> R {
    // What is still being written counts as well.
    window.advance_clock(Duration::ZERO);
    window.vault(|vault, _| read(vault.contents().expect("the vault is open")))
}

fn hosts(window: &mut Window) -> Vec<Host> {
    contents(window, |contents| contents.hosts.clone())
}

/// The Host of the shown tab.
fn shown_host(window: &mut Window) -> Host {
    window.sessions(|sessions, _, cx| {
        let session = sessions.active_terminal(cx).unwrap().session().unwrap();
        session.read(cx).host().clone()
    })
}

/// With which user, address, port and key the shown tab logs in.
fn shown_login(window: &mut Window) -> (String, String, u16, Option<KeyId>) {
    let host = shown_host(window);
    let HostLogin::Own(login) = host.login else {
        panic!("has an identity");
    };
    (login.user, host.address, host.port, login.key)
}

/// A Host that is of no use, but brings a key with this name.
fn with_key(name: &str) -> VaultHost {
    let mut host = target(name, 1);
    host.key.name = name.to_owned();
    host
}

/// In the Trash, but its key is still there.
fn trashed(mut host: VaultHost) -> VaultHost {
    host.deleted_at = Some(std::time::SystemTime::now());
    host
}

#[gpui_kit::test]
async fn names_the_target_or_the_mistake(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    let me = local_user();
    let targets = [
        ("root@example.com", "root@example.com"),
        ("  root@EXAMPLE.com  ", "root@EXAMPLE.com"),
        ("root@example.com:2222", "root@example.com:2222"),
        ("ssh root@example.com", "root@example.com"),
        ("ssh -p 2222 root@example.com", "root@example.com:2222"),
        ("ssh root@example.com -p2222", "root@example.com:2222"),
        ("ssh -l root example.com -p 22", "root@example.com"),
        ("root@example.com -p 2222", "root@example.com:2222"),
        ("first.last@corp@example.com", "first.last@corp@example.com"),
        ("root@192.0.2.1", "root@192.0.2.1"),
        ("root@[::1]:2222", "root@[::1]:2222"),
        ("root@[2001:db8::1]", "root@2001:db8::1"),
        ("ssh root@2001:db8::1", "root@2001:db8::1"),
        ("root@[fe80::1%eth0]:2222", "root@[fe80::1%eth0]:2222"),
        ("ssh example.com", &format!("{me}@example.com")),
    ];
    for (text, target) in targets {
        let expected = [format!("Connect to {target}")];
        assert_eq!(entries(&mut window, text), expected, "{text:?}");
    }

    let mistakes = [
        (
            "ssh -J bastion root@example.com",
            "-J is not supported here. Save the host to use a jump host.",
        ),
        (
            "ssh -oProxyCommand=x example.com",
            "-o is not supported here.",
        ),
        (
            "ssh user@host rm -rf /tmp/x",
            "“rm” is not supported here. Nothing can follow the address.",
        ),
        ("@example.com", "The user is missing."),
        (
            "root:secret@example.com",
            "A user cannot contain “:” or “/”.",
        ),
        ("root@", "The address is missing."),
        ("ssh -p 22", "The address is missing."),
        ("root@exa$mple", "“exa$mple” is not an address."),
        ("root@[::1", "“[::1” is not an address."),
        (
            "ssh root@192.0.2",
            "“192.0.2” is not a complete IP address.",
        ),
        ("root@example.com:", "The port is missing."),
        ("ssh example.com -p", "The port is missing."),
        (
            "root@example.com:0",
            "“0” is not a port. Ports go from 1 to 65535.",
        ),
        (
            "ssh -p 70000 example.com",
            "“70000” is not a port. Ports go from 1 to 65535.",
        ),
    ];
    for (text, mistake) in mistakes {
        window.toggle_palette();
        window.input(text);
        let entries = window.palette().unwrap();
        assert_eq!(entries, [mistake], "{text:?}");
        window.press("enter");
        assert_eq!(window.titles(), ["Vault"], "{text:?}");
        window.press("escape");
    }

    for text in ["example.com", "ssh", "ssh ", "root@192.0.2", "sshd x@y"] {
        assert!(entries(&mut window, text).is_empty(), "{text:?}");
    }
    assert_eq!(entries(&mut window, "snip"), ["Snippets", "New snippet"]);
    // The entry goes with the text.
    window.toggle_palette();
    window.input("root@h");
    assert_eq!(window.palette().unwrap(), ["Connect to root@h"]);
    for _ in 0..6 {
        window.press("backspace");
    }
    window.choose("snip");
    assert_eq!(window.shown_area(), "Snippets");
}

#[gpui_kit::test]
async fn uses_the_host_that_is_saved_for_the_target(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let mut atlas = target("quick-atlas", port).named("Atlas");
    atlas.address = "LocalHost".to_owned();
    // The search finds it by the start of its address.
    let longer = target("quick-longer", port).named("longer");
    let mut unlike = target("quick-unlike", port).named("unlike");
    unlike.address = "127.0.0.10".to_owned();
    let twins = ["one", "two"].map(|name| target("quick-twin", 1).named(name));
    let gone = trashed(target("quick-gone", 2).named("gone"));
    let mut all = vec![atlas.clone(), unlike, longer.clone(), gone];
    all.extend(twins);
    let count = all.len();
    let mut window = Window::open_with(all, cx).await;

    for text in [
        &format!("dev@localhost:{port}"),
        &format!("ssh -p {port} dev@LOCALHOST"),
        "ssh atlas",
    ] {
        window.toggle_palette();
        window.input(text);
        let entry = format!("Connect to dev@LocalHost:{port}");
        assert_eq!(window.palette().unwrap()[0], entry, "{text}");
        window.press("enter");
        assert_eq!(shown_host(&mut window).id, atlas.id, "{text}");
    }
    // It leads to its open tab.
    assert_eq!(window.titles(), ["Vault", "Atlas"]);

    quick_connect(&mut window, &format!("dev@127.0.0.1:{port}"));
    assert_eq!(shown_host(&mut window).id, longer.id);

    // Another user, one of two, one in the Trash, and a name with a user.
    for text in [
        &format!("root@localhost:{port}"),
        "dev@127.0.0.1:1",
        "dev@127.0.0.1:2",
        "ssh dev@longer",
    ] {
        quick_connect(&mut window, text);
        // Asks for the key.
        window.press("enter");
        let shown = shown_host(&mut window).id;
        assert!(
            hosts(&mut window).iter().all(|host| host.id != shown),
            "{text}"
        );
    }
    assert_eq!(hosts(&mut window).len(), count);
}

#[gpui_kit::test]
async fn takes_the_first_row_even_if_the_search_finds_a_host(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let mut longer = target("quick-prefix", port);
    longer.address = "127.0.0.10".to_owned();
    let mut window = Window::open_with(vec![longer.clone().named("longer")], cx).await;
    window.toggle_palette();
    window.input("dev@127.0.0.1");
    let expected = [
        "Connect to dev@127.0.0.1",
        "longer",
        "Browse files on longer",
    ];
    assert_eq!(window.palette().unwrap(), expected);
    // The user can still choose the other one.
    window.press("down");
    window.press("enter");
    assert_eq!(window.shown_tab(), "longer");
    quick_connect(&mut window, "dev@127.0.0.1");
    assert_eq!(window.shown_tab(), "127.0.0.1");
}

#[gpui_kit::test]
async fn never_runs_what_the_search_finds_before_the_first_row_is_there(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let mut longer = target("quick-early", port);
    longer.address = "127.0.0.10".to_owned();
    let mut window = Window::open_with(vec![longer.named("longer")], cx).await;
    window.toggle_palette();
    window.draw();
    window.update(|window, cx| {
        window.input("dev@127.0.0.1", cx);
        // Enter comes after the search, but before the first row is selected.
        window.defer(cx, |window, cx| window.press("enter", cx));
    });
    assert_eq!(window.titles(), ["Vault"]);
    window.press("enter");
    assert_eq!(window.shown_tab(), "127.0.0.1");
}

#[gpui_kit::test]
async fn offers_the_key_last_used_first(cx: &mut TestAppContext) {
    let host = LoginHost::new("quick-order", PASSWORD);
    let mut keys = ["quick-first", "quick-second", "quick-third"].map(with_key);
    keys[0].port = host.port();
    let dir = data_dir_with_hosts(keys.to_vec());
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    let address = format!("alice@127.0.0.1:{}", host.port());
    quick_connect(&mut window, &address);
    let ways = |names: [&str; 3]| {
        let mut ways = names.map(str::to_owned).to_vec();
        ways.push("No key, ask for a password".to_owned());
        ways
    };
    let expected = ways(["quick-first", "quick-second", "quick-third"]);
    assert_eq!(window.palette(), Some(expected));
    assert_eq!(window.titles(), ["Vault"]);
    window.press("escape");
    assert_eq!(window.palette(), None);
    assert_eq!(window.titles(), ["Vault"]);

    quick_connect(&mut window, &address);
    window.choose("third");
    assert_eq!(shown_login(&mut window).3, Some(keys[2].key.id));
    let is_used = |window: &mut Window| {
        contents(window, |contents| {
            let keys = contents.keys.iter();
            keys.map(|key| key.last_used.is_some()).collect::<Vec<_>>()
        })
    };
    window.look_at_shown();
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.click("accept-host-key");
    window.wait_for_state(SessionState::AwaitingLogin);
    // Only a login counts as a use.
    assert_eq!(is_used(&mut window), [false; 3]);
    window.input(PASSWORD);
    window.press("enter");
    window.wait_for_state(SessionState::Connected);
    assert_eq!(is_used(&mut window), [false, false, true]);
    // It has not seen the other keys.
    let key = keys[2].key.key.fingerprint(Default::default()).to_string();
    assert_eq!(host.received(), [key, format!("alice:{PASSWORD}")]);
    window.close();

    cx.update(|cx| cx.clear_key_bindings());
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    quick_connect(&mut window, &address);
    let expected = ways(["quick-third", "quick-first", "quick-second"]);
    assert_eq!(window.palette(), Some(expected));
    window.press("enter");
    let port = host.port();
    let login = (
        "alice".to_owned(),
        "127.0.0.1".to_owned(),
        port,
        Some(keys[2].key.id),
    );
    assert!(shown_login(&mut window) == login);

    quick_connect(&mut window, &address);
    window.choose("password");
    assert_eq!(shown_login(&mut window).3, None);
    // Every time in a new tab, besides the one from before the restart.
    assert_eq!(window.titles().len(), 4);

    // A login to a saved Host is a use as well.
    window.sessions(|sessions, window, cx| sessions.open_another(&keys[0], window, cx));
    window.look_at_shown();
    window.wait_for_state(SessionState::AwaitingLogin);
    window.input(PASSWORD);
    window.press("enter");
    window.wait_for_state(SessionState::Connected);
    assert_eq!(is_used(&mut window), [true, false, true]);
}

#[gpui_kit::test]
async fn skips_the_question_about_a_single_key(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let only = target("quick-only", 1);
    let mut window = Window::open_with(vec![only.clone()], cx).await;
    window.click("new-session");
    window.choose(&format!("root@127.0.0.1:{port}"));
    assert_eq!(window.palette(), None);
    assert_eq!(shown_login(&mut window).3, Some(only.key.id));
    assert_eq!(window.terminal_focused(), Some(true));
}

/// From an empty Vault to a saved Host.
#[gpui_kit::test]
async fn saves_the_host_while_its_session_goes_on(cx: &mut TestAppContext) {
    let log = Log::default();
    let writer = log.clone();
    // Also for the threads of Tokio.
    logging::subscriber("trace,russh=trace", move || writer.clone(), false).init();

    let host = LoginHost::new("quick-save", PASSWORD);
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.toggle_palette();
    // A pasted line break is no Enter.
    let text = format!("ssh -p {} alice@127.0.0.1\n", host.port());
    window.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string(text)));
    window.press("secondary-v");
    let entry = format!("Connect to alice@127.0.0.1:{}", host.port());
    assert_eq!(window.palette(), Some(vec![entry]));
    assert_eq!(window.titles(), ["Vault"]);
    window.press("enter");
    window.look_at_shown();
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.click("accept-host-key");
    window.wait_for_state(SessionState::AwaitingLogin);
    assert!(!window.is_there("save-password"));
    window.input(PASSWORD);
    window.press("enter");
    window.wait_for_state(SessionState::Connected);
    assert!(hosts(&mut window).is_empty());

    window.press_lock();
    window.unlock();
    assert_eq!(window.state(), SessionState::Connected);

    // The host key is known, although there is no Host for it.
    host.hang_up();
    window.wait_for_state(SessionState::WaitingToReconnect);
    window.click("reconnect");
    window.wait_for_state(SessionState::AwaitingLogin);
    window.input(PASSWORD);
    window.press("enter");
    window.wait_for_state(SessionState::Connected);

    let shown = shown_host(&mut window);
    window.click("save-as-host");
    assert_eq!(window.state(), SessionState::Connected);
    assert_eq!(window.titles(), ["Vault", "127.0.0.1"]);
    let saved = hosts(&mut window);
    assert!(saved == [shown.clone()]);
    assert!(!window.is_there("save-as-host"));
    window.click_tab(0);
    assert_eq!(window.tiles("live-sessions").len(), 1);
    window.update(|window, cx| window.click(host_element_id(shown.id), cx));
    assert!(window.is_there("open-terminal"));
    window.click("edit-host");
    assert!(window.is_there("host-form-title"));
    window.press("escape");

    // Not even once it is gone again.
    window.click("delete-host");
    window.click_tab(1);
    assert!(!window.is_there("save-as-host"));

    let log = log.text();
    assert!(log.contains("session ended"), "{log}");
    for secret in ["alice", "127.0.0.1", PASSWORD] {
        assert!(!log.contains(secret), "{secret:?} is in the log:\n{log}");
    }
}

#[gpui_kit::test]
async fn offers_to_save_only_what_is_not_there(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let twins = ["one", "two"].map(|name| target("quick-there", port).named(name));
    let mut window = Window::open_with(twins.to_vec(), cx).await;
    quick_connect(&mut window, &format!("dev@127.0.0.1:{port}"));
    window.press("enter");
    assert!(!window.is_there("save-as-host"));
    quick_connect(&mut window, &format!("root@127.0.0.1:{port}"));
    window.press("enter");
    assert!(window.is_there("save-as-host"));
    // The tab of a saved Host is not the place for it.
    window.sessions(|sessions, window, cx| sessions.open_another(&twins[0], window, cx));
    assert!(!window.is_there("save-as-host"));

    // Closing the tab leaves nothing behind.
    window.toggle_palette();
    window.choose("127.0.0.1");
    window.toggle_palette();
    window.choose("close tab");
    assert_eq!(hosts(&mut window).len(), 2);
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn runs_a_command_and_keeps_the_session_when_it_is_saved(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    // The test host does not know this key.
    let stranger = with_key("quick-stranger");
    let right = host.named("elsewhere").with_user("nobody");
    let mut window = Window::open_with(vec![stranger, right], cx).await;
    quick_connect(&mut window, "ssh dev@127.0.0.1 -p 52222");
    window.choose("stranger");
    window.look_at_shown();
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.click("accept-host-key");
    // Although the right key is in the Vault.
    window.wait_for_end(EndReason::AuthenticationRejected);

    quick_connect(&mut window, "ssh dev@127.0.0.1 -p 52222");
    let keys = window.palette().unwrap();
    let right = keys.iter().find(|key| *key != "quick-stranger").unwrap();
    window.choose(right);
    window.look_at_shown();
    window.wait_for_state(SessionState::Connected);
    window.wait_for_prompt();
    window.click("save-as-host");
    window.click("terminal");
    window.run_command("echo $((6 * 7))");
    window.wait_until("the shell answers", |window| {
        window.screen().contains("\n42\n")
    });
    let shown = shown_host(&mut window).id;
    assert!(hosts(&mut window).iter().any(|host| host.id == shown));
}
