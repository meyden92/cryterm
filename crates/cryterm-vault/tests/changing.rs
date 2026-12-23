//! Changing what is in a Vault, and who else may do so at the same time.

mod support;

use std::{fs, path::Path};

use cryterm_vault::{KdfCost, Vault, VaultError};
use support::{PASSWORD, contents, create, password};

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
    assert_eq!(
        error,
        VaultError::NotWritten(std::io::ErrorKind::AlreadyExists)
    );
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn only_the_user_can_read_the_file() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let mode = || {
        let metadata = fs::metadata(dir.path().join("vault.cryterm")).unwrap();
        metadata.permissions().mode() & 0o777
    };
    let (mut vault, _) = create(dir.path());
    assert_eq!(mode(), 0o600);
    vault.change(|_| ()).unwrap();
    assert_eq!(mode(), 0o600);
}
