//! The Hosts for working on the app. Release builds do not contain them.
#![cfg(debug_assertions)]

mod support;

use std::process::Command;

use cryterm_app::example_hosts::ExampleHosts;
use cryterm_vault::HostLogin;
use gpui_kit::{Role, TestAppContext};
use support::{
    generate_key,
    session::{PASSWORD, Window, data_dir_with_vault},
};

#[gpui_kit::test]
async fn fill_only_a_new_vault(cx: &mut TestAppContext) {
    let key_file = generate_key("example-hosts", "");
    let examples = ExampleHosts::load(&key_file).unwrap();
    cx.update(|cx| cx.set_global(examples));
    let existing = data_dir_with_vault();
    let mut window = Window::start(existing.path(), cx).await;
    window.unlock();
    assert!(window.is_there("no-hosts"));
    window.close();
    cx.update(|cx| cx.clear_key_bindings());

    let dir = tempfile::tempdir().unwrap();
    let mut window = Window::start(dir.path(), cx).await;
    window.input(PASSWORD);
    window.press("tab");
    window.input(PASSWORD);
    window.click("create-vault");
    window.vault(|vault, _| {
        let contents = vault.contents().unwrap();
        assert_eq!(contents.hosts.len(), 12);
        let through = |host: &&cryterm_vault::Host| host.jump_host.is_some();
        assert_eq!(contents.hosts.iter().filter(through).count(), 2);
        let mut forwards = contents.port_forwards.iter();
        assert_eq!(forwards.len(), 3);
        assert!(forwards.all(|forward| forward.host == contents.hosts[0].id));
        let key = contents.keys[0].id;
        for host in &contents.hosts {
            let HostLogin::Own(login) = &host.login else {
                panic!("{} has no login of its own", host.name);
            };
            assert_eq!(login.key, Some(key));
        }
    });
    window.close();
    cx.update(|cx| cx.clear_key_bindings());

    // From then on they are in the Vault like all others.
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    let mut cards = window.elements(Role::ListBoxOption);
    cards.retain(|card| card.path().contains(&"hosts".into()));
    assert_eq!(cards.len(), 12);
}

#[test]
fn need_a_key_that_can_be_used() {
    let path = support::unused_path("example-hosts-missing");
    let output = Command::new(env!("CARGO_BIN_EXE_cryterm"))
        .env("CRYTERM_EXAMPLE_HOSTS", &path)
        .output()
        .expect("the binary runs");
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(path.to_str().unwrap()), "{stderr}");
    assert!(stderr.contains("the file does not exist"), "{stderr}");
}
