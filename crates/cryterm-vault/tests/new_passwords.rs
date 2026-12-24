//! Changing the Master Password, and replacing it with the Recovery Code.

mod support;

use std::fs;

use cryterm_vault::{HostLogin, RecoveryCode, Vault, VaultError, VaultKey};
use support::{
    HOST_PASSWORD, IDENTITY_PASSWORD, PASSWORD, PRIVATE_KEY, contents, create, password,
};

const NEW_PASSWORD: &str = "entirely new password";

/// Every secret that [`contents`] seals can be read, in the Trash as well.
fn assert_secrets_open(vault: &Vault) {
    let contents = vault.contents();
    let open = |secret| vault.unseal(secret).unwrap().as_str().to_owned();
    let private_key = vault.private_key(contents.keys[0].id).unwrap();
    assert_eq!(private_key.as_str(), PRIVATE_KEY);
    let HostLogin::Own(login) = &contents.hosts[1].login else {
        panic!("the second host has a login of its own");
    };
    assert_eq!(open(login.password.as_ref().unwrap()), HOST_PASSWORD);
    let login = &contents.identities[0].login;
    assert_eq!(open(login.password.as_ref().unwrap()), IDENTITY_PASSWORD);
}

#[test]
fn nothing_old_opens_the_vault_after_the_password_changed() {
    let dir = tempfile::tempdir().unwrap();
    let (mut vault, old_code) = create(dir.path());
    let filled = contents(&vault);
    vault.change(|contents| *contents = filled).unwrap();
    let id = vault.id();
    let old_key = VaultKey::from_bytes(vault.key().as_bytes());
    let old_contents = vault.contents().clone();

    let new_code = vault.change_password(&password(NEW_PASSWORD)).unwrap();
    assert_secrets_open(&vault);
    assert_eq!(vault.verify_password(&password(NEW_PASSWORD)), Ok(true));
    let old_secret = &old_contents.keys[0].private_key;
    assert_eq!(vault.unseal(old_secret).unwrap_err(), VaultError::Damaged);
    drop(vault);

    let wrong = VaultError::WrongSecret;
    let error = Vault::unlock(dir.path(), &password(PASSWORD)).unwrap_err();
    assert_eq!(error, wrong);
    let error = Vault::unlock_with_key(dir.path(), &old_key).unwrap_err();
    assert_eq!(error, wrong);
    let error = Vault::reset_password(dir.path(), &old_code, &password(PASSWORD)).unwrap_err();
    assert_eq!(error, wrong);

    let vault = Vault::unlock(dir.path(), &password(NEW_PASSWORD)).unwrap();
    assert_eq!(vault.id(), id);
    assert_eq!(vault.contents().known_hosts, old_contents.known_hosts);
    assert_eq!(vault.contents().hosts[0], old_contents.hosts[0]);
    assert_secrets_open(&vault);
    drop(vault);
    Vault::reset_password(dir.path(), &new_code, &password(PASSWORD)).unwrap();
}

#[test]
fn the_recovery_code_sets_a_new_password() {
    let dir = tempfile::tempdir().unwrap();
    let (mut vault, code) = create(dir.path());
    let filled = contents(&vault);
    vault.change(|contents| *contents = filled).unwrap();
    drop(vault);

    let (vault, new_code) =
        Vault::reset_password(dir.path(), &code, &password(NEW_PASSWORD)).unwrap();
    assert_secrets_open(&vault);
    assert_ne!(new_code.groups(), code.groups());
    drop(vault);

    let error = Vault::unlock(dir.path(), &password(PASSWORD)).unwrap_err();
    assert_eq!(error, VaultError::WrongSecret);
    let error = Vault::reset_password(dir.path(), &code, &password(PASSWORD)).unwrap_err();
    assert_eq!(error, VaultError::WrongSecret);
    assert_secrets_open(&Vault::unlock(dir.path(), &password(NEW_PASSWORD)).unwrap());
}

#[test]
fn accepts_the_recovery_code_however_it_is_typed() {
    let dir = tempfile::tempdir().unwrap();
    let (vault, mut code) = create(dir.path());
    drop(vault);
    for write in [
        |groups: [&str; 8]| groups.join("-"),
        |groups: [&str; 8]| groups.concat(),
        |groups: [&str; 8]| groups.join(" ").to_lowercase(),
        |groups: [&str; 8]| format!("  {}\n", groups.join(" - ")),
    ] {
        let typed = write(code.groups());
        let parsed = RecoveryCode::parse(&typed).expect("it is complete");
        (_, code) = Vault::reset_password(dir.path(), &parsed, &password(PASSWORD)).unwrap();
    }
}

#[test]
fn reads_a_recovery_code_as_crockford_defines_it() {
    let code = RecoveryCode::parse("oOiI lL89 abcd efgh jkmn pqrs tvwx yz01").unwrap();
    assert_eq!(
        code.groups(),
        [
            "0011", "1189", "ABCD", "EFGH", "JKMN", "PQRS", "TVWX", "YZ01"
        ]
    );
    for typed in [
        "",
        "0011-1189-ABCD-EFGH-JKMN-PQRS-TVWX-YZ0",
        "0011-1189-ABCD-EFGH-JKMN-PQRS-TVWX-YZ012",
        // Crockford leaves out the U.
        "0011-1189-ABCD-EFGH-JKMN-PQRS-TUWX-YZ01",
        "0011-1189-ABCD-EFGH-JKMN-PQRS-TVWX-YZ0\u{e4}",
    ] {
        assert!(RecoveryCode::parse(typed).is_none(), "{typed}");
    }
}

/// Stored, it would keep the password from ever being changed again.
#[test]
fn refuses_a_secret_sealed_before_the_password_changed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vault.cryterm");
    let (mut vault, _) = create(dir.path());
    let sealed_before = contents(&vault);
    vault.change_password(&password(NEW_PASSWORD)).unwrap();
    let (before, file) = (vault.contents().clone(), fs::read(&path).unwrap());

    let (hosts, identities, keys) = (
        sealed_before.hosts,
        sealed_before.identities,
        sealed_before.keys,
    );
    let refused = [
        vault.change(|contents| contents.hosts = hosts),
        vault.change(|contents| contents.identities = identities),
        vault.change(|contents| contents.keys = keys),
    ];
    assert_eq!(refused, [Err(VaultError::WrongSecret); 3]);
    assert_eq!(vault.contents(), &before);
    assert_eq!(fs::read(&path).unwrap(), file);

    let code = vault.change_password(&password(PASSWORD)).unwrap();
    drop(vault);
    Vault::reset_password(dir.path(), &code, &password(NEW_PASSWORD)).unwrap();
}
