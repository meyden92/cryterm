//! Trusting and forgetting host keys, which the Vault keeps.

mod support;

use std::{path::Path, time::Duration};

use cryterm_app::{SessionState, host_element_id, logging};
use cryterm_ssh::{EndReason, HostKey};
use cryterm_vault::{Contents, HostId, KnownHost, Password, Vault};
use gpui_kit::{TestAppContext, px, test::TestWindowExt};
use support::{
    generate_key,
    log::Log,
    network::{accept, silent_host},
    public_key_of,
    session::{PASSWORD, Window, data_dir_with_hosts},
    target,
    test_host::TestHost,
    vault_host::VaultHost,
};
use tempfile::TempDir;
use tracing_subscriber::util::SubscriberInitExt;

/// The port of the test host.
const PORT: u16 = 52222;

const UNREADABLE: &str = "The host key you trusted cannot be read from the vault, so CryTerm did \
                          not connect. Choose “Forget host key” in the side panel to be asked \
                          about it again.";

/// An entry for a direct connection.
fn known(address: &str, port: u16, keys: &[&str]) -> KnownHost {
    KnownHost {
        address: address.to_owned(),
        port,
        jump_host: None,
        keys: keys.iter().map(|&key| key.to_owned()).collect(),
    }
}

/// Puts the entries into the closed Vault in this folder.
fn store(dir: &Path, known_hosts: Vec<KnownHost>) {
    let password = Password::new(PASSWORD).unwrap();
    let mut vault = Vault::unlock(dir, &password).unwrap();
    let change = |contents: &mut Contents| contents.known_hosts = known_hosts;
    vault.change(change).unwrap();
}

/// The entries in the open Vault.
fn stored(window: &mut Window) -> Vec<KnownHost> {
    window.vault(|vault, _| vault.contents().unwrap().known_hosts.clone())
}

/// A new public key of a Host, for the one test that uses this name.
fn host_key(name: &str) -> String {
    let path = generate_key(name, "");
    let key = public_key_of(&path, "").unwrap();
    key.strip_suffix(" test").unwrap().to_owned()
}

/// Opens a window with an unlocked Vault that has these entries.
async fn open<'a>(
    host: &VaultHost,
    known_hosts: Vec<KnownHost>,
    cx: &'a mut TestAppContext,
) -> (Window<'a>, TempDir) {
    let dir = data_dir_with_hosts(vec![host.clone()]);
    store(dir.path(), known_hosts);
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    (window, dir)
}

fn connect(window: &mut Window, host: &VaultHost) {
    window.sessions(|sessions, window, cx| sessions.connect(host, window, cx));
    window.look_at_shown();
}

fn select(window: &mut Window, host: &VaultHost) {
    window.draw();
    window.update(|window, cx| window.click(host_element_id(host.id), cx));
}

#[gpui_kit::test]
async fn shows_the_known_keys_and_forgets_them_after_a_question(cx: &mut TestAppContext) {
    let mut atlas = target("panel", 2222);
    atlas.address = "atlas.example.com".to_owned();
    let (first, second) = (host_key("panel-first"), host_key("panel-second"));
    let jump_host = Some(HostId::random());
    let own = known("Atlas.Example.COM", 2222, &[&first, &second]);
    let others = [
        known("atlas.example.com", 22, &[&first]),
        known("harbor.example.com", 2222, &[&first]),
        KnownHost {
            jump_host,
            ..own.clone()
        },
    ];
    let all = [vec![own], others.to_vec()].concat();
    let (mut window, _dir) = open(&atlas, all.clone(), cx).await;
    select(&mut window, &atlas);
    let fingerprint = |key: &str| HostKey::from_openssh(key).unwrap().fingerprint();
    let details = format!(
        "Key type: ssh-ed25519\nFingerprint: {}\nKey type: ssh-ed25519\nFingerprint: {}",
        fingerprint(&first),
        fingerprint(&second)
    );
    assert_eq!(window.label("known-host-keys"), Some(details));

    // Only the main button means yes.
    let keep: [fn(&mut Window); 3] = [
        |window| window.press("enter"),
        |window| window.press("escape"),
        |window| window.click("answer-no"),
    ];
    for keep in keep {
        window.click("forget-host-key");
        assert_eq!(window.dialogs(), ["Forget the host key?"]);
        keep(&mut window);
        assert!(window.dialogs().is_empty());
        assert!(window.is_there("known-host-keys"));
    }
    assert!(stored(&mut window) == all);

    window.click("forget-host-key");
    window.click("answer-yes");
    assert!(!window.is_there("known-host-keys") && !window.is_there("forget-host-key"));
    assert!(stored(&mut window) == others);
}

/// Three keys, one of each usual type, are the most that a Host tends to have.
#[gpui_kit::test]
async fn leaves_room_for_every_button_in_the_smallest_window(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let atlas = target("room", port);
    let keys = ["room-1", "room-2", "room-3"].map(host_key);
    let keys = keys.each_ref().map(String::as_str);
    let (mut window, _dir) = open(&atlas, vec![known("127.0.0.1", port, &keys)], cx).await;
    window.resize(880., 540.);
    connect(&mut window, &atlas);
    window.click_tab(0);
    select(&mut window, &atlas);
    window.draw();
    window.update(|window, _| {
        let panel = window.find("side-panel").bounds();
        let forget = window.find("forget-host-key").bounds();
        assert!(forget.bottom() <= panel.bottom(), "{forget:?} in {panel:?}");
        // The panel scrolls, and nothing covers the space at its bottom.
        assert!(forget.bottom() <= panel.bottom() - px(16.), "{forget:?}");
        // One key can be read without scrolling.
        let heading = window.find("host-key-heading").bounds();
        let first_button = window.find("connect").bounds();
        let space = first_button.top() - heading.bottom();
        assert!(space > px(60.), "{space:?}");
    });
    // Usually there is room for all of them.
    window.resize(1280., 800.);
    window.update(|window, _| {
        let keys = window.find("known-host-keys").bounds();
        let first_button = window.find("connect").bounds();
        assert!(keys.bottom() < first_button.top(), "{keys:?}");
    });
}

#[gpui_kit::test]
async fn keeps_the_key_of_an_address_that_a_host_has_no_longer(cx: &mut TestAppContext) {
    let mut atlas = target("moved-away", 22);
    atlas.address = "atlas.example.com".to_owned();
    let key = host_key("moved-away-key");
    let (mut window, _dir) = open(&atlas, vec![known(&atlas.address, 22, &[&key])], cx).await;
    select(&mut window, &atlas);
    for (address, is_known) in [("harbor.example.com", false), ("atlas.example.com", true)] {
        window.click("edit-host");
        window.click("host-address");
        window.press("secondary-a");
        window.input(address);
        window.press("enter");
        let details = window.label("host-details").unwrap();
        assert!(details.contains(address), "{details}");
        assert_eq!(window.is_there("known-host-keys"), is_known, "{address}");
    }
}

/// Asking about whatever key the Host shows would let anybody take its place.
#[gpui_kit::test]
async fn does_not_connect_if_a_known_key_cannot_be_read(cx: &mut TestAppContext) {
    let (listener, port) = silent_host();
    listener.set_nonblocking(true).unwrap();
    let atlas = target("damaged", port);
    let good = host_key("damaged-good");
    let damaged = &good[..good.len() - 8];
    let entry = known("127.0.0.1", port, &[&good, damaged]);
    let (mut window, _dir) = open(&atlas, vec![entry], cx).await;
    connect(&mut window, &atlas);
    window.watch(Duration::from_millis(200));
    assert_eq!(window.state(), SessionState::UnreadableHostKey);
    assert_eq!(window.label("session-notice").as_deref(), Some(UNREADABLE));
    assert!(listener.accept().is_err());
    assert!(window.is_there("unreadable-host-key"));

    // Not without a decision of the user.
    window.click("reconnect");
    assert_eq!(window.state(), SessionState::UnreadableHostKey);
    window.click("forget-host-key");
    window.click("answer-yes");
    assert!(!window.is_there("unreadable-host-key"));
    window.click("reconnect");
    accept(&listener);
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn asks_only_once_even_after_a_restart(cx: &mut TestAppContext) {
    let log = Log::default();
    let writer = log.clone();
    logging::subscriber("trace,russh=trace", move || writer.clone(), false).init();
    let host = TestHost::shared();
    let atlas = host.target();
    let (mut window, dir) = open(&atlas, Vec::new(), cx).await;
    connect(&mut window, &atlas);
    window.wait_for_state(SessionState::AwaitingHostKey);
    assert!(stored(&mut window).is_empty());
    window.click("accept-host-key");
    window.wait_for_state(SessionState::Connected);
    let key = host.host_key();
    assert!(stored(&mut window) == [known("127.0.0.1", PORT, &[&key])]);
    window.quit();

    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    connect(&mut window, &atlas);
    window.wait_for_state(SessionState::Connected);

    let log = log.text();
    assert!(log.contains("session ended"), "{log}");
    let key = key.split(' ').nth(1).unwrap();
    let fingerprint = host.fingerprint();
    let fingerprint = fingerprint.strip_prefix("SHA256:").unwrap();
    for secret in [key, fingerprint, "127.0.0.1"] {
        assert!(!log.contains(secret), "{secret:?} is in the log:\n{log}");
    }
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn insists_on_the_stored_key_until_it_is_forgotten(cx: &mut TestAppContext) {
    let host = TestHost::exclusive();
    let atlas = host.target();
    let entry = known("127.0.0.1", PORT, &[&host.host_key()]);
    let (mut window, _dir) = open(&atlas, vec![entry], cx).await;
    let _replaced = host.replace_host_key();
    let before = host.log().len();
    connect(&mut window, &atlas);
    for _ in 0..2 {
        window.wait_for_end(EndReason::HostKeyChanged);
        let notice = window.label("session-notice").unwrap();
        assert!(notice.contains("“Forget host key”"), "{notice}");
        assert!(window.dialogs().is_empty());
        window.click("reconnect");
    }
    window.wait_for_end(EndReason::HostKeyChanged);
    window.click("forget-host-key");
    window.click("answer-yes");
    let log = host.wait_for_log(before, "Connection closed by", 3);
    assert!(!log.contains("Accepted publickey"), "{log}");

    window.click("reconnect");
    window.wait_for_state(SessionState::AwaitingHostKey);
    let details = window.label("host-key").unwrap();
    assert!(details.contains(&host.fingerprint()), "{details}");
    window.click("accept-host-key");
    window.wait_for_state(SessionState::Connected);
    assert!(stored(&mut window) == [known("127.0.0.1", PORT, &[&host.host_key()])]);
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn trusts_a_key_only_for_its_address_and_the_way_there(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut atlas = host.target();
    atlas.address = "localhost".to_owned();
    let key = host.host_key();
    let entry = known("LocalHost", PORT, &[&key]);
    let behind_a_jump_host = KnownHost {
        jump_host: Some(HostId::random()),
        ..entry.clone()
    };
    let others = vec![
        behind_a_jump_host,
        known("localhost", 22, &[&key]),
        known("127.0.0.1", PORT, &[&key]),
    ];
    let (mut window, _dir) = open(&atlas, others.clone(), cx).await;
    connect(&mut window, &atlas);
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.click("accept-host-key");
    window.wait_for_state(SessionState::Connected);
    let own = vec![known("localhost", PORT, &[&key])];
    assert!(stored(&mut window) == [others, own].concat());

    // The same address in other letters.
    window.click("disconnect");
    window.wait_for_end(EndReason::ClosedByUser);
    let change = |contents: &mut Contents| contents.known_hosts = vec![entry];
    window.vault(|vault, cx| vault.change(change, cx).detach());
    window.click("reconnect");
    window.wait_for_state(SessionState::Connected);
}

#[cfg(unix)]
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn does_not_log_in_if_the_trust_cannot_be_saved(cx: &mut TestAppContext) {
    use std::{fs, os::unix::fs::PermissionsExt};
    let host = TestHost::exclusive();
    let before = host.log().len();
    let atlas = host.target();
    let (mut window, dir) = open(&atlas, Vec::new(), cx).await;
    let set_mode = |mode| {
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(mode)).unwrap();
    };
    connect(&mut window, &atlas);
    window.wait_for_state(SessionState::AwaitingHostKey);
    set_mode(0o500);
    window.click("accept-host-key");
    let notice = "Your trust in the host is not saved, so CryTerm did not log in. The vault \
                  cannot be written: permission denied.";
    assert_eq!(window.label("session-notice").as_deref(), Some(notice));
    assert_eq!(window.tabs()[1].1.as_deref(), Some("Ended"));
    let log = host.wait_for_log(before, "Connection closed by", 1);
    assert!(!log.contains("Accepted publickey"), "{log}");
    window.watch(Duration::from_millis(500));
    assert_eq!(window.label("session-notice").as_deref(), Some(notice));

    set_mode(0o700);
    window.click("reconnect");
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.click("accept-host-key");
    window.wait_for_state(SessionState::Connected);
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn does_not_log_in_if_it_locks_while_the_trust_is_saved(cx: &mut TestAppContext) {
    let host = TestHost::exclusive();
    let before = host.log().len();
    let atlas = host.target();
    let (mut window, _dir) = open(&atlas, Vec::new(), cx).await;
    connect(&mut window, &atlas);
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.click_and_go_on("accept-host-key");
    assert!(stored(&mut window).is_empty());
    window.vault(|vault, cx| vault.lock(cx));
    window.wait_for_end(EndReason::ClosedByUser);
    window.unlock();
    window.watch(Duration::from_millis(500));
    assert_eq!(window.state(), SessionState::Ended(EndReason::ClosedByUser));
    let log = host.wait_for_log(before, "Connection closed by", 1);
    assert!(!log.contains("Accepted publickey"), "{log}");

    // The answer itself counts, because it was accepted before.
    window.click("reconnect");
    window.wait_for_state(SessionState::Connected);
}

/// In both tabs, the second one before the answer in the first one is saved.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn trusts_only_the_first_of_two_answers(cx: &mut TestAppContext) {
    let host = TestHost::exclusive();
    let before = host.log().len();
    let atlas = host.target();
    let (mut window, _dir) = open(&atlas, Vec::new(), cx).await;
    connect(&mut window, &atlas);
    window.wait_for_state(SessionState::AwaitingHostKey);
    let _replaced = host.replace_host_key();
    window.sessions(|sessions, window, cx| sessions.open_another(&atlas, window, cx));
    window.look_at(2);
    window.wait_for_state(SessionState::AwaitingHostKey);

    window.click_and_go_on("accept-host-key");
    window.draw();
    window.update(|window, cx| window.within("window-tabs").click(0_usize, cx));
    window.click_and_go_on("accept-host-key");
    assert!(stored(&mut window).is_empty());

    window.wait_for_state(SessionState::Connected);
    window.look_at(1);
    window.wait_for_end(EndReason::HostKeyChanged);
    assert!(stored(&mut window) == [known("127.0.0.1", PORT, &[&host.host_key()])]);
    let log = host.log().split_off(before);
    assert_eq!(log.matches("Accepted publickey").count(), 1, "{log}");
}
