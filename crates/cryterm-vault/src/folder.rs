//! The folder of the Vault: the file itself, the lock file, and what is kept
//! there while the Vault is replaced.

use std::{
    fs::{self, DirBuilder, File, TryLockError},
    io,
    path::Path,
};

use tempfile::NamedTempFile;

use crate::{
    contents::Contents,
    file::{
        Header, Kind, TEMPORARY_RANDOM_LENGTH, TEMPORARY_SUFFIX, VaultFile, encode, sync_folder,
        write_temporary,
    },
    secret::VaultKey,
    vault::{VaultError, not_written},
};

const FILE_NAME: &str = "vault.cryterm";
const LOCK_FILE_NAME: &str = "vault.cryterm.lock";
/// The Vault that was replaced with a Backup, until the new one was opened.
const OLD_FILE_NAME: &str = "vault.cryterm.old";
/// Before the random part in the name of a temporary file.
const TEMPORARY_PREFIX: &str = "vault.cryterm.";

/// Creates the folder if it is missing. Only the user can enter it then.
pub fn create(dir: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

/// Keeps every other CryTerm from opening the Vault for as long as the result
/// lives.
///
/// The Vault file itself cannot be locked, because every change replaces it.
/// The lock file stays when the lock ends: deleting it could take it away from
/// somebody who has just locked it.
pub fn lock(dir: &Path) -> Result<File, VaultError> {
    let mut options = File::options();
    options.create(true).truncate(false).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options
        .open(dir.join(LOCK_FILE_NAME))
        .map_err(|error| match error.kind() {
            // The folder is missing.
            io::ErrorKind::NotFound => VaultError::Missing,
            kind => VaultError::NotWritten(kind),
        })?;
    match file.try_lock() {
        Ok(()) => {
            remove_leftovers(dir);
            put_back(dir).map_err(not_written)?;
            Ok(file)
        }
        Err(TryLockError::WouldBlock) => Err(VaultError::InUse),
        Err(TryLockError::Error(error)) => Err(VaultError::NotWritten(error.kind())),
    }
}

/// Removes the temporary files that a crash while writing left behind, because
/// an old password may still open them. Needs the lock, without which another
/// CryTerm could be writing one.
fn remove_leftovers(dir: &Path) {
    let remove = || -> io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if entry.file_name().to_str().is_some_and(is_temporary) {
                fs::remove_file(entry.path())?;
            }
        }
        Ok(())
    };
    // No reason to keep the user out of the Vault. The next one tries again.
    if let Err(error) = remove() {
        tracing::warn!(reason = %error.kind(), "a temporary file of the vault could not be removed");
    }
}

fn is_temporary(name: &str) -> bool {
    name.strip_prefix(TEMPORARY_PREFIX)
        .and_then(|rest| rest.strip_suffix(TEMPORARY_SUFFIX))
        .is_some_and(|random| {
            random.len() == TEMPORARY_RANDOM_LENGTH
                && random.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
}

pub fn exists(dir: &Path) -> io::Result<bool> {
    dir.join(FILE_NAME).try_exists()
}

/// Renames the Vault, so that a new one can take its place. One that is still
/// there from before stays instead, because the Vault that replaced it has
/// never been opened.
fn set_aside(dir: &Path) -> io::Result<()> {
    let old = dir.join(OLD_FILE_NAME);
    if exists(dir)? && !old.try_exists()? {
        fs::rename(dir.join(FILE_NAME), old)?;
        sync_folder(dir);
    }
    Ok(())
}

/// Undoes [`set_aside`] if no new Vault took the place. Needs the lock.
fn put_back(dir: &Path) -> io::Result<()> {
    let old = dir.join(OLD_FILE_NAME);
    if !exists(dir)? && old.try_exists()? {
        fs::rename(old, dir.join(FILE_NAME))?;
    }
    Ok(())
}

/// Deletes the Vault that was replaced, now that the new one has been opened.
/// Needs the lock.
pub fn remove_old(dir: &Path) {
    // No reason to keep the user out of the Vault. The next time tries again.
    if let Err(error) = remove_if_there(&dir.join(OLD_FILE_NAME)) {
        tracing::warn!(reason = %error.kind(), "the replaced vault could not be removed");
    }
}

/// Deletes the Vault, also one that was replaced. Needs the lock.
pub fn delete(dir: &Path) -> io::Result<()> {
    // The replaced one first: alone, it would become the Vault again.
    remove_if_there(&dir.join(OLD_FILE_NAME))?;
    remove_if_there(&dir.join(FILE_NAME))?;
    sync_folder(dir);
    Ok(())
}

fn remove_if_there(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Reads the Vault in this folder.
pub fn read(dir: &Path) -> Result<VaultFile, VaultError> {
    match VaultFile::read(&dir.join(FILE_NAME), Kind::Vault) {
        // If a crash kept a new one from taking its place, the old one is the
        // Vault. The next lock puts it back.
        Err(VaultError::Missing) => VaultFile::read(&dir.join(OLD_FILE_NAME), Kind::Vault),
        result => result,
    }
}

/// Writes the Vault, replacing the file as a whole. If this fails, the old one
/// is still there. The caller holds the lock.
pub fn write(
    dir: &Path,
    header: &Header,
    key: &VaultKey,
    contents: &Contents,
) -> Result<(), VaultError> {
    let file = write_temporary_vault(dir, header, key, contents)?;
    put_in_place(dir, file).map_err(not_written)
}

/// Like [`write`], but keeps the replaced Vault until [`remove_old`]. A crash
/// in between is no loss: then the old one is the Vault again.
pub fn replace(
    dir: &Path,
    header: &Header,
    key: &VaultKey,
    contents: &Contents,
) -> Result<(), VaultError> {
    let file = write_temporary_vault(dir, header, key, contents)?;
    set_aside(dir).map_err(not_written)?;
    put_in_place(dir, file).map_err(|error| {
        // If this fails as well, the next lock tries again.
        if let Err(error) = put_back(dir) {
            tracing::warn!(reason = %error.kind(), "the old vault could not be put back");
        }
        not_written(error)
    })
}

fn write_temporary_vault(
    dir: &Path,
    header: &Header,
    key: &VaultKey,
    contents: &Contents,
) -> Result<NamedTempFile, VaultError> {
    let bytes = encode(header, key, contents)?;
    let file = write_temporary(dir, TEMPORARY_PREFIX, &bytes).map_err(not_written)?;
    file.as_file().sync_all().map_err(not_written)?;
    Ok(file)
}

fn put_in_place(dir: &Path, file: NamedTempFile) -> io::Result<()> {
    file.persist(dir.join(FILE_NAME))?;
    sync_folder(dir);
    Ok(())
}
