//! Finding things in an open Vault, and what `Debug` shows of it.

mod support;

use std::time::SystemTime;

use cryterm_vault::{HostLogin, KeyId, SecretText, VaultError};
use support::{
    HOST_PASSWORD, IDENTITY_PASSWORD, PASSWORD, PRIVATE_KEY, contents, create, password,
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
    let filled = contents(&vault);
    vault.change(|contents| *contents = filled).unwrap();
    let contents = vault.contents();
    let HostLogin::Own(login) = &contents.hosts[1].login else {
        panic!("the second host has a login of its own");
    };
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
    ]
    .join("\n");
    for text in [
        PASSWORD,
        PRIVATE_KEY,
        HOST_PASSWORD,
        IDENTITY_PASSWORD,
        code.groups()[0],
        "192.0.2.17",
        "example",
        "ferryman",
        "bosun",
        "invented",
    ] {
        assert!(!output.contains(text), "{text} in {output}");
    }
    let key = format!("{:?}", vault.key().as_bytes());
    assert!(!output.contains(key.trim_matches(['[', ']'])));
    assert_eq!(format!("{:?}", vault.key()), "VaultKey");
    assert_eq!(format!("{:?}", login.password), "Some(SealedSecret)");
}
