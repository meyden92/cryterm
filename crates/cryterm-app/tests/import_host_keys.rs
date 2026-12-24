//! Taking over the host keys of a whole `known_hosts` file.

mod support;

use std::{
    fs,
    path::PathBuf,
    process::Command,
    time::{Duration, Instant, SystemTime},
};

use cryterm_app::SessionState;
use cryterm_vault::{Contents, HostId, KnownHost};
use gpui_kit::{Role, TestAppContext, px, test::TestWindowExt};
use support::{generate_key, session::Window, target, test_host::TestHost, vault_host::VaultHost};

/// A public key, for the one test that uses this name.
fn host_key(name: &str) -> String {
    let path = generate_key(name, "").with_extension("pub");
    let line = fs::read_to_string(path).unwrap();
    line.trim().strip_suffix(" test").unwrap().to_owned()
}

fn known(address: &str, port: u16, jump_host: Option<HostId>, keys: &[&str]) -> KnownHost {
    KnownHost {
        address: address.to_owned(),
        port,
        jump_host,
        keys: keys.iter().map(|key| (*key).to_owned()).collect(),
    }
}

fn host(name: &str, address: &str, port: u16) -> VaultHost {
    let mut host = target(name, port).named(name);
    host.address = address.to_owned();
    host
}

fn write(window: &Window, content: &str) -> PathBuf {
    let path = window.ssh_dir.path().join("known_hosts");
    fs::write(&path, content).unwrap();
    path
}

fn trust(window: &mut Window, known_hosts: Vec<KnownHost>) {
    window.vault(|vault, cx| {
        let change = |contents: &mut Contents| contents.known_hosts = known_hosts;
        vault.change(change, cx).detach();
    });
    window.advance_clock(Duration::ZERO);
}

fn stored(window: &mut Window) -> Vec<KnownHost> {
    window.vault(|vault, _| vault.contents().unwrap().known_hosts.clone())
}

/// Opens the import and waits for what it finds.
fn open_import(window: &mut Window) {
    window.click_area("Keys");
    window.click("show-known-keys");
    window.click("import-host-keys");
    window.wait_until("the file is read", |window| {
        window.is_there("host-key-counts") || window.is_there("no-known-hosts")
    });
}

fn import(window: &mut Window) {
    window.click("start-import");
    window.wait_until("it is imported", |window| window.is_there("finish-import"));
}

fn counts(window: &mut Window) -> String {
    window.label("host-key-counts").unwrap()
}

/// What is not imported, as far as it is in view.
fn left_out(window: &mut Window) -> Vec<String> {
    let mut lines = window.elements(Role::Label);
    lines.retain(|line| line.path().contains(&"left-out".into()));
    let lines = lines.iter().map(|line| line.label().unwrap().to_owned());
    lines.collect()
}

#[gpui_kit::test]
async fn finds_the_way_of_every_key_and_replaces_none(cx: &mut TestAppContext) {
    let gateway = host("import-gateway", "gateway.example.com", 22);
    let mut db = host("import-db", "10.0.0.5", 22);
    db.jump_host = Some(gateway.id);
    let mut left = host("import-left", "10.0.0.6", 22);
    left.jump_host = Some(gateway.id);
    let right = host("import-right", "10.0.0.6", 22);
    let quarry = host("import-quarry", "Quarry.example.com", 2222);
    let gateway_id = gateway.id;
    let hosts = vec![gateway, db, left, right, quarry];
    let mut window = Window::open_with(hosts, cx).await;
    let [a, b, c] = ["import-a", "import-b", "import-c"].map(host_key);
    let confirmed = vec![
        known("gateway.example.com", 22, None, &[&a]),
        known("harbor.example.com", 22, None, &[&a]),
        known("ember.example.com", 22, None, &["ssh-ed25519 nonsense"]),
    ];
    trust(&mut window, confirmed.clone());
    let path = support::unused_path("import-ecdsa");
    let status = Command::new("ssh-keygen")
        .args(["-q", "-t", "ecdsa", "-C", "", "-N", "", "-f"])
        .arg(&path)
        .status();
    assert!(status.unwrap().success());
    let ecdsa = fs::read_to_string(path.with_extension("pub")).unwrap();
    let ecdsa = ecdsa.trim();
    let path = write(
        &window,
        &format!(
            "# mine\r\n\
             gateway.example.com {a}\r\n\
             10.0.0.5 {b}\r\n\
             10.0.0.6 {b}\r\n\
             [quarry.example.com]:2222 {c}\r\n\
             not a key\r\n\
             Harbor.example.com,birch.example.com {b}\r\n\
             harbor.example.com {ecdsa}\r\n\
             ember.example.com {b}\r\n\
             *.wild.example.com {b}\r\n\
             @revoked willow.example.com {c}\r\n\
             @cert-authority * {c}\r\n\
             willow.example.com {c}"
        ),
    );
    let before = fs::read(&path).unwrap();
    open_import(&mut window);
    assert_eq!(counts(&mut window), "New: 4, known already: 1, left out: 8");
    let lines = [
        "Line 7: Harbor.example.com: its ssh-ed25519 key differs from the one you trust",
        "Line 9: ember.example.com: a key you trust cannot be read",
        "Line 4: 10.0.0.6: its hosts are reached in different ways",
        "Line 6: cannot be read",
        "Line 10: a pattern, and for no host in the vault",
        "Line 11: revoked",
        "Line 12: a certificate authority",
        "Line 13: willow.example.com: its key is revoked",
    ];
    assert_eq!(left_out(&mut window), lines);
    // Nothing happens before the user wants it.
    assert!(stored(&mut window) == confirmed);

    import(&mut window);
    assert_eq!(
        counts(&mut window),
        "Imported: 4, known already: 1, left out: 8"
    );
    assert_eq!(left_out(&mut window), lines);
    let mut expected = confirmed;
    expected[1].keys.push(ecdsa.to_owned());
    expected.extend([
        known("10.0.0.5", 22, Some(gateway_id), &[&b]),
        known("Quarry.example.com", 2222, None, &[&c]),
        known("birch.example.com", 22, None, &[&b]),
    ]);
    let mut imported = stored(&mut window);
    imported.sort_by_key(|known| {
        let mut expected = expected.iter();
        expected.position(|expected| expected.address == known.address)
    });
    assert!(imported == expected);
    window.click("finish-import");
    assert!(window.is_there("filter"));

    // Nothing is new the second time.
    let after = stored(&mut window);
    open_import(&mut window);
    assert_eq!(counts(&mut window), "New: 0, known already: 5, left out: 8");
    let is_disabled = window.update(|window, _| window.find("start-import").disabled());
    assert_eq!(is_disabled, Some(true));
    assert!(stored(&mut window) == after);
    assert_eq!(fs::read(path).unwrap(), before);
}

#[gpui_kit::test]
async fn takes_nothing_over_unless_the_user_goes_on(cx: &mut TestAppContext) {
    let mut window =
        Window::open_with(vec![host("import-stop", "atlas.example.com", 22)], cx).await;
    window.click_area("Keys");
    open_import(&mut window);
    assert_eq!(
        window.label("no-known-hosts").as_deref(),
        Some("No host keys to import")
    );
    let other = window.ssh_dir.path().join("other");
    let key = host_key("import-stop-key");
    fs::write(&other, format!("atlas.example.com {key}\n")).unwrap();
    window.click("choose-known-hosts");
    window.choose_file(Some(other));
    window.wait_until("the file is read", |window| {
        window.is_there("host-key-counts")
    });
    assert_eq!(counts(&mut window), "New: 1, known already: 0, left out: 0");
    window.press("escape");
    assert!(window.is_there("filter"));

    // The user confirms another key meanwhile.
    write(&window, &format!("atlas.example.com {key}\n"));
    open_import(&mut window);
    let confirmed = known(
        "atlas.example.com",
        22,
        None,
        &[&host_key("import-stop-other")],
    );
    trust(&mut window, vec![confirmed.clone()]);
    window.wait_until("it is compared again", |window| {
        counts(window) == "New: 0, known already: 0, left out: 1"
    });
    trust(&mut window, Vec::new());
    window.wait_until("it is compared again", |window| {
        counts(window) == "New: 1, known already: 0, left out: 0"
    });

    window.press_lock();
    window.unlock();
    window.click_area("Keys");
    assert!(!window.is_there("host-key-counts"));
    assert!(stored(&mut window).is_empty());
}

/// The user starts it while the Vault has something else to do.
#[gpui_kit::test]
async fn writes_nothing_that_the_user_has_not_seen(cx: &mut TestAppContext) {
    let gateway = host("import-way-gateway", "gateway.example.com", 22);
    let gateway_id = gateway.id;
    let atlas = host("import-way-atlas", "10.0.0.5", 22);
    let atlas_id = atlas.id;
    let mut deleted = host("import-way-deleted", "10.0.0.5", 22);
    deleted.jump_host = Some(gateway_id);
    deleted.deleted_at = Some(SystemTime::now());
    let mut window = Window::open_with(vec![gateway, atlas, deleted], cx).await;
    let key = host_key("import-way");
    write(&window, &format!("10.0.0.* {key}\n"));
    open_import(&mut window);
    assert_eq!(counts(&mut window), "New: 1, known already: 0, left out: 0");

    window.vault(|vault, cx| {
        let change = move |contents: &mut Contents| {
            let mut hosts = contents.hosts.iter_mut();
            hosts.find(|host| host.id == atlas_id).unwrap().jump_host = Some(gateway_id);
        };
        vault.change(change, cx).detach();
    });
    window.update(|window, cx| window.click("start-import", cx));
    window.wait_until("it has stopped", |window| window.is_there("import-failure"));
    assert!(stored(&mut window).is_empty());
    window.advance_clock(Duration::ZERO);
    window.update(|window, cx| window.click("start-import", cx));
    window.press_lock();
    window.unlock();
    assert!(stored(&mut window).is_empty());

    open_import(&mut window);
    import(&mut window);
    let expected = known("10.0.0.5", 22, Some(gateway_id), &[&key]);
    assert!(stored(&mut window) == [expected]);
}

#[gpui_kit::test]
async fn stays_usable_with_a_thousand_lines(cx: &mut TestAppContext) {
    let hosts = ["import-many-1", "import-many-2"];
    let hosts = hosts.map(|name| host(name, &format!("{name}.example.com"), 22));
    let mut window = Window::open_with(hosts.to_vec(), cx).await;
    let key = host_key("import-many");
    let lines = (1..=1000).map(|line| match line % 2 {
        0 => format!("host-{line}.example.com {key}\n"),
        _ => format!("*.host-{line}.example.com {key}\n"),
    });
    write(&window, &lines.collect::<String>());
    open_import(&mut window);
    assert_eq!(
        counts(&mut window),
        "New: 500, known already: 0, left out: 500"
    );
    window.resize(880., 540.);
    let started = Instant::now();
    window.draw();
    // Many times what an optimized build needs.
    assert!(started.elapsed() < Duration::from_secs(1));
    window.update(|window, _| {
        let path = window.find("config-path").bounds();
        let choose = window.find("choose-known-hosts").bounds();
        assert!(window.find("import-heading").bounds().right() < path.left());
        assert!(path.right() < choose.left() && path.size.width > px(200.));
        assert!(window.find("cancel-import").bounds().right() < px(880.));
    });
    import(&mut window);
    assert_eq!(stored(&mut window).len(), 500);
}

/// With a hashed line that OpenSSH has made.
#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn connects_without_a_question_afterwards(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let atlas = host.named("atlas");
    let mut window = Window::open_with(vec![atlas.clone()], cx).await;
    let line = format!("[{}]:{} {}\n", atlas.address, atlas.port, host.host_key());
    let path = write(&window, &line);
    let output = Command::new("ssh-keygen").arg("-Hf").arg(&path).output();
    assert!(output.unwrap().status.success());
    assert!(!fs::read_to_string(path).unwrap().contains(&atlas.address));
    open_import(&mut window);
    import(&mut window);
    window.sessions(|sessions, window, cx| sessions.open_another(&atlas, window, cx));
    window.look_at_shown();
    window.wait_until("it is connected without a question", |window| {
        let state = window.state();
        assert_ne!(state, SessionState::AwaitingHostKey);
        state == SessionState::Connected
    });
}
