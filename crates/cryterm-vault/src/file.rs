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
    fmt,
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
};

use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;
use zeroize::Zeroizing;

use crate::{
    crypto::{
        self, ENCRYPTION_OVERHEAD, KdfCost, Key, SALT_LENGTH, contents_key, key_from_password,
        key_from_recovery_code, random,
    },
    secret::{Password, RecoveryCode, VaultKey},
    vault::{VaultError, not_written},
};

const MAGIC: [u8; 7] = *b"CRYTERM";
const VERSION: u16 = 1;
/// The content is padded to a multiple of this, so that the size of the file
/// tells little.
const PADDING: usize = 16 * 1024;
/// Far more than hundreds of Hosts and keys need. Beyond this, a file from
/// elsewhere could bring the app to a halt.
const MAX_FILE_LENGTH: usize = 64 * 1024 * 1024;

/// At the end of the name of a temporary file, after letters and digits of this
/// number.
pub const TEMPORARY_SUFFIX: &str = ".tmp";
pub const TEMPORARY_RANDOM_LENGTH: usize = 12;

/// Which Vault a file holds. It survives a change of the Master Password.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VaultId([u8; 16]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Vault = 1,
    Backup = 2,
}

impl Kind {
    fn from_byte(byte: u8) -> Option<Self> {
        [Self::Vault, Self::Backup]
            .into_iter()
            .find(|kind| *kind as u8 == byte)
    }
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

/// 32 hexadecimal digits.
impl fmt::Display for VaultId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0
            .iter()
            .try_for_each(|byte| write!(formatter, "{byte:02x}"))
    }
}

/// A file that has been read, but not decrypted.
pub struct VaultFile {
    pub header: Header,
    header_bytes: Vec<u8>,
    content: Vec<u8>,
}

impl VaultFile {
    /// `WrongKind` if the file is not of this kind.
    pub fn read(path: &Path, kind: Kind) -> Result<Self, VaultError> {
        Self::parse(&read_bytes(path).map_err(not_read)?, kind)
    }

    /// The same for the bytes of a file.
    pub fn parse(bytes: &[u8], expected: Kind) -> Result<Self, VaultError> {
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
        let [kind] = take(&mut rest)?;
        let kind = Kind::from_byte(kind).ok_or(VaultError::Damaged)?;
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

/// Makes a rename in this folder last.
#[cfg(unix)]
pub fn sync_folder(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

/// Windows cannot do it.
#[cfg(not(unix))]
pub fn sync_folder(_dir: &Path) -> io::Result<()> {
    Ok(())
}

/// All of the file, or one byte more than it may have.
pub fn read_bytes(path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    open(path)?
        .take(MAX_FILE_LENGTH as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Opens only a regular file. A pipe could keep the reader waiting forever.
fn open(path: &Path) -> io::Result<File> {
    if !fs::metadata(path)?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    File::open(path)
}

pub fn not_read(error: io::Error) -> VaultError {
    match error.kind() {
        io::ErrorKind::NotFound => VaultError::Missing,
        kind => VaultError::Unreadable(kind),
    }
}

/// Whether a Backup may take the place of what is at `path`, judged by its
/// first bytes. A file that never was one of ours may be replaced as well: the
/// user has chosen it, and the save dialog has asked. A Vault that is damaged
/// at its very beginning cannot be told from such a file.
pub fn check_replaceable_by_backup(path: &Path) -> Result<(), VaultError> {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => {}
        // Nothing there, or nothing that can hold a Vault.
        _ => return Ok(()),
    }
    let mut start = Vec::new();
    File::open(path)
        .and_then(|file| file.take(MAGIC.len() as u64 + 3).read_to_end(&mut start))
        .map_err(not_written)?;
    let Some(after_magic) = start.strip_prefix(&MAGIC) else {
        return Ok(());
    };
    match *after_magic {
        [low, high, ..] if u16::from_le_bytes([low, high]) > VERSION => {
            Err(VaultError::NewerVersion)
        }
        [low, high, kind]
            if u16::from_le_bytes([low, high]) == VERSION
                && Kind::from_byte(kind) == Some(Kind::Backup) =>
        {
            Ok(())
        }
        _ => Err(VaultError::WrongKind),
    }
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
