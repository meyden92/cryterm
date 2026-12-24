//! Finding things in an open Vault, and what `Debug` shows of it.

mod support;

use std::time::SystemTime;

use cryterm_vault::{
    Backspace, CursorShape, CursorStyle, FontSize, HostId, HostLogin, KeyId, SecretText,
    TerminalFont, TerminalSettings, Theme, VaultError,
};
use support::{
    EXAMPLE_CODE, HOST_PASSWORD, IDENTITY_PASSWORD, OTHER_PASSWORD, PASSWORD, PAST_PASSWORD,
    PRIVATE_KEY, SYNCED_PASSWORD, contents, create, fill_with_sync, password,
};

#[test]
fn finds_the_login_of_a_host() {
    let dir = tempfile::tempdir().unwrap();
    let (vault, _) = create(dir.path());
    let mut contents = contents(&vault);
    contents.identities[0].deleted_at = None;
    let (shared, own) = (contents.hosts[0].clone(), contents.hosts[1].clone());
    assert_eq!(contents.login(&shared).unwrap().user, "bosun");
    assert_eq!(contents.login(&own).unwrap().user, "ferryman");

    contents.identities[0].deleted_at = Some(SystemTime::now());
    assert_eq!(contents.login(&shared), None);
    contents.identities.clear();
    assert_eq!(contents.login(&shared), None);
}

#[test]
fn a_host_has_the_global_values_where_it_has_none_of_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let (vault, _) = create(dir.path());
    assert_eq!(vault.contents().terminal, TerminalSettings::default());
    let mut contents = contents(&vault);
    let global = contents.terminal.clone();
    assert_eq!(contents.terminal_settings(&contents.hosts[1]), global);
    let expected = TerminalSettings {
        theme: Theme::GruvboxLight,
        font: TerminalFont::JetBrainsMono,
        font_size: FontSize::new(20).unwrap(),
        cursor: CursorStyle {
            shape: CursorShape::Underline,
            blinks: false,
        },
        backspace: Backspace::Delete,
    };
    assert_eq!(contents.terminal_settings(&contents.hosts[0]), expected);

    contents.hosts[0].terminal.theme = None;
    let expected = TerminalSettings {
        theme: global.theme,
        ..expected
    };
    assert_eq!(contents.terminal_settings(&contents.hosts[0]), expected);
}

#[test]
fn a_font_size_out_of_range_cannot_be_read() {
    for size in 0..=u8::MAX {
        let is_allowed = (8..=32).contains(&size);
        assert_eq!(FontSize::new(size).is_some(), is_allowed);
        let read = serde_json::from_str::<FontSize>(&size.to_string());
        assert_eq!(read.ok(), FontSize::new(size));
    }
}

#[test]
fn a_key_that_does_not_exist_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    let (vault, _) = create(dir.path());
    let error = vault.private_key(KeyId::random()).unwrap_err();
    assert_eq!(error, VaultError::Missing);
}

#[test]
fn debug_shows_neither_secrets_nor_addresses() {
    let dir = tempfile::tempdir().unwrap();
    let (mut vault, code) = create(dir.path());
    fill_with_sync(&mut vault);
    let contents = vault.contents();
    let HostLogin::Own(login) = &contents.hosts[1].login else {
        panic!("the second host has a login of its own");
    };
    let sync = contents.sync.as_ref().unwrap();
    let output = [
        format!("{vault:?}"),
        format!("{contents:#?}"),
        format!("{:?}", contents.hosts[1]),
        format!("{login:?}"),
        format!("{:?}", contents.identities[0]),
        format!("{:?}", contents.keys[0]),
        format!("{:?}", contents.known_hosts[0]),
        format!("{:?}", password(PASSWORD)),
        format!("{:?}", SecretText::new(PRIVATE_KEY.to_owned())),
        format!("{code:?}"),
        format!("{:?}", vault.key()),
        format!("{:?}", login.password),
        format!("{:?}", contents.devices),
        format!("{:?}", contents.conflicts),
        format!("{:?}", contents.history),
        format!("{:?}", contents.history[0].before),
        format!("{:?}", contents.recovery),
        format!("{sync:?}"),
        format!("{:?}", sync.private_key),
        format!("{:?}", sync.base),
        format!("{:?}", sync.sent),
        format!("{:?}", sync.pending_key),
        format!("{:?}", contents.shared()),
        format!("{:?}", contents.workspaces),
        format!("{:?}", contents.port_forwards),
        format!("{:?}", contents.port_forwards[0].rule),
        format!("{:?}", contents.snippets),
        format!("{:?}", contents.terminal),
        format!("{:?}", contents.shortcuts),
        format!("{:?}", contents.settings),
    ]
    .join("\n");
    for text in [
        PASSWORD,
        PRIVATE_KEY,
        HOST_PASSWORD,
        IDENTITY_PASSWORD,
        PAST_PASSWORD,
        OTHER_PASSWORD,
        SYNCED_PASSWORD,
        code.groups()[0],
        &EXAMPLE_CODE[..4],
        "harbor",
        "{lines}",
        "cmd-shift-i",
        "192.0.2.17",
        "example",
        "ferryman",
        "bosun",
        "invented",
        // Bytes of what the sync keeps secret.
        "6, 6",
        "7, 7",
        "9, 9",
    ] {
        assert!(!output.contains(text), "{text} in {output}");
    }
    let key = format!("{:?}", vault.key().as_bytes());
    assert!(!output.contains(key.trim_matches(['[', ']'])));
    assert_eq!(format!("{:?}", vault.key()), "VaultKey");
    assert_eq!(format!("{:?}", login.password), "Some(SealedSecret)");
}

/// When something was last used stays on this device.
#[test]
fn what_is_shared_says_nothing_about_when_it_was_used() {
    let dir = tempfile::tempdir().unwrap();
    let (mut vault, _) = create(dir.path());
    fill_with_sync(&mut vault);
    let own = vault.contents().clone();
    let shared = own.shared();
    assert!(shared.hosts.iter().all(|host| host.last_used.is_none()));
    assert!(shared.keys.iter().all(|key| key.last_used.is_none()));

    let mut again = own.clone();
    again.set_shared(shared.clone());
    assert!(again == own, "nothing is lost");

    let (new_host, new_key) = (HostId::random(), KeyId::random());
    let mut other = shared.clone();
    other.hosts.insert(0, other.hosts[0].clone());
    other.hosts[0].id = new_host;
    other.keys[0].id = new_key;
    other.identities.clear();
    other.known_hosts.clear();
    other.devices.pop();
    other.conflicts.clear();
    other.history.clear();
    other.recovery = None;
    again.set_shared(other.clone());
    assert!(again.shared() == other);
    let last_used = again.hosts.iter().map(|host| host.last_used);
    let own_last_used = own.hosts.iter().map(|host| host.last_used);
    assert!(last_used.eq([None].into_iter().chain(own_last_used)));
    assert_eq!(again.keys[0].last_used, None);
    assert_eq!(again.settings, own.settings);
    assert!(again.sync == own.sync);
}
