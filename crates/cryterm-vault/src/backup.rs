use std::{io, path::Path, time::SystemTime};

use serde::{Deserialize, Serialize};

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
    if VaultFile::read(path, Kind::Backup).err() == Some(VaultError::WrongKind) {
        return Err(VaultError::WrongKind);
    }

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
    match file.as_file().sync_all() {
        // Some network drives cannot do it. The check below still reads the
        // file from there.
        Err(error) if error.kind() == io::ErrorKind::Unsupported => {
            tracing::warn!("the drive of the backup does not support syncing");
        }
        result => result.map_err(not_written)?,
    }
    // Closed, and deleted when it is dropped.
    let file = file.into_temp_path();

    let read = Backup::open(&file, password).map_err(|error| {
        VaultError::NotWritten(match error {
            VaultError::Missing => io::ErrorKind::NotFound,
            VaultError::Unreadable(kind) => kind,
            _ => io::ErrorKind::InvalidData,
        })
    })?;
    if !is_backup_of(read, &written, contents, vault_key) {
        return Err(not_written(io::ErrorKind::InvalidData.into()));
    }

    file.persist(path)
        .map_err(|error| not_written(error.error))?;
    file::sync_folder(dir);
    Ok(())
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
