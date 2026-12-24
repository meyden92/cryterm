//! The folder of the Vault: the file itself, the lock file, and what is kept
//! there while the Vault is replaced.

use std::{
    fs::{self, DirBuilder, File, TryLockError},
    io,
    path::{Path, PathBuf},
};

use tempfile::NamedTempFile;

use crate::{
    contents::Contents,
    file::{
        Header, Kind, TEMPORARY_RANDOM_LENGTH, TEMPORARY_SUFFIX, VaultFile, encode, not_read,
        sync_folder, write_temporary,
    },
    secret::VaultKey,
    vault::{VaultError, not_written},
};

const FILE_NAME: &str = "vault.cryterm";
const LOCK_FILE_NAME: &str = "vault.cryterm.lock";
/// At the beginning of the name of every other file that is kept in the folder.
const PREFIX: &str = "vault.cryterm.";
/// Which tabs are open.
pub const OPEN_TABS: &str = "vault.cryterm.tabs";
/// At the beginning of the name of the history of a terminal.
pub const HISTORY_PREFIX: &str = "vault.cryterm.terminal-";
/// At the end of the name of a Vault that was replaced with a Backup, after a
/// number that is higher the later it was replaced.
const OLD_SUFFIX: &str = ".old";

/// Creates the folder if it is missing. Only the user can enter it then.
pub fn create(dir: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)?;
    log_unsynced(dir.parent().map_or(Ok(()), sync_folder));
    Ok(())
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
            // No reason to keep the user out of the Vault. The next one tries
            // again.
            if let Err(error) = remove_leftovers(dir) {
                tracing::warn!(reason = %error.kind(), "a temporary file of the vault could not be removed");
            }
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
fn remove_leftovers(dir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name().to_str().is_some_and(is_temporary) {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

fn is_temporary(name: &str) -> bool {
    name.strip_prefix(PREFIX)
        .and_then(|rest| rest.strip_suffix(TEMPORARY_SUFFIX))
        .is_some_and(|random| {
            random.len() == TEMPORARY_RANDOM_LENGTH
                && random.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
}

pub fn exists(dir: &Path) -> io::Result<bool> {
    dir.join(FILE_NAME).try_exists()
}

/// Whether this is the Vault or the name of a file that is kept beside it. The
/// case does not matter, because it does not for most file systems.
pub fn owns(dir: &Path, path: &Path) -> bool {
    let Some((parent, name)) = path.parent().zip(path.file_name()) else {
        return false;
    };
    let name = name.to_string_lossy().to_ascii_lowercase();
    (name == FILE_NAME || name.starts_with(PREFIX))
        && fs::canonicalize(parent)
            .is_ok_and(|parent| fs::canonicalize(dir).is_ok_and(|dir| dir == parent))
}

/// Every Vault that was replaced since one was last opened, the newest last.
fn old_vaults(dir: &Path) -> io::Result<Vec<(u32, PathBuf)>> {
    let mut old = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let number = entry.file_name().to_str().and_then(|name| {
            let number = name.strip_prefix(PREFIX)?.strip_suffix(OLD_SUFFIX)?;
            number.parse().ok()
        });
        old.extend(number.map(|number| (number, entry.path())));
    }
    old.sort();
    Ok(old)
}

/// Renames the Vault, so that a new one can take its place.
fn set_aside(dir: &Path) -> io::Result<()> {
    if exists(dir)? {
        let number = old_vaults(dir)?.last().map_or(1, |(number, _)| number + 1);
        let old = format!("{PREFIX}{number}{OLD_SUFFIX}");
        fs::rename(dir.join(FILE_NAME), dir.join(old))?;
        log_unsynced(sync_folder(dir));
    }
    Ok(())
}

/// Undoes the last [`set_aside`] if no new Vault took the place. Needs the lock.
fn put_back(dir: &Path) -> io::Result<()> {
    if !exists(dir)?
        && let Some((_, newest)) = old_vaults(dir)?.pop()
    {
        fs::rename(newest, dir.join(FILE_NAME))?;
    }
    Ok(())
}

/// Deletes every Vault that was replaced, now that the new one has been opened.
/// Needs the lock.
pub fn remove_old(dir: &Path) {
    // No reason to keep the user out of the Vault. The next time tries again.
    if let Err(error) = delete_old(dir) {
        tracing::warn!(reason = %error.kind(), "a replaced vault could not be removed");
    }
}

fn delete_old(dir: &Path) -> io::Result<()> {
    for (_, path) in old_vaults(dir)? {
        fs::remove_file(path)?;
    }
    Ok(())
}

/// Deletes which tabs are open and everything that was written in their terminals.
pub fn delete_open_tabs(dir: &Path) -> io::Result<()> {
    remove_if_there(&dir.join(OPEN_TABS))?;
    delete_histories(dir, |_| true)
}

/// Deletes the history of every terminal whose file has such a name.
pub fn delete_histories(dir: &Path, is_gone: impl Fn(&str) -> bool) -> io::Result<()> {
    for name in histories(dir)?.iter().filter(|name| is_gone(name)) {
        fs::remove_file(dir.join(name))?;
    }
    Ok(())
}

/// The names of the files with the history of a terminal.
pub fn histories(dir: &Path) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir)? {
        let name = entry?.file_name().into_string();
        names.extend(name.ok().filter(|name| name.starts_with(HISTORY_PREFIX)));
    }
    Ok(names)
}

/// Deletes the Vault, the open tabs and every other file that may hold a Vault. If one of them
/// cannot be deleted, the Vault stays as well. Needs the lock.
pub fn delete(dir: &Path) -> io::Result<()> {
    // Again, because the lock only logs a failure.
    remove_leftovers(dir)?;
    // Before the Vault: alone, one of them would become the Vault again.
    delete_old(dir)?;
    delete_open_tabs(dir)?;
    remove_if_there(&dir.join(FILE_NAME))?;
    log_unsynced(sync_folder(dir));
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
        // If a crash kept a new one from taking its place, the newest old one
        // is the Vault. The next lock puts it back.
        Err(VaultError::Missing) => {
            let old = old_vaults(dir).map_err(not_read)?.pop();
            let (_, newest) = old.ok_or(VaultError::Missing)?;
            VaultFile::read(&newest, Kind::Vault)
        }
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
    write_file(dir, FILE_NAME, &encode(header, key, contents)?)
}

/// The same for any file in the folder.
pub fn write_file(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), VaultError> {
    let file = write_temporary_file(dir, bytes)?;
    put_in_place(dir, file, name).map_err(not_written)
}

/// Like [`write`], but keeps every replaced Vault until [`remove_old`]. A crash
/// in between is no loss: then the one just replaced is the Vault again.
pub fn replace(
    dir: &Path,
    header: &Header,
    key: &VaultKey,
    contents: &Contents,
) -> Result<(), VaultError> {
    let file = write_temporary_file(dir, &encode(header, key, contents)?)?;
    set_aside(dir).map_err(not_written)?;
    put_in_place(dir, file, FILE_NAME).map_err(|error| {
        // If this fails as well, the next lock tries again.
        if let Err(error) = put_back(dir) {
            tracing::warn!(reason = %error.kind(), "the old vault could not be put back");
        }
        not_written(error)
    })
}

fn write_temporary_file(dir: &Path, bytes: &[u8]) -> Result<NamedTempFile, VaultError> {
    let file = write_temporary(dir, PREFIX, bytes).map_err(not_written)?;
    file.as_file().sync_all().map_err(not_written)?;
    Ok(file)
}

fn put_in_place(dir: &Path, file: NamedTempFile, name: &str) -> io::Result<()> {
    file.persist(dir.join(name))?;
    log_unsynced(sync_folder(dir));
    Ok(())
}

/// The new file is in place already: at worst, a power cut brings the old one
/// back, complete.
fn log_unsynced(result: io::Result<()>) {
    if let Err(error) = result {
        tracing::warn!(reason = %error.kind(), "the folder of the vault could not be synced");
    }
}
