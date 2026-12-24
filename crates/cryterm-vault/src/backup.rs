use std::{
    io,
    path::{Path, PathBuf},
    time::SystemTime,
};

use cryterm_sync_protocol::VaultId;
use serde::{Deserialize, Serialize};
use tempfile::TempPath;

use crate::{
    contents::{Contents, Host, Identity, KnownHost, PortForward, Snippet, SshKey, Workspace},
    crypto::KdfCost,
    file::{self, Header, Kind, VaultFile},
    folder, hide_in_debug,
    history::{Change, Conflict},
    secret::{Password, VaultKey},
    terminal::{Shortcuts, TerminalSettings},
    vault::{VaultError, not_written},
};

const TEMPORARY_PREFIX: &str = "cryterm-backup.";

/// A Backup that has been opened.
pub struct Backup {
    /// Everything in `contents` is sealed with it.
    key: VaultKey,
    contents: BackupContents,
}

/// What a Backup keeps: the contents of the Vault, the Trash included, but not
/// the settings and nothing about devices and sync.
///
/// Like those of [`Contents`], the names of the fields are part of the file
/// format, and any new one needs a new format version. The fields with a
/// default came with version 2, or with version 3 where it says so.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BackupContents {
    created_at: SystemTime,
    hosts: Vec<Host>,
    identities: Vec<Identity>,
    keys: Vec<SshKey>,
    /// Since version 3.
    #[serde(default)]
    workspaces: Vec<Workspace>,
    /// Since version 3.
    #[serde(default)]
    port_forwards: Vec<PortForward>,
    /// Since version 3.
    #[serde(default)]
    snippets: Vec<Snippet>,
    known_hosts: Vec<KnownHost>,
    /// Since version 3. An older Backup leaves what applies.
    #[serde(default)]
    risky_patterns: Option<Vec<String>>,
    /// Since version 3. An older Backup leaves what applies.
    #[serde(default)]
    terminal: Option<TerminalSettings>,
    /// Since version 3. An older Backup leaves what applies.
    #[serde(default)]
    shortcuts: Option<Shortcuts>,
    #[serde(default)]
    conflicts: Vec<Conflict>,
    #[serde(default)]
    history: Vec<Change>,
}

impl Backup {
    pub fn open(path: &Path, password: &Password) -> Result<Self, VaultError> {
        Self::decrypt(VaultFile::read(path, Kind::Backup)?, password)
    }

    fn decrypt(file: VaultFile, password: &Password) -> Result<Self, VaultError> {
        let key = file
            .header
            .open_with_password(password)?
            .ok_or(VaultError::WrongSecret)?;
        // The key is right, so the content is wrong.
        let contents = file.decrypt(&key).ok_or(VaultError::Damaged)??;
        Ok(Self { key, contents })
    }

    pub fn created_at(&self) -> SystemTime {
        self.contents.created_at
    }

    /// How many Hosts it has, without the Trash.
    pub fn hosts(&self) -> usize {
        let hosts = self.contents.hosts.iter();
        hosts.filter(|host| host.deleted_at.is_none()).count()
    }

    /// How many SSH keys it has, without the Trash.
    pub fn keys(&self) -> usize {
        let keys = self.contents.keys.iter();
        keys.filter(|key| key.deleted_at.is_none()).count()
    }

    /// The contents for a Vault with this key. What a Backup does not keep comes
    /// from `rest`.
    pub(crate) fn into_contents(
        self,
        key: &VaultKey,
        rest: Contents,
    ) -> Result<Contents, VaultError> {
        let mut contents = Contents {
            hosts: self.contents.hosts,
            identities: self.contents.identities,
            keys: self.contents.keys,
            workspaces: self.contents.workspaces,
            port_forwards: self.contents.port_forwards,
            snippets: self.contents.snippets,
            known_hosts: self.contents.known_hosts,
            risky_patterns: self.contents.risky_patterns.unwrap_or(rest.risky_patterns),
            terminal: self.contents.terminal.unwrap_or(rest.terminal),
            shortcuts: self.contents.shortcuts.unwrap_or(rest.shortcuts),
            conflicts: self.contents.conflicts,
            history: self.contents.history,
            ..Contents::empty()
        };
        contents.reseal(&self.key, key)?;
        Ok(Contents {
            settings: rest.settings,
            devices: rest.devices,
            recovery: rest.recovery,
            sync: rest.sync,
            unconfirmed_recovery_code: rest.unconfirmed_recovery_code,
            last_key_number: rest.last_key_number,
            ..contents
        })
    }
}

hide_in_debug!(Backup);

/// A finished Backup that only has to be written. It is encrypted, and what is
/// needed to open it or the Vault is not in it.
pub struct PreparedBackup {
    bytes: Vec<u8>,
    /// The folder of the Vault, whose files it never replaces.
    vault_dir: PathBuf,
}

impl PreparedBackup {
    /// Encrypts the contents of a Vault, which are sealed with `vault_key`, and
    /// opens the result again to compare everything in it.
    pub(crate) fn new(
        vault_dir: &Path,
        vault_id: VaultId,
        contents: &Contents,
        vault_key: &VaultKey,
        password: &Password,
        cost: KdfCost,
    ) -> Result<Self, VaultError> {
        let key = VaultKey::random();
        // What was synced is not in the Backup.
        let mut original = contents.clone();
        original.sync = None;
        let mut resealed = original.clone();
        resealed.reseal(vault_key, &key)?;
        // Without `..`, so that no new field is forgotten here.
        let Contents {
            hosts,
            identities,
            keys,
            workspaces,
            port_forwards,
            snippets,
            known_hosts,
            risky_patterns,
            terminal,
            shortcuts,
            settings: _,
            devices: _,
            conflicts,
            history,
            recovery: _,
            sync: _,
            unconfirmed_recovery_code: _,
            last_key_number: _,
        } = resealed;
        let written = BackupContents {
            created_at: SystemTime::now(),
            hosts,
            identities,
            keys,
            workspaces,
            port_forwards,
            snippets,
            known_hosts,
            risky_patterns: Some(risky_patterns),
            terminal: Some(terminal),
            shortcuts: Some(shortcuts),
            conflicts,
            history,
        };
        let header = Header::for_backup(vault_id, cost, &key, password).map_err(not_written)?;
        let bytes = file::encode(&header, &key, &written)?;
        check(&bytes, password, &written, original, vault_key)?;
        Ok(Self {
            bytes,
            vault_dir: vault_dir.to_owned(),
        })
    }

    /// Writes the file and reads it again. It gets its name only if it is the one
    /// that was checked.
    ///
    /// Replaces an older Backup or an unrelated file. A Vault and the names of the
    /// files in the folder of the Vault are refused with `WrongKind`, and any file
    /// of a newer version with `NewerVersion`.
    ///
    /// If this fails, `path` is as it was, and nothing else is left behind.
    /// Only if the very last step fails, telling the drive to keep the new name,
    /// the new Backup may already be there.
    pub fn write(&self, path: &Path) -> Result<(), VaultError> {
        if folder::owns(&self.vault_dir, path) {
            return Err(VaultError::WrongKind);
        }
        file::check_replaceable_by_backup(path)?;
        // A path without a folder is `/`, which no file can replace.
        let dir = path.parent().unwrap_or(path);
        let file =
            file::write_temporary(dir, TEMPORARY_PREFIX, &self.bytes).map_err(not_written)?;
        synced(file.as_file().sync_all())?;
        CheckedFile::new(file.into_temp_path(), &self.bytes)?.persist(path)?;
        synced(file::sync_folder(dir))
    }
}

hide_in_debug!(PreparedBackup);

/// Not every file system can sync, above all on network drives. Any other
/// failure can mean that the drive is gone.
fn synced(result: io::Result<()>) -> Result<(), VaultError> {
    match result {
        Err(error) if cannot_sync(&error) => {
            tracing::warn!("the drive of the backup does not support syncing");
            Ok(())
        }
        result => result.map_err(not_written),
    }
}

fn cannot_sync(error: &io::Error) -> bool {
    // ENOTTY and ENOTSUP on macOS, for which there is no `ErrorKind`.
    let is_unnamed = cfg!(target_os = "macos") && matches!(error.raw_os_error(), Some(25 | 45));
    let kinds = [io::ErrorKind::Unsupported, io::ErrorKind::InvalidInput];
    is_unnamed || kinds.contains(&error.kind())
}

/// A closed file that was read again and has the bytes it should. Only such a
/// file gets its final name. It is deleted if it never does.
struct CheckedFile(TempPath);

impl CheckedFile {
    fn new(file: TempPath, expected: &[u8]) -> Result<Self, VaultError> {
        if file::read_bytes(&file).map_err(not_written)? != expected {
            return Err(not_written(io::ErrorKind::InvalidData.into()));
        }
        Ok(Self(file))
    }

    fn persist(self, path: &Path) -> Result<(), VaultError> {
        self.0
            .persist(path)
            .map_err(|error| not_written(error.error))
    }
}

/// Whether these bytes open with the password and hold everything of the Vault.
fn check(
    bytes: &[u8],
    password: &Password,
    written: &BackupContents,
    original: Contents,
    vault_key: &VaultKey,
) -> Result<(), VaultError> {
    let is_complete = VaultFile::parse(bytes, Kind::Backup)
        .and_then(|file| Backup::decrypt(file, password))
        .is_ok_and(|read| is_backup_of(read, written, original, vault_key));
    match is_complete {
        true => Ok(()),
        false => Err(not_written(io::ErrorKind::InvalidData.into())),
    }
}

/// Whether what was read is what was written, and every secret in it is the
/// one in the Vault.
fn is_backup_of(
    read: Backup,
    written: &BackupContents,
    mut original: Contents,
    vault_key: &VaultKey,
) -> bool {
    if read.contents != *written {
        return false;
    }
    let Ok(mut restored) = read.into_contents(vault_key, Contents::empty()) else {
        return false;
    };
    original
        .sealed_secrets_mut()
        .zip(restored.sealed_secrets_mut())
        .all(|(original, restored)| {
            match (original.unseal(vault_key), restored.unseal(vault_key)) {
                (Some(original), Some(restored)) => original.as_str() == restored.as_str(),
                _ => false,
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{contents::KeyId, crypto::SealedSecret, secret::SecretText};

    fn key_with(secret: &str, vault_key: &VaultKey) -> SshKey {
        SshKey {
            id: KeyId::random(),
            name: String::new(),
            algorithm: String::new(),
            fingerprint: String::new(),
            public_key: String::new(),
            private_key: SealedSecret::seal(vault_key, &SecretText::new(secret.to_owned())),
            created_at: SystemTime::UNIX_EPOCH,
            last_used: None,
            deleted_at: None,
        }
    }

    /// Checks the bytes of a Backup, after `change` has made them, what should be
    /// in them, or the Vault something else.
    fn passes(
        change: impl FnOnce(&mut Vec<u8>, &mut BackupContents, &mut Contents, &VaultKey),
    ) -> bool {
        let password = Password::new("password of the backup").unwrap();
        let (vault_key, key) = (VaultKey::random(), VaultKey::random());
        let mut original = Contents::empty();
        original.keys = vec![key_with("invented private key", &vault_key)];
        let mut resealed = original.clone();
        resealed.reseal(&vault_key, &key).unwrap();
        let mut written = BackupContents {
            created_at: SystemTime::now(),
            hosts: Vec::new(),
            identities: Vec::new(),
            keys: resealed.keys,
            workspaces: Vec::new(),
            port_forwards: Vec::new(),
            snippets: Vec::new(),
            known_hosts: Vec::new(),
            risky_patterns: None,
            terminal: None,
            shortcuts: None,
            conflicts: Vec::new(),
            history: Vec::new(),
        };
        let header =
            Header::for_backup(VaultId([7; 16]), KdfCost::MINIMUM, &key, &password).unwrap();
        let mut bytes = file::encode(&header, &key, &written).unwrap();
        change(&mut bytes, &mut written, &mut original, &vault_key);
        match check(&bytes, &password, &written, original, &vault_key) {
            Ok(()) => true,
            Err(error) => {
                assert_eq!(error, VaultError::NotWritten(io::ErrorKind::InvalidData));
                false
            }
        }
    }

    #[test]
    fn only_a_backup_with_everything_from_the_vault_passes_the_check() {
        assert!(passes(|_, _, _, _| ()));
        assert!(!passes(|bytes, _, _, _| *bytes.last_mut().unwrap() ^= 1));
        assert!(!passes(|bytes, _, _, _| bytes.truncate(1000)));
        assert!(!passes(|_, written, _, _| written.keys.clear()));
        assert!(!passes(|_, _, original, vault_key| {
            original.keys = vec![key_with("another private key", vault_key)];
        }));
    }

    #[test]
    fn only_a_file_with_the_same_bytes_gets_its_name() {
        let dir = tempfile::tempdir().unwrap();
        let expected = b"the bytes of the backup";
        for (written, passes) in [
            (&expected[..], true),
            (b"the bytes of the backuq", false),
            (b"the bytes", false),
            (b"the bytes of the backup and more", false),
        ] {
            let file = file::write_temporary(dir.path(), TEMPORARY_PREFIX, written).unwrap();
            let file = file.into_temp_path();
            let path = file.to_path_buf();
            let result = CheckedFile::new(file, expected);
            assert_eq!(result.is_ok(), passes);
            assert_eq!(path.exists(), passes, "a refused file is deleted");
        }
    }
}
