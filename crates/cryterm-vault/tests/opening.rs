//! Creating a Vault, closing it and opening it again.

mod support;

use cryterm_vault::{
    KdfCost, Password, Protection, SecretText, Vault, VaultError, VaultKey, VaultStatus, status,
};
use support::{PASSWORD, contents, create, password};

#[test]
fn opens_with_the_password_and_with_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let (mut vault, _) = create(dir.path());
    let written = contents(&vault);
    vault
        .change(|contents| *contents = written.clone())
        .unwrap();
    let key = VaultKey::from_bytes(vault.key().as_bytes());
    let id = vault.id();
    drop(vault);

    let vault = Vault::unlock(dir.path(), &password(PASSWORD)).unwrap();
    assert_eq!(vault.contents(), &written);
    assert_eq!(vault.id(), id);
    drop(vault);
    let vault = Vault::unlock_with_key(dir.path(), &key).unwrap();
    assert_eq!(vault.contents(), &written);
}

#[test]
fn reads_only_whole_keys_from_text() {
    let mut bytes = [0xa5; 32];
    bytes[..3].copy_from_slice(&[0, 0x1f, 0xff]);
    let text = VaultKey::from_bytes(&bytes).to_hex();
    assert!(text.as_str().starts_with("001fffa5"));
    assert_eq!(VaultKey::from_hex(&text).unwrap().as_bytes(), &bytes);
    let text = text.as_str();
    for wrong in [
        "",
        &text[1..],
        &format!("{text}00"),
        &text.replace("1f", "1g"),
    ] {
        assert!(VaultKey::from_hex(&SecretText::new(wrong.to_owned())).is_none());
    }
}

#[test]
fn tells_whether_there_is_a_vault() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("not yet created");
    assert_eq!(status(&missing), Ok(VaultStatus::Missing));
    assert_eq!(status(dir.path()), Ok(VaultStatus::Missing));
    for dir in [missing.as_path(), dir.path()] {
        let error = Vault::unlock(dir, &password(PASSWORD)).unwrap_err();
        assert_eq!(error, VaultError::Missing);
    }

    let (vault, _) = Vault::create(&missing, &password(PASSWORD), KdfCost::MINIMUM).unwrap();
    let present = VaultStatus::Present {
        id: vault.id(),
        protection: Protection::Password,
    };
    assert_eq!(status(&missing), Ok(present));
}

#[test]
fn rejects_a_wrong_password_and_a_wrong_key() {
    let dir = tempfile::tempdir().unwrap();
    let (vault, _) = create(dir.path());
    assert_eq!(vault.verify_password(&password(PASSWORD)), Ok(true));
    let wrong = password("another password");
    assert_eq!(vault.verify_password(&wrong), Ok(false));
    drop(vault);

    let error = Vault::unlock(dir.path(), &wrong).unwrap_err();
    assert_eq!(error, VaultError::WrongSecret);
    let error = Vault::unlock_with_key(dir.path(), &VaultKey::from_bytes(&[7; 32])).unwrap_err();
    assert_eq!(error, VaultError::WrongSecret);
}

#[test]
fn accepts_a_password_however_its_umlauts_are_composed() {
    let dir = tempfile::tempdir().unwrap();
    let decomposed = password("zwo\u{308}lf Bo\u{308}gen Papier");
    drop(Vault::create(dir.path(), &decomposed, KdfCost::MINIMUM).unwrap());
    let composed = password("zw\u{f6}lf B\u{f6}gen Papier");
    Vault::unlock(dir.path(), &composed).unwrap();
}

#[test]
fn counts_the_characters_of_a_password_as_the_user_sees_them() {
    assert!(Password::new("zw\u{f6}lfZeichen").is_ok());
    // Twelve code points, but only eleven characters.
    assert!(Password::new("zwo\u{308}lfZeiche").is_err());
}

#[test]
fn calibrated_cost_opens_as_well() {
    let dir = tempfile::tempdir().unwrap();
    drop(Vault::create(dir.path(), &password(PASSWORD), KdfCost::calibrate()).unwrap());
    Vault::unlock(dir.path(), &password(PASSWORD)).unwrap();
}
