//! Changing what is in a Vault, and who else may do so at the same time.

mod support;

use std::{fs, io::ErrorKind, path::Path};

use cryterm_vault::{KdfCost, RecoveryCode, Vault, VaultError, VaultStatus, delete, status};
use support::{PASSWORD, contents, create, join_sync, password};

/// Keeps the Vault from being replaced until it is dropped.
#[cfg(unix)]
struct Unwritable<'a>(&'a Path);

#[cfg(unix)]
impl<'a> Unwritable<'a> {
    fn new(dir: &'a Path) -> Self {
        let unwritable = Self(dir);
        unwritable.set_mode(0o500);
        unwritable
    }

    fn set_mode(&self, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(self.0, fs::Permissions::from_mode(mode)).unwrap();
    }
}

#[cfg(unix)]
impl Drop for Unwritable<'_> {
    fn drop(&mut self) {
        self.set_mode(0o700);
    }
}

/// Windows ignores that a folder is read-only. There, a file cannot be
/// replaced while a program has it open and does not share it for that.
#[cfg(windows)]
struct Unwritable {
    _open: fs::File,
}

#[cfg(windows)]
impl Unwritable {
    fn new(dir: &Path) -> Self {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        let mut options = fs::File::options();
        options.read(true).share_mode(FILE_SHARE_READ);
        Self {
            _open: options.open(dir.join("vault.cryterm")).unwrap(),
        }
    }
}

#[test]
fn a_change_that_cannot_be_written_does_not_happen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vault.cryterm");
    let (mut vault, _) = create(dir.path());
    let filled = contents(&vault);
    vault.change(|contents| *contents = filled).unwrap();
    let before = vault.contents().clone();
    let file = fs::read(&path).unwrap();

    let unwritable = Unwritable::new(dir.path());
    let error = vault.change(|contents| contents.hosts.clear()).unwrap_err();
    assert!(matches!(error, VaultError::NotWritten(_)), "{error:?}");
    let error = vault
        .change_password(&password("another password"))
        .unwrap_err();
    assert!(matches!(error, VaultError::NotWritten(_)), "{error:?}");
    let error = vault
        .enable_sync(join_sync("computer"), &RecoveryCode::random())
        .unwrap_err();
    assert!(matches!(error, VaultError::NotWritten(_)), "{error:?}");
    assert_eq!(vault.contents(), &before);
    assert_eq!(fs::read(&path).unwrap(), file);
    drop(unwritable);

    // It stays usable, and still belongs to the old password.
    vault.change(|contents| contents.keys.clear()).unwrap();
    drop(vault);
    let vault = Vault::unlock(dir.path(), &password(PASSWORD)).unwrap();
    assert_eq!(vault.contents().hosts, before.hosts);
    assert!(vault.contents().keys.is_empty());
}

/// A file above the limit for reading would never open again.
#[test]
fn contents_that_are_too_large_are_not_written() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vault.cryterm");
    let (mut vault, _) = create(dir.path());
    let filled = contents(&vault);
    vault.change(|contents| *contents = filled).unwrap();
    let (before, file) = (vault.contents().clone(), fs::read(&path).unwrap());
    let error = vault
        .change(|contents| contents.hosts[0].notes = "x".repeat(64 * 1024 * 1024))
        .unwrap_err();
    assert_eq!(error, VaultError::NotWritten(ErrorKind::FileTooLarge));
    assert_eq!(vault.contents(), &before);
    assert_eq!(fs::read(&path).unwrap(), file);
}

#[test]
fn what_a_crash_left_behind_is_removed() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name| dir.path().join(name);
    drop(create(dir.path()));
    let leftover = "vault.cryterm.a1B2c3D4e5F6.tmp";
    let others = [
        "vault.cryterm.backup.tmp",
        "vault.cryterm.a1B2c3D4e5F6",
        "vault.cryterm.a1B2c3D4e5-6.tmp",
        "vault.cryterm.a1B2c3D4e5F6g7.tmp",
        "other.cryterm.a1B2c3D4e5F6.tmp",
        "my vault.cryterm.a1B2c3D4e5F6.tmp",
    ];
    for name in others.into_iter().chain([leftover]) {
        fs::write(path(name), "left behind").unwrap();
    }

    let vault = Vault::unlock(dir.path(), &password(PASSWORD)).unwrap();
    assert!(!path(leftover).exists());
    for name in others {
        assert!(path(name).exists(), "{name}");
    }

    // Whoever does not hold the lock could take the file from somebody who
    // is writing it.
    fs::write(path(leftover), "being written").unwrap();
    Vault::unlock(dir.path(), &password(PASSWORD)).unwrap_err();
    assert!(path(leftover).exists());
    drop(vault);
}

#[test]
fn a_change_gives_back_the_result_of_its_function() {
    let dir = tempfile::tempdir().unwrap();
    let (mut vault, _) = create(dir.path());
    assert_eq!(vault.change(|contents| contents.hosts.len()), Ok(0));
}

#[test]
fn only_one_can_have_the_vault_open() {
    let dir = tempfile::tempdir().unwrap();
    let (vault, recovery_code) = create(dir.path());
    let password = password(PASSWORD);
    let in_use = VaultError::InUse;
    assert_eq!(Vault::unlock(dir.path(), &password).unwrap_err(), in_use);
    assert_eq!(
        Vault::unlock_with_key(dir.path(), vault.key()).unwrap_err(),
        in_use
    );
    assert_eq!(
        Vault::reset_password(dir.path(), &recovery_code, &password).unwrap_err(),
        in_use
    );
    assert_eq!(
        Vault::create(dir.path(), &password, KdfCost::MINIMUM).unwrap_err(),
        in_use
    );
    drop(vault);

    let vault = Vault::unlock(dir.path(), &password).unwrap();
    assert_eq!(Vault::unlock(dir.path(), &password).unwrap_err(), in_use);
    drop(vault);
    Vault::unlock(dir.path(), &password).unwrap();
}

#[test]
fn creating_does_not_replace_a_vault() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vault.cryterm");
    drop(create(dir.path()));
    let before = fs::read(&path).unwrap();
    let error = Vault::create(dir.path(), &password(PASSWORD), KdfCost::MINIMUM).unwrap_err();
    assert_eq!(error, VaultError::NotWritten(ErrorKind::AlreadyExists));
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn deleting_leaves_nothing_of_the_vault() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name| dir.path().join(name);
    let (vault, _) = create(dir.path());
    assert_eq!(delete(dir.path()), Err(VaultError::InUse));
    drop(vault);

    // It does not have to be readable.
    fs::write(path("vault.cryterm"), "damaged").unwrap();
    fs::write(path("vault.cryterm.1.old"), "replaced").unwrap();
    fs::write(path("vault.cryterm.a1B2c3D4e5F6.tmp"), "left behind").unwrap();
    fs::write(path("other"), "not ours").unwrap();
    delete(dir.path()).unwrap();
    assert_eq!(status(dir.path()), Ok(VaultStatus::Missing));
    let mut names: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    names.sort();
    assert_eq!(names, ["other", "vault.cryterm.lock"]);

    delete(dir.path()).unwrap();
    create(dir.path());
}

/// Each of these files can be a whole Vault that an old password opens.
#[test]
fn deleting_fails_if_something_of_the_vault_stays() {
    for name in ["vault.cryterm.a1B2c3D4e5F6.tmp", "vault.cryterm.1.old"] {
        let dir = tempfile::tempdir().unwrap();
        drop(create(dir.path()));
        // A folder cannot be deleted like a file.
        let undeletable = dir.path().join(name);
        fs::create_dir(&undeletable).unwrap();
        let error = delete(dir.path()).unwrap_err();
        assert!(matches!(error, VaultError::NotWritten(_)), "{error:?}");

        // The user can try again.
        assert!(matches!(
            status(dir.path()),
            Ok(VaultStatus::Present { .. })
        ));
        fs::remove_dir(&undeletable).unwrap();
        delete(dir.path()).unwrap();
        assert_eq!(status(dir.path()), Ok(VaultStatus::Missing));
    }
}

#[cfg(unix)]
#[test]
fn only_the_user_can_reach_the_files() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let existing = tempfile::tempdir().unwrap();
    fs::set_permissions(existing.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let dir = existing.path().join("new");
    let path = dir.join("vault.cryterm");

    let (mut vault, _) = create(&dir);
    assert_eq!(mode(&dir), 0o700);
    assert_eq!(mode(&dir.join("vault.cryterm.lock")), 0o600);
    assert_eq!(mode(&path), 0o600);
    vault.change(|_| ()).unwrap();
    assert_eq!(mode(&path), 0o600);

    drop(create(existing.path()));
    assert_eq!(mode(existing.path()), 0o755, "it was there before");
}
