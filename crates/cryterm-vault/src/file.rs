//! The files of a Vault and of a Backup: a readable header, then the encrypted
//! content.
//!
//! | Bytes | Meaning |
//! | --: | :-- |
//! | 7 | `CRYTERM` |
//! | 2 | Format version |
//! | 1 | Kind of the file: 1 is a Vault, 2 a Backup |
//! | 16 | ID of the Vault, in a Backup of the one it was made from |
//! | 12 | Argon2id: KiB of memory, passes and lanes |
//! | 16 | Salt for the envelopes |
//! | 72 | Key of the file, encrypted with its password |
//! | 72 | Key of the file, encrypted with the Recovery Code. Not in a Backup |
//! | 8 | Length of the content |
//! | 32 | SHA-256 of everything before |
//! | | Content: JSON, padded with spaces, encrypted with the key of the file |
//!
//! Numbers are little-endian. Everything encrypted starts with its nonce and
//! ends with its tag. The bytes before the envelopes are authenticated with
//! each envelope, the whole header with the content. The checksum only tells
//! damage from a wrong password. It protects against nobody, because whoever
//! changes the header can fix it.

use std::{
    fs::{self, DirBuilder, File, TryLockError},
    io::{self, Read, Write},
    path::Path,
};

use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;
use zeroize::Zeroizing;

use crate::{
    contents::Contents,
    crypto::{
        self, ENCRYPTION_OVERHEAD, KdfCost, Key, SALT_LENGTH, contents_key, key_from_password,
        key_from_recovery_code, random,
    },
    secret::{Password, RecoveryCode, VaultKey},
    vault::{VaultError, not_written},
};

const FILE_NAME: &str = "vault.cryterm";
const LOCK_FILE_NAME: &str = "vault.cryterm.lock";
/// The Vault that was replaced with a Backup, until the new one was opened.
const OLD_FILE_NAME: &str = "vault.cryterm.old";
const MAGIC: [u8; 7] = *b"CRYTERM";
const VERSION: u16 = 1;
/// The content is padded to a multiple of this, so that the size of the file
/// tells little.
const PADDING: usize = 16 * 1024;
/// Far more than hundreds of Hosts and keys need. Beyond this, a file from
/// elsewhere could bring the app to a halt.
const MAX_FILE_LENGTH: usize = 64 * 1024 * 1024;

/// Around the random part in the name of a temporary file.
const TEMPORARY_PREFIX: &str = "vault.cryterm.";
const TEMPORARY_SUFFIX: &str = ".tmp";
const TEMPORARY_RANDOM_LENGTH: usize = 12;

/// Which Vault a file holds. It survives a change of the Master Password.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VaultId([u8; 16]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Vault = 1,
    Backup = 2,
}

type Envelope = [u8; 32 + ENCRYPTION_OVERHEAD];

/// What the header says besides the length of the content.
#[derive(Clone)]
pub struct Header {
    pub vault_id: VaultId,
    pub cost: KdfCost,
    salt: [u8; SALT_LENGTH],
    password_envelope: Envelope,
    /// Only a Vault has one.
    recovery_envelope: Option<Envelope>,
}

impl Header {
    /// Puts the key of a Vault into envelopes for the password and a new
    /// Recovery Code.
    pub fn for_vault(
        vault_id: VaultId,
        cost: KdfCost,
        key: &VaultKey,
        password: &Password,
    ) -> io::Result<(Self, RecoveryCode)> {
        let recovery_code = RecoveryCode::random();
        let mut header = Self {
            vault_id,
            cost,
            salt: *random(),
            password_envelope: [0; _],
            recovery_envelope: Some([0; _]),
        };
        header.password_envelope = header.envelope_for_password(key, password)?;
        let envelope_key = key_from_recovery_code(&recovery_code, &header.salt);
        header.recovery_envelope = Some(header.envelope(&envelope_key, key));
        Ok((header, recovery_code))
    }

    /// Puts the key of a Backup into an envelope for its password.
    pub fn for_backup(
        vault_id: VaultId,
        cost: KdfCost,
        key: &VaultKey,
        password: &Password,
    ) -> io::Result<Self> {
        let mut header = Self {
            vault_id,
            cost,
            salt: *random(),
            password_envelope: [0; _],
            recovery_envelope: None,
        };
        header.password_envelope = header.envelope_for_password(key, password)?;
        Ok(header)
    }

    fn envelope_for_password(&self, key: &VaultKey, password: &Password) -> io::Result<Envelope> {
        let envelope_key = key_from_password(password.as_bytes(), &self.salt, self.cost)?;
        Ok(self.envelope(&envelope_key, key))
    }

    fn envelope(&self, envelope_key: &Key, key: &VaultKey) -> Envelope {
        crypto::encrypt(envelope_key, &self.before_envelopes(), key.as_bytes())
            .try_into()
            .expect("a key has 32 bytes")
    }

    fn kind(&self) -> Kind {
        match self.recovery_envelope {
            Some(_) => Kind::Vault,
            None => Kind::Backup,
        }
    }

    /// `None` if it is another password.
    pub fn open_with_password(&self, password: &Password) -> io::Result<Option<VaultKey>> {
        let envelope_key = key_from_password(password.as_bytes(), &self.salt, self.cost)?;
        Ok(self.open(&envelope_key, &self.password_envelope))
    }

    /// `None` if it is another code.
    pub fn open_with_recovery_code(&self, code: &RecoveryCode) -> Option<VaultKey> {
        let envelope_key = key_from_recovery_code(code, &self.salt);
        self.open(&envelope_key, self.recovery_envelope.as_ref()?)
    }

    fn open(&self, envelope_key: &Key, envelope: &Envelope) -> Option<VaultKey> {
        let key = crypto::decrypt(envelope_key, &self.before_envelopes(), envelope)?;
        key.as_slice().try_into().ok().map(VaultKey::from_bytes)
    }

    fn before_envelopes(&self) -> Vec<u8> {
        let mut bytes = MAGIC.to_vec();
        bytes.extend(VERSION.to_le_bytes());
        bytes.push(self.kind() as u8);
        bytes.extend(self.vault_id.0);
        bytes.extend(self.cost.memory_kib.to_le_bytes());
        bytes.extend(self.cost.passes.to_le_bytes());
        bytes.extend(self.cost.lanes.to_le_bytes());
        bytes.extend(self.salt);
        bytes
    }

    fn to_bytes(&self, content_length: usize) -> Vec<u8> {
        let mut bytes = self.before_envelopes();
        bytes.extend(self.password_envelope);
        bytes.extend(self.recovery_envelope.iter().flatten());
        bytes.extend((content_length as u64).to_le_bytes());
        bytes.extend(Sha256::digest(&bytes));
        bytes
    }
}

impl VaultId {
    pub(crate) fn random() -> Self {
        Self(*random())
    }
}

/// Creates the folder if it is missing. Only the user can enter it then.
pub fn create_folder(dir: &Path) -> io::Result<()> {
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

/// A file that has been read, but not decrypted.
pub struct VaultFile {
    pub header: Header,
    header_bytes: Vec<u8>,
    content: Vec<u8>,
}

impl VaultFile {
    /// Reads the Vault in this folder.
    pub fn read_vault(dir: &Path) -> Result<Self, VaultError> {
        match Self::read(&dir.join(FILE_NAME), Kind::Vault) {
            // If a crash kept a new one from taking its place, the old one is
            // the Vault. The next lock puts it back.
            Err(VaultError::Missing) => Self::read(&dir.join(OLD_FILE_NAME), Kind::Vault),
            result => result,
        }
    }

    /// `WrongKind` if the file is not of this kind.
    pub fn read(path: &Path, kind: Kind) -> Result<Self, VaultError> {
        let mut bytes = Vec::new();
        File::open(path)
            // One byte more shows that the file is too large.
            .and_then(|file| {
                file.take(MAX_FILE_LENGTH as u64 + 1)
                    .read_to_end(&mut bytes)
            })
            .map_err(|error| match error.kind() {
                io::ErrorKind::NotFound => VaultError::Missing,
                kind => VaultError::Unreadable(kind),
            })?;
        Self::parse(&bytes, kind)
    }

    fn parse(bytes: &[u8], expected: Kind) -> Result<Self, VaultError> {
        let mut rest = bytes;
        if take(&mut rest)? != MAGIC {
            return Err(VaultError::Damaged);
        }
        // Before anything else, because a newer header may look different.
        match u16::from_le_bytes(take(&mut rest)?) {
            VERSION => {}
            version if version > VERSION => return Err(VaultError::NewerVersion),
            _ => return Err(VaultError::Damaged),
        }
        if bytes.len() > MAX_FILE_LENGTH {
            return Err(VaultError::Damaged);
        }
        let kind = match take(&mut rest)? {
            [1] => Kind::Vault,
            [2] => Kind::Backup,
            _ => return Err(VaultError::Damaged),
        };
        if kind != expected {
            return Err(VaultError::WrongKind);
        }
        let header = Header {
            vault_id: VaultId(take(&mut rest)?),
            cost: KdfCost {
                memory_kib: u32::from_le_bytes(take(&mut rest)?),
                passes: u32::from_le_bytes(take(&mut rest)?),
                lanes: u32::from_le_bytes(take(&mut rest)?),
            },
            salt: take(&mut rest)?,
            password_envelope: take(&mut rest)?,
            recovery_envelope: match kind {
                Kind::Vault => Some(take(&mut rest)?),
                Kind::Backup => None,
            },
        };
        let content_length = u64::from_le_bytes(take(&mut rest)?);
        let checked = &bytes[..bytes.len() - rest.len()];
        let checksum: [u8; 32] = take(&mut rest)?;
        if Sha256::digest(checked).as_slice() != checksum {
            return Err(VaultError::Damaged);
        }
        if !header.cost.is_acceptable() || content_length != rest.len() as u64 {
            return Err(VaultError::Damaged);
        }
        Ok(Self {
            header,
            header_bytes: bytes[..bytes.len() - rest.len()].to_vec(),
            content: rest.to_vec(),
        })
    }

    /// `None` if the key is another one or the file was changed, which cannot
    /// be told apart.
    pub fn decrypt<T: DeserializeOwned>(&self, key: &VaultKey) -> Option<Result<T, VaultError>> {
        let json = crypto::decrypt(&contents_key(key), &self.header_bytes, &self.content)?;
        Some(serde_json::from_slice(&json).map_err(|_| VaultError::Damaged))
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

/// The whole file, encrypted.
pub fn encode(
    header: &Header,
    key: &VaultKey,
    contents: &impl Serialize,
) -> Result<Vec<u8>, VaultError> {
    // Counted first, because a Vec that grows leaves parts of the content
    // behind in memory.
    let mut length = Length(0);
    serde_json::to_writer(&mut length, contents).map_err(|error| not_written(error.into()))?;
    let padded = length.0.next_multiple_of(PADDING);
    let mut bytes = header.to_bytes(padded + ENCRYPTION_OVERHEAD);
    if bytes.len() + padded + ENCRYPTION_OVERHEAD > MAX_FILE_LENGTH {
        return Err(not_written(io::ErrorKind::FileTooLarge.into()));
    }
    let mut json = Zeroizing::new(Vec::with_capacity(padded));
    serde_json::to_writer(&mut *json, contents).map_err(|error| not_written(error.into()))?;
    json.resize(padded, b' ');
    let content = crypto::encrypt(&contents_key(key), &bytes, &json);
    bytes.extend(content);
    Ok(bytes)
}

/// Writes a file that is deleted when the result is dropped, unless it was
/// renamed before. Only the user can read it, also under its new name.
pub fn write_temporary(dir: &Path, prefix: &str, bytes: &[u8]) -> io::Result<NamedTempFile> {
    let mut file = tempfile::Builder::new()
        .prefix(prefix)
        .suffix(TEMPORARY_SUFFIX)
        .rand_bytes(TEMPORARY_RANDOM_LENGTH)
        .tempfile_in(dir)?;
    file.write_all(bytes)?;
    Ok(file)
}

/// Makes a rename in this folder last. A failure is only logged, because the
/// new file is in place already: at worst, a power cut brings the old one back,
/// complete.
pub fn sync_folder(dir: &Path) {
    #[cfg(unix)]
    if let Err(error) = File::open(dir).and_then(|dir| dir.sync_all()) {
        tracing::warn!(reason = %error.kind(), "a folder could not be synced");
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// Counts what is written and keeps nothing.
struct Length(usize);

impl Write for Length {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn take<const N: usize>(bytes: &mut &[u8]) -> Result<[u8; N], VaultError> {
    let (taken, rest) = bytes.split_first_chunk().ok_or(VaultError::Damaged)?;
    *bytes = rest;
    Ok(*taken)
}
