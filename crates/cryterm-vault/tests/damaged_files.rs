//! What happens to a file that somebody or something else has changed.

mod support;

use std::{fs, path::Path};

use cryterm_vault::{Vault, VaultError, VaultKey, status};
use support::{
    HOST_PASSWORD, IDENTITY_PASSWORD, PASSWORD, PRIVATE_KEY, contents, create, password,
};

/// Where the header ends and the content begins.
const HEADER_LENGTH: usize = 206;

/// A Vault with contents, as the bytes of its file and its key.
fn vault_file(dir: &Path) -> (Vec<u8>, VaultKey) {
    let (mut vault, _) = create(dir);
    let filled = contents(&vault);
    vault.change(|contents| *contents = filled).unwrap();
    let key = VaultKey::from_bytes(vault.key().as_bytes());
    drop(vault);
    (fs::read(dir.join("vault.cryterm")).unwrap(), key)
}

fn unlock(dir: &Path, bytes: &[u8]) -> Result<Vault, VaultError> {
    fs::write(dir.join("vault.cryterm"), bytes).unwrap();
    Vault::unlock(dir, &password(PASSWORD))
}

#[test]
fn a_change_anywhere_is_noticed() {
    let dir = tempfile::tempdir().unwrap();
    let (mut bytes, key) = vault_file(dir.path());
    let path = dir.path().join("vault.cryterm");
    for position in 0..bytes.len() {
        bytes[position] ^= 1;
        fs::write(&path, &bytes).unwrap();
        // The key skips the slow password, which would take minutes here.
        assert!(
            Vault::unlock_with_key(dir.path(), &key).is_err(),
            "byte {position}"
        );
        bytes[position] ^= 1;
    }
    fs::write(&path, &bytes).unwrap();
    Vault::unlock_with_key(dir.path(), &key).unwrap();
}

#[test]
fn tells_damage_from_a_wrong_password_where_it_can() {
    let dir = tempfile::tempdir().unwrap();
    let (bytes, _) = vault_file(dir.path());
    let recovery_envelope = 126;
    for position in [0, recovery_envelope, HEADER_LENGTH, bytes.len() - 1] {
        let mut changed = bytes.clone();
        changed[position] ^= 1;
        let error = unlock(dir.path(), &changed).unwrap_err();
        assert_eq!(error, VaultError::Damaged, "byte {position}");
    }
}

#[test]
fn a_file_cut_off_or_extended_is_damaged() {
    let dir = tempfile::tempdir().unwrap();
    let (bytes, key) = vault_file(dir.path());
    let mut extended = bytes.clone();
    extended.push(0);
    for changed in [
        &[],
        &bytes[..5],
        &bytes[..HEADER_LENGTH - 1],
        &bytes[..HEADER_LENGTH],
        &bytes[..bytes.len() - 1],
        &extended,
    ] {
        let length = changed.len();
        let error = unlock(dir.path(), changed).unwrap_err();
        assert_eq!(error, VaultError::Damaged, "{length} bytes");
        let error = Vault::unlock_with_key(dir.path(), &key).unwrap_err();
        assert_eq!(error, VaultError::Damaged, "{length} bytes, with the key");
        assert_eq!(status(dir.path()), Err(VaultError::Damaged));
        let after = fs::read(dir.path().join("vault.cryterm")).unwrap();
        assert_eq!(after, changed, "the file was touched");
    }
}

#[test]
fn a_newer_version_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (mut bytes, key) = vault_file(dir.path());
    bytes[7] = 2;
    // A newer format may look different from here on.
    bytes.truncate(100);
    assert_eq!(
        unlock(dir.path(), &bytes).unwrap_err(),
        VaultError::NewerVersion
    );
    let error = Vault::unlock_with_key(dir.path(), &key).unwrap_err();
    assert_eq!(error, VaultError::NewerVersion);
    assert_eq!(status(dir.path()), Err(VaultError::NewerVersion));
    assert_eq!(fs::read(dir.path().join("vault.cryterm")).unwrap(), bytes);
}

/// A cost that was accepted would be answered with `WrongSecret`, because it
/// changes what the password gives.
#[test]
fn excessive_cost_is_rejected_before_any_work() {
    let dir = tempfile::tempdir().unwrap();
    let (bytes, _) = vault_file(dir.path());
    for (name, position, value) in [
        ("memory", 26, 1024 * 1024 + 1),
        ("memory", 26, u32::MAX),
        ("memory", 26, 0),
        ("passes", 30, 65),
        ("passes", 30, 0),
        ("lanes", 34, 17),
        ("lanes", 34, 0),
    ] {
        let mut changed = bytes.clone();
        changed[position..position + 4].copy_from_slice(&u32::to_le_bytes(value));
        let error = unlock(dir.path(), &changed).unwrap_err();
        assert_eq!(error, VaultError::Damaged, "{name} {value}");
    }
}

#[test]
fn nothing_in_the_file_is_readable() {
    let dir = tempfile::tempdir().unwrap();
    let (bytes, _) = vault_file(dir.path());
    for text in [
        "gatehouse",
        "gatehouse.example",
        "192.0.2.17",
        "ferryman",
        "bosun",
        "harbor",
        "lighthouse",
        "invented",
        HOST_PASSWORD,
        IDENTITY_PASSWORD,
        PRIVATE_KEY,
        PASSWORD,
    ] {
        let found = bytes
            .windows(text.len())
            .any(|window| window == text.as_bytes());
        assert!(!found, "{text}");
    }
}

#[test]
fn the_size_of_the_file_tells_little() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vault.cryterm");
    let (mut vault, _) = create(dir.path());
    let empty = fs::read(&path).unwrap().len();
    let filled = contents(&vault);
    vault.change(|contents| *contents = filled).unwrap();
    assert_eq!(fs::read(&path).unwrap().len(), empty);
    vault
        .change(|contents| contents.hosts[0].notes = "x".repeat(16 * 1024))
        .unwrap();
    assert_eq!(fs::read(&path).unwrap().len(), empty + 16 * 1024);
}

#[test]
fn writing_the_same_contents_twice_gives_different_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vault.cryterm");
    let (mut vault, _) = create(dir.path());
    vault.change(|_| ()).unwrap();
    let first = fs::read(&path).unwrap();
    vault.change(|_| ()).unwrap();
    let second = fs::read(&path).unwrap();
    assert_ne!(first[HEADER_LENGTH..], second[HEADER_LENGTH..]);
}
