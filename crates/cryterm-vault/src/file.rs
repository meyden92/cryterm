//! The Vault file: a readable header, then the encrypted content.
//!
//! | Bytes | Meaning |
//! | --: | :-- |
//! | 7 | `CRYTERM` |
//! | 2 | Format version |
//! | 1 | Kind of the file |
//! | 16 | Vault ID |
//! | 12 | Argon2id: KiB of memory, passes and lanes |
//! | 16 | Salt for both envelopes |
//! | 72 | Vault key, encrypted with the Master Password |
//! | 72 | Vault key, encrypted with the Recovery Code |
//! | 8 | Length of what follows |
//! | | Content: JSON, padded with spaces, encrypted with the vault key |
//!
//! Numbers are little-endian. Everything encrypted starts with its nonce and
//! ends with its tag. The bytes before the envelopes are authenticated with
//! each envelope, the whole header with the content.

use std::{
    fs::{self, File, TryLockError},
    io::{self, Write},
    path::Path,
};

use zeroize::Zeroizing;

use crate::{
    contents::Contents,
    crypto::{
        self, ENCRYPTION_OVERHEAD, KdfCost, Key, SALT_LENGTH, contents_key, key_from_password,
        key_from_recovery_code, random,
    },
    secret::{Password, RecoveryCode, VaultKey},
    vault::VaultError,
};

const FILE_NAME: &str = "vault.cryterm";
const LOCK_FILE_NAME: &str = "vault.cryterm.lock";
const MAGIC: [u8; 7] = *b"CRYTERM";
const VERSION: u16 = 1;
const KIND_VAULT: u8 = 1;
/// The content is padded to a multiple of this, so that the size of the file
/// tells little.
const PADDING: usize = 16 * 1024;

/// Which Vault a file holds. It survives a change of the Master Password.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VaultId([u8; 16]);

type Envelope = [u8; 32 + ENCRYPTION_OVERHEAD];

/// What the header says besides the length of the content.
#[derive(Clone)]
pub struct Header {
    pub vault_id: VaultId,
    pub cost: KdfCost,
    salt: [u8; SALT_LENGTH],
    password_envelope: Envelope,
    recovery_envelope: Envelope,
}

impl Header {
    /// Puts `key` into envelopes for the password and a new Recovery Code.
    pub fn new(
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
            recovery_envelope: [0; _],
        };
        let context = header.before_envelopes();
        let envelope = |envelope_key: &Key| {
            Envelope::try_from(crypto::encrypt(envelope_key, &context, key.as_bytes()))
                .expect("a key has 32 bytes")
        };
        header.password_envelope =
            envelope(&key_from_password(password.as_bytes(), &header.salt, cost)?);
        header.recovery_envelope = envelope(&key_from_recovery_code(&recovery_code, &header.salt));
        Ok((header, recovery_code))
    }

    /// `None` if it is another password.
    pub fn open_with_password(&self, password: &Password) -> io::Result<Option<VaultKey>> {
        let envelope_key = key_from_password(password.as_bytes(), &self.salt, self.cost)?;
        Ok(self.open(&envelope_key, &self.password_envelope))
    }

    /// `None` if it is another code.
    pub fn open_with_recovery_code(&self, code: &RecoveryCode) -> Option<VaultKey> {
        let envelope_key = key_from_recovery_code(code, &self.salt);
        self.open(&envelope_key, &self.recovery_envelope)
    }

    fn open(&self, envelope_key: &Key, envelope: &Envelope) -> Option<VaultKey> {
        let key = crypto::decrypt(envelope_key, &self.before_envelopes(), envelope)?;
        key.as_slice().try_into().ok().map(VaultKey::from_bytes)
    }

    fn before_envelopes(&self) -> Vec<u8> {
        let mut bytes = MAGIC.to_vec();
        bytes.extend(VERSION.to_le_bytes());
        bytes.push(KIND_VAULT);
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
        bytes.extend(self.recovery_envelope);
        bytes.extend((content_length as u64).to_le_bytes());
        bytes
    }
}

impl VaultId {
    pub(crate) fn random() -> Self {
        Self(*random())
    }
}

/// Keeps every other CryTerm from opening the Vault for as long as the result
/// lives.
///
/// The Vault file itself cannot be locked, because every change replaces it.
/// The lock file stays when the lock ends: deleting it could take it away from
/// somebody who has just locked it.
pub fn lock(dir: &Path) -> Result<File, VaultError> {
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(LOCK_FILE_NAME))
        .map_err(|error| match error.kind() {
            // The folder is missing.
            io::ErrorKind::NotFound => VaultError::Missing,
            kind => VaultError::NotWritten(kind),
        })?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(VaultError::InUse),
        Err(TryLockError::Error(error)) => Err(VaultError::NotWritten(error.kind())),
    }
}

pub fn exists(dir: &Path) -> io::Result<bool> {
    dir.join(FILE_NAME).try_exists()
}

/// A file that has been read, but not decrypted.
pub struct VaultFile {
    pub header: Header,
    header_bytes: Vec<u8>,
    content: Vec<u8>,
}

impl VaultFile {
    pub fn read(dir: &Path) -> Result<Self, VaultError> {
        let bytes = fs::read(dir.join(FILE_NAME)).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => VaultError::Missing,
            kind => VaultError::Unreadable(kind),
        })?;
        Self::parse(&bytes)
    }

    fn parse(bytes: &[u8]) -> Result<Self, VaultError> {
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
        if take(&mut rest)? != [KIND_VAULT] {
            return Err(VaultError::Damaged);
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
            recovery_envelope: take(&mut rest)?,
        };
        let content_length = u64::from_le_bytes(take(&mut rest)?);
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
    pub fn decrypt(&self, key: &VaultKey) -> Option<Result<Contents, VaultError>> {
        let json = crypto::decrypt(&contents_key(key), &self.header_bytes, &self.content)?;
        Some(serde_json::from_slice(&json).map_err(|_| VaultError::Damaged))
    }
}

/// Replaces the file as a whole. If this fails, the old one is still there. The
/// caller holds the lock.
pub fn write(
    dir: &Path,
    header: &Header,
    key: &VaultKey,
    contents: &Contents,
) -> Result<(), VaultError> {
    let not_written = |error: io::Error| VaultError::NotWritten(error.kind());

    let mut json = Zeroizing::new(Vec::new());
    serde_json::to_writer(&mut *json, contents).map_err(|error| not_written(error.into()))?;
    let padded = json.len().next_multiple_of(PADDING);
    json.resize(padded, b' ');
    let header = header.to_bytes(padded + ENCRYPTION_OVERHEAD);
    let content = crypto::encrypt(&contents_key(key), &header, &json);

    // Only the user can read a temporary file, and it stays that way when it is
    // renamed.
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(not_written)?;
    file.write_all(&header).map_err(not_written)?;
    file.write_all(&content).map_err(not_written)?;
    file.as_file().sync_all().map_err(not_written)?;
    file.persist(dir.join(FILE_NAME))
        .map_err(|error| not_written(error.error))?;

    // The new file is in place, so this is no failure any more: at worst, a
    // power cut brings the old file back, complete.
    #[cfg(unix)]
    if let Err(error) = File::open(dir).and_then(|dir| dir.sync_all()) {
        tracing::warn!(reason = %error.kind(), "the folder of the vault could not be synced");
    }
    Ok(())
}

fn take<const N: usize>(bytes: &mut &[u8]) -> Result<[u8; N], VaultError> {
    let (taken, rest) = bytes.split_first_chunk().ok_or(VaultError::Damaged)?;
    *bytes = rest;
    Ok(*taken)
}
