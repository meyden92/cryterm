//! Making a Backup, and getting the contents of a Vault back from it.

mod support;

use std::{
    fs,
    io::ErrorKind,
    path::Path,
    time::{Duration, SystemTime},
};

use cryterm_vault::{
    AutoLock, Backup, HostLogin, KdfCost, RecoveryCode, Vault, VaultError, VaultStatus, status,
};
use support::{
    HOST_PASSWORD, IDENTITY_PASSWORD, PASSWORD, PRIVATE_KEY, contents, create, password,
};

const BACKUP_PASSWORD: &str = "password of the backup";
const NEW_PASSWORD: &str = "password on the new device";
const FILE_NAME: &str = "my.cryterm-backup";

/// A Vault with something in every field.
fn filled(dir: &Path) -> (Vault, RecoveryCode) {
    let (mut vault, code) = create(dir);
    let filled = contents(&vault);
    vault.change(|contents| *contents = filled).unwrap();
    (vault, code)
}

fn write_backup(vault: &Vault, path: &Path) -> Result<(), VaultError> {
    vault.write_backup(path, &password(BACKUP_PASSWORD), KdfCost::MINIMUM)
}

fn open_backup(path: &Path) -> Result<Backup, VaultError> {
    Backup::open(path, &password(BACKUP_PASSWORD))
}

fn file_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// The contents without the settings, and the secrets in them as `vault` opens
/// them, because they are sealed differently in every Vault.
fn comparable(vault: &Vault) -> (serde_json::Value, [String; 3]) {
    let contents = vault.contents();
    let HostLogin::Own(login) = &contents.hosts[1].login else {
        panic!("the second host has a login of its own");
    };
    let secrets = [
        login.password.as_ref().unwrap(),
        contents.identities[0].login.password.as_ref().unwrap(),
        &contents.keys[0].private_key,
    ]
    .map(|sealed| vault.unseal(sealed).unwrap().as_str().to_owned());

    let mut json = serde_json::to_value(contents).unwrap();
    for hidden in [
        "/settings",
        "/hosts/1/login/Own/password",
        "/identities/0/login/password",
        "/keys/0/private_key",
    ] {
        json.pointer_mut(hidden).unwrap().take();
    }
    (json, secrets)
}

fn assert_secrets_readable(vault: &Vault) {
    let (_, secrets) = comparable(vault);
    assert_eq!(secrets, [HOST_PASSWORD, IDENTITY_PASSWORD, PRIVATE_KEY]);
}

#[test]
fn a_new_vault_from_a_backup_has_the_same_contents() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let (old, _) = filled(&dir.path().join("old"));
    let before = SystemTime::now();
    write_backup(&old, &path).unwrap();
    assert_eq!(file_names(dir.path()), [FILE_NAME, "old"]);

    let backup = open_backup(&path).unwrap();
    let age = backup.created_at().duration_since(before).unwrap();
    assert!(age < Duration::from_secs(60), "{age:?}");
    // One of the two hosts and the only key are in the Trash.
    assert_eq!((backup.hosts(), backup.keys()), (1, 0));

    let new_dir = dir.path().join("new");
    let new_password = password(NEW_PASSWORD);
    let (new, code) =
        Vault::create_from_backup(&new_dir, backup, &new_password, KdfCost::MINIMUM).unwrap();
    assert!(comparable(&new) == comparable(&old));
    assert_secrets_readable(&new);
    assert_ne!(new.id(), old.id());
    // The settings belong to the device.
    assert_eq!(
        new.contents().settings.auto_lock,
        AutoLock::AfterMinutes(10)
    );
    drop(new);

    assert_secrets_readable(&Vault::unlock(&new_dir, &new_password).unwrap());
    Vault::reset_password(&new_dir, &code, &new_password).unwrap();
}

#[test]
fn restoring_replaces_the_contents_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let (old, _) = filled(&dir.path().join("old"));
    write_backup(&old, &path).unwrap();

    let current_dir = dir.path().join("current");
    let new_password = password(NEW_PASSWORD);
    let (mut current, code) = Vault::create(&current_dir, &new_password, KdfCost::MINIMUM).unwrap();
    let others = contents(&current);
    current.change(|contents| *contents = others).unwrap();
    current
        .change(|contents| contents.settings.auto_lock = AutoLock::WhenQuitting)
        .unwrap();
    let (id, settings) = (current.id(), current.contents().settings.clone());
    let key = *current.key().as_bytes();

    current.restore(open_backup(&path).unwrap()).unwrap();
    assert!(comparable(&current) == comparable(&old));
    assert_eq!(current.contents().settings, settings);
    assert_eq!((current.id(), current.key().as_bytes()), (id, &key));
    drop(current);
    let current = Vault::unlock(&current_dir, &new_password).unwrap();
    assert!(comparable(&current) == comparable(&old));
    drop(current);
    Vault::reset_password(&current_dir, &code, &new_password).unwrap();
}

#[test]
fn a_restore_that_cannot_be_written_does_not_happen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let (old, _) = filled(&dir.path().join("old"));
    write_backup(&old, &path).unwrap();
    let current_dir = dir.path().join("current");
    let (mut current, _) = filled(&current_dir);
    let before = current.contents().clone();

    // The Vault file cannot replace a folder.
    let file = current_dir.join("vault.cryterm");
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    let error = current.restore(open_backup(&path).unwrap()).unwrap_err();
    assert!(matches!(error, VaultError::NotWritten(_)), "{error:?}");
    assert_eq!(current.contents(), &before);
}

#[test]
fn only_its_own_password_opens_a_backup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let (vault, code) = filled(&dir.path().join("vault"));
    write_backup(&vault, &path).unwrap();
    for text in [PASSWORD, &code.groups().concat(), &code.groups().join("-")] {
        let error = Backup::open(&path, &password(text)).unwrap_err();
        assert_eq!(error, VaultError::WrongSecret);
    }
    open_backup(&path).unwrap();

    // Not even in the place of the Vault.
    drop(vault);
    let as_vault = dir.path().join("vault/vault.cryterm");
    fs::copy(&path, as_vault).unwrap();
    let error =
        Vault::reset_password(&dir.path().join("vault"), &code, &password(PASSWORD)).unwrap_err();
    assert_eq!(error, VaultError::WrongKind);
}

#[test]
fn tells_a_vault_from_a_backup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let vault_dir = dir.path().join("vault");
    let vault_path = vault_dir.join("vault.cryterm");
    let (vault, _) = filled(&vault_dir);
    write_backup(&vault, &path).unwrap();
    drop(vault);

    let error = Backup::open(&vault_path, &password(PASSWORD)).unwrap_err();
    assert_eq!(error, VaultError::WrongKind);

    fs::copy(&path, &vault_path).unwrap();
    assert_eq!(status(&vault_dir), Err(VaultError::WrongKind));
    let error = Vault::unlock(&vault_dir, &password(BACKUP_PASSWORD)).unwrap_err();
    assert_eq!(error, VaultError::WrongKind);
}

#[test]
fn a_backup_never_replaces_a_vault() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vault.cryterm");
    let (vault, _) = filled(dir.path());
    let before = fs::read(&path).unwrap();
    assert_eq!(write_backup(&vault, &path), Err(VaultError::WrongKind));
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn a_backup_that_cannot_be_written_leaves_nothing_behind() {
    let dir = tempfile::tempdir().unwrap();
    let (vault, _) = filled(&dir.path().join("vault"));

    let missing = dir.path().join("missing").join(FILE_NAME);
    let not_found = Err(VaultError::NotWritten(ErrorKind::NotFound));
    assert_eq!(write_backup(&vault, &missing), not_found);

    // This fails only at the very end, because a file cannot replace a folder.
    let target = dir.path().join("target");
    fs::create_dir_all(target.join(FILE_NAME)).unwrap();
    let error = write_backup(&vault, &target.join(FILE_NAME)).unwrap_err();
    assert!(matches!(error, VaultError::NotWritten(_)), "{error:?}");
    assert_eq!(file_names(&target), [FILE_NAME]);
    assert_eq!(file_names(dir.path()), ["target", "vault"]);
}

#[cfg(unix)]
#[test]
fn an_older_backup_survives_a_failure_and_is_replaced_by_a_success() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target");
    let path = target.join(FILE_NAME);
    fs::create_dir(&target).unwrap();
    let (mut vault, _) = filled(&dir.path().join("vault"));
    write_backup(&vault, &path).unwrap();
    let mode = fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let older = fs::read(&path).unwrap();
    vault.change(|contents| contents.hosts.clear()).unwrap();

    fs::set_permissions(&target, fs::Permissions::from_mode(0o500)).unwrap();
    let result = write_backup(&vault, &path);
    fs::set_permissions(&target, fs::Permissions::from_mode(0o700)).unwrap();
    let denied = VaultError::NotWritten(ErrorKind::PermissionDenied);
    assert_eq!(result, Err(denied));
    assert_eq!(fs::read(&path).unwrap(), older);
    assert_eq!(file_names(&target), [FILE_NAME]);

    write_backup(&vault, &path).unwrap();
    assert_eq!(open_backup(&path).unwrap().hosts(), 0);
    assert_eq!(file_names(&target), [FILE_NAME]);
}

#[test]
fn a_backup_that_was_changed_is_not_opened() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let (vault, _) = filled(&dir.path().join("vault"));
    write_backup(&vault, &path).unwrap();
    let bytes = fs::read(&path).unwrap();
    let with = |position: usize, value: u8| {
        let mut changed = bytes.clone();
        changed[position] = value;
        changed
    };
    let last = bytes.len() - 1;
    for (name, changed, expected) in [
        ("version", with(7, 2), VaultError::NewerVersion),
        ("unknown kind", with(9, 3), VaultError::Damaged),
        ("header", with(50, !bytes[50]), VaultError::Damaged),
        ("content", with(last, !bytes[last]), VaultError::Damaged),
        ("cut off", bytes[..last].to_vec(), VaultError::Damaged),
        ("empty", Vec::new(), VaultError::Damaged),
    ] {
        fs::write(&path, changed).unwrap();
        assert_eq!(open_backup(&path).unwrap_err(), expected, "{name}");
    }
    let missing = open_backup(&dir.path().join("missing")).unwrap_err();
    assert_eq!(missing, VaultError::Missing);
}

/// A cost that was accepted would be answered with `WrongSecret`.
#[test]
fn a_backup_with_excessive_cost_is_rejected_before_any_work() {
    use sha2::{Digest, Sha256};
    // Without the envelope of a Recovery Code.
    const HEADER_LENGTH: usize = 166;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let (vault, _) = filled(&dir.path().join("vault"));
    write_backup(&vault, &path).unwrap();
    let mut bytes = fs::read(&path).unwrap();
    bytes[30..34].copy_from_slice(&65_u32.to_le_bytes());
    let checksum = Sha256::digest(&bytes[..HEADER_LENGTH - 32]);
    bytes[HEADER_LENGTH - 32..HEADER_LENGTH].copy_from_slice(&checksum);
    fs::write(&path, bytes).unwrap();
    assert_eq!(open_backup(&path).unwrap_err(), VaultError::Damaged);
}

#[test]
fn creating_from_a_backup_does_not_replace_a_vault() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let vault_path = dir.path().join("vault.cryterm");
    let (vault, _) = filled(dir.path());
    write_backup(&vault, &path).unwrap();
    drop(vault);
    let before = fs::read(&vault_path).unwrap();
    let error = Vault::create_from_backup(
        dir.path(),
        open_backup(&path).unwrap(),
        &password(NEW_PASSWORD),
        KdfCost::MINIMUM,
    )
    .unwrap_err();
    assert_eq!(error, VaultError::NotWritten(ErrorKind::AlreadyExists));
    assert_eq!(fs::read(&vault_path).unwrap(), before);
}

/// A folder with a damaged Vault, and a Backup made before.
struct Broken {
    dir: tempfile::TempDir,
    damaged: Vec<u8>,
}

impl Broken {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (vault, _) = filled(dir.path());
        write_backup(&vault, &dir.path().join(FILE_NAME)).unwrap();
        drop(vault);
        let damaged = b"CRYTERM, but damaged".to_vec();
        fs::write(dir.path().join("vault.cryterm"), &damaged).unwrap();
        Self { dir, damaged }
    }

    fn replace(&self) -> Result<(Vault, RecoveryCode), VaultError> {
        let backup = open_backup(&self.dir.path().join(FILE_NAME)).unwrap();
        let password = password(NEW_PASSWORD);
        Vault::replace_with_backup(self.dir.path(), backup, &password, KdfCost::MINIMUM)
    }

    fn old_file(&self) -> Option<Vec<u8>> {
        fs::read(self.dir.path().join("vault.cryterm.old")).ok()
    }
}

#[test]
fn the_replaced_vault_is_kept_until_the_new_one_was_opened() {
    let broken = Broken::new();
    let dir = broken.dir.path();
    let (vault, _) = broken.replace().unwrap();
    assert_secrets_readable(&vault);
    drop(vault);
    assert_eq!(broken.old_file().as_ref(), Some(&broken.damaged));

    // Neither a wrong password nor a second try costs the old file.
    Vault::unlock(dir, &password(PASSWORD)).unwrap_err();
    drop(broken.replace().unwrap());
    assert_eq!(broken.old_file().as_ref(), Some(&broken.damaged));

    let vault = Vault::unlock(dir, &password(NEW_PASSWORD)).unwrap();
    assert_secrets_readable(&vault);
    assert_eq!(broken.old_file(), None);
}

#[test]
fn a_vault_in_use_is_not_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let (vault, _) = filled(dir.path());
    write_backup(&vault, &path).unwrap();
    let backup = open_backup(&path).unwrap();
    let error = Vault::replace_with_backup(
        dir.path(),
        backup,
        &password(NEW_PASSWORD),
        KdfCost::MINIMUM,
    )
    .unwrap_err();
    assert_eq!(error, VaultError::InUse);
}

/// The app was killed after the old Vault was renamed and before the new one
/// was there.
#[test]
fn a_replacement_cut_short_brings_the_old_vault_back() {
    let dir = tempfile::tempdir().unwrap();
    let (vault, _) = filled(dir.path());
    let id = vault.id();
    drop(vault);
    let path = dir.path().join("vault.cryterm");
    let old = dir.path().join("vault.cryterm.old");
    fs::rename(&path, &old).unwrap();

    assert_eq!(status(dir.path()), Ok(VaultStatus::Present(id)));
    let new_password = password(NEW_PASSWORD);
    let error = Vault::create(dir.path(), &new_password, KdfCost::MINIMUM).unwrap_err();
    assert_eq!(error, VaultError::NotWritten(ErrorKind::AlreadyExists));
    assert_secrets_readable(&Vault::unlock(dir.path(), &password(PASSWORD)).unwrap());
    assert!(!old.exists());
}

#[cfg(unix)]
#[test]
fn a_replacement_that_cannot_be_written_does_not_happen() {
    use std::os::unix::fs::PermissionsExt;
    let broken = Broken::new();
    let dir = broken.dir.path();
    let set_mode = |mode| fs::set_permissions(dir, fs::Permissions::from_mode(mode)).unwrap();
    let names = file_names(dir);

    set_mode(0o500);
    let error = broken.replace().unwrap_err();
    set_mode(0o700);
    let denied = VaultError::NotWritten(ErrorKind::PermissionDenied);
    assert_eq!(error, denied);
    assert_eq!(fs::read(dir.join("vault.cryterm")).unwrap(), broken.damaged);
    assert_eq!(file_names(dir), names);
}
