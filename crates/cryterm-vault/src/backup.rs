use std::{io, path::Path, time::SystemTime};

use serde::{Deserialize, Serialize};
use tempfile::TempPath;

use crate::{
    contents::{Contents, Host, Identity, KnownHost, Settings, SshKey},
    crypto::KdfCost,
    file::{self, Header, Kind, VaultFile, VaultId},
    hide_in_debug,
    secret::{Password, VaultKey},
    vault::{VaultError, not_written, unreadable},
};

const TEMPORARY_PREFIX: &str = "cryterm-backup.";

/// A Backup that has been opened.
pub struct Backup {
    /// Everything in `contents` is sealed with it.
    key: VaultKey,
    contents: BackupContents,
}

/// What a Backup keeps: the contents of the Vault, the Trash included, but not
/// the settings, which belong to one device.
///
/// Like those of [`Contents`], the names of the fields are part of the file
/// format, and any new one needs a new format version.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BackupContents {
    created_at: SystemTime,
    hosts: Vec<Host>,
    identities: Vec<Identity>,
    keys: Vec<SshKey>,
    known_hosts: Vec<KnownHost>,
}

impl Backup {
    pub fn open(path: &Path, password: &Password) -> Result<Self, VaultError> {
        let file = VaultFile::read(path, Kind::Backup)?;
        let key = file
            .header
            .open_with_password(password)
            .map_err(unreadable)?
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

    /// The contents for a Vault with this key and these settings.
    pub(crate) fn into_contents(
        self,
        key: &VaultKey,
        settings: Settings,
    ) -> Result<Contents, VaultError> {
        let mut contents = Contents {
            hosts: self.contents.hosts,
            identities: self.contents.identities,
            keys: self.contents.keys,
            known_hosts: self.contents.known_hosts,
            settings,
        };
        contents.reseal(&self.key, key)?;
        Ok(contents)
    }
}

hide_in_debug!(Backup);

/// Writes the contents of a Vault, which are sealed with `vault_key`. The file
/// gets its name only after it was read again and everything in it was compared.
pub fn write(
    path: &Path,
    vault_id: VaultId,
    contents: &Contents,
    vault_key: &VaultKey,
    password: &Password,
    cost: KdfCost,
) -> Result<(), VaultError> {
    file::check_replaceable_by_backup(path)?;

    let key = VaultKey::random();
    let mut resealed = contents.clone();
    resealed.reseal(vault_key, &key)?;
    // Without `..`, so that no new field is forgotten here.
    let Contents {
        hosts,
        identities,
        keys,
        known_hosts,
        settings: _,
    } = resealed;
    let written = BackupContents {
        created_at: SystemTime::now(),
        hosts,
        identities,
        keys,
        known_hosts,
    };
    let header = Header::for_backup(vault_id, cost, &key, password).map_err(not_written)?;
    let bytes = file::encode(&header, &key, &written)?;

    // A path without a folder is `/`, which no file can replace.
    let dir = path.parent().unwrap_or(path);
    let file = file::write_temporary(dir, TEMPORARY_PREFIX, &bytes).map_err(not_written)?;
    synced(file.as_file().sync_all())?;
    let checked = CheckedFile::new(
        file.into_temp_path(),
        password,
        &written,
        contents,
        vault_key,
    )?;
    checked.persist(path)?;
    synced(file::sync_folder(dir))
}

/// Not every file system can sync, above all on network drives. Any other
/// failure can mean that the drive is gone.
fn synced(result: io::Result<()>) -> Result<(), VaultError> {
    match result {
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput
            ) =>
        {
            tracing::warn!("the drive of the backup does not support syncing");
            Ok(())
        }
        result => result.map_err(not_written),
    }
}

/// A closed file that was read again and holds the Backup it should. Only such
/// a file gets its final name. It is deleted if it never does.
struct CheckedFile(TempPath);

impl CheckedFile {
    fn new(
        file: TempPath,
        password: &Password,
        written: &BackupContents,
        original: &Contents,
        vault_key: &VaultKey,
    ) -> Result<Self, VaultError> {
        let read = Backup::open(&file, password).map_err(|error| {
            VaultError::NotWritten(match error {
                VaultError::Missing => io::ErrorKind::NotFound,
                VaultError::Unreadable(kind) => kind,
                _ => io::ErrorKind::InvalidData,
            })
        })?;
        if !is_backup_of(read, written, original, vault_key) {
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

/// Whether what was read is what was written, and every secret in it is the
/// one in the Vault.
fn is_backup_of(
    read: Backup,
    written: &BackupContents,
    original: &Contents,
    vault_key: &VaultKey,
) -> bool {
    if read.contents != *written {
        return false;
    }
    let Ok(mut restored) = read.into_contents(vault_key, original.settings.clone()) else {
        return false;
    };
    let mut original = original.clone();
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

    /// Checks a file with the contents of a Vault, after `change` has made the
    /// file, what should be in it, or the Vault something else.
    fn check(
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
            known_hosts: Vec::new(),
        };
        let header =
            Header::for_backup(VaultId::random(), KdfCost::MINIMUM, &key, &password).unwrap();
        let mut bytes = file::encode(&header, &key, &written).unwrap();
        change(&mut bytes, &mut written, &mut original, &vault_key);

        let dir = tempfile::tempdir().unwrap();
        let file = file::write_temporary(dir.path(), TEMPORARY_PREFIX, &bytes).unwrap();
        let file = file.into_temp_path();
        let path = file.to_path_buf();
        let result = CheckedFile::new(file, &password, &written, &original, &vault_key);
        assert_eq!(path.exists(), result.is_ok(), "a refused file is deleted");
        match result {
            Ok(_) => true,
            Err(error) => {
                assert_eq!(error, VaultError::NotWritten(io::ErrorKind::InvalidData));
                false
            }
        }
    }

    #[test]
    fn only_a_file_with_everything_from_the_vault_passes_the_check() {
        assert!(check(|_, _, _, _| ()));
        assert!(!check(|bytes, _, _, _| *bytes.last_mut().unwrap() ^= 1));
        assert!(!check(|bytes, _, _, _| bytes.truncate(1000)));
        assert!(!check(|_, written, _, _| written.keys.clear()));
        assert!(!check(|_, _, original, vault_key| {
            original.keys = vec![key_with("another private key", vault_key)];
        }));
    }
}
