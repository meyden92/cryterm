//! The files of a Vault and of a Backup: a readable header, then the encrypted
//! content.
//!
//! | Bytes | Meaning |
//! | --: | :-- |
//! | 7 | `CRYTERM` |
//! | 2 | Format version |
//! | 1 | Kind of the file: 1 is a Vault, 2 a Backup |
//! | 1 | Protection: 1 is a password, 2 signing in. Not in version 1 |
//! | 16 | ID of the Vault, in a Backup of the one it was made from |
//! | | What the protection needs, see below |
//! | 8 | Length of the content |
//! | 32 | SHA-256 of everything before |
//! | | Content: JSON, padded with spaces, encrypted with the key of the file |
//!
//! With a password, which is the only protection of a Backup:
//!
//! | Bytes | Meaning |
//! | --: | :-- |
//! | 12 | Argon2id: KiB of memory, passes and lanes |
//! | 16 | Salt for the envelopes |
//! | 72 | Key of the file, encrypted with its password |
//! | 72 | Key of the file, encrypted with the Recovery Code. Not in a Backup |
//!
//! With signing in:
//!
//! | Bytes | Meaning |
//! | --: | :-- |
//! | 4 | Length of the address |
//! | | Address of the Sync Server in UTF-8 |
//! | 16 | ID of the device |
//! | 20 | Generation of the key: its number and its ID |
//! | 72 | Key of the file, encrypted with the unlock secret of the device |
//! | 1 | 1 if the envelope of the Recovery Code follows, 0 if the device has not got it yet |
//! | 88 | Salt, then the key of the file, encrypted with the Recovery Code. Bound only to the ID of the Vault and the generation, because it is the same on all devices |
//!
//! Numbers are little-endian. Everything encrypted starts with its nonce and
//! ends with its tag. The whole header is authenticated with the content. The
//! checksum only tells damage from a wrong password. It protects against nobody,
//! because whoever changes the header can fix it.
//!
//! The two envelopes of a password authenticate the header of version 1 up to
//! them, also in newer versions. So an app that knows neither the password nor
//! the Recovery Code can take them over from a file of version 1.

use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
};

use cryterm_sync_protocol::{
    Blob, DeviceId, KeyGeneration, MAX_SEALED_VAULT, ServerAddress, StoredVault, UnlockSecret,
    VaultId,
};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;
use zeroize::Zeroizing;

use crate::{
    crypto::{
        self, ENCRYPTION_OVERHEAD, KdfCost, Key, SALT_LENGTH, contents_key, key_from_password,
        key_from_recovery_code, key_from_unlock_secret, random, sealed_vault_key,
    },
    secret::{Password, RecoveryCode, VaultKey},
    sync::{JoinedKey, RecoveryRecord, Shared},
    vault::{VaultError, not_written, unreadable},
};

/// The version since which there are synced Vaults. What is sealed for them
/// stays bound to it in newer versions.
const FIRST_SYNCED_VERSION: u16 = 2;

/// The two kinds of protection.
const PASSWORD: u8 = 1;
const SIGN_IN: u8 = 2;

const MAGIC: [u8; 7] = *b"CRYTERM";
const VERSION: u16 = 3;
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

/// What opens a Vault, beside its key and the Recovery Code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Protection {
    Password,
    /// The Vault is synced, and has no Master Password.
    SignIn {
        server: ServerAddress,
        device: DeviceId,
    },
}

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
/// After its salt.
type RecoveryEnvelope = [u8; SALT_LENGTH + size_of::<Envelope>()];

/// What the header says besides the length of the content.
#[derive(Clone)]
pub struct Header {
    pub vault_id: VaultId,
    envelopes: Envelopes,
}

#[derive(Clone, PartialEq)]
enum Envelopes {
    Password {
        cost: KdfCost,
        salt: [u8; SALT_LENGTH],
        password: Envelope,
        /// Only a Vault has one.
        recovery: Option<Envelope>,
    },
    SignIn {
        server: ServerAddress,
        device: DeviceId,
        generation: KeyGeneration,
        unlock_secret: Envelope,
        /// `None` until the device that joined the sync has got it from the Sync
        /// Server.
        recovery: Option<RecoveryEnvelope>,
    },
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
        let salt = *random();
        let context = password_context(Kind::Vault, vault_id, cost, &salt);
        let password = key_from_password(password.as_bytes(), &salt, cost)?;
        let recovery = key_from_recovery_code(&recovery_code, &salt);
        let envelopes = Envelopes::Password {
            cost,
            salt,
            password: seal(&password, &context, key),
            recovery: Some(seal(&recovery, &context, key)),
        };
        let header = Self {
            vault_id,
            envelopes,
        };
        Ok((header, recovery_code))
    }

    /// Puts the key of a Backup into an envelope for its password.
    pub fn for_backup(
        vault_id: VaultId,
        cost: KdfCost,
        key: &VaultKey,
        password: &Password,
    ) -> io::Result<Self> {
        let salt = *random();
        let context = password_context(Kind::Backup, vault_id, cost, &salt);
        let password = key_from_password(password.as_bytes(), &salt, cost)?;
        let envelopes = Envelopes::Password {
            cost,
            salt,
            password: seal(&password, &context, key),
            recovery: None,
        };
        Ok(Self {
            vault_id,
            envelopes,
        })
    }

    /// Puts the key of a synced Vault into an envelope for the unlock secret of
    /// this device.
    pub fn for_synced_vault(
        joined: &JoinedKey,
        server: ServerAddress,
        device: DeviceId,
        secret: &UnlockSecret,
    ) -> Self {
        let context = sign_in_context(joined.vault_id, &server, device, joined.generation);
        Self {
            vault_id: joined.vault_id,
            envelopes: Envelopes::SignIn {
                unlock_secret: seal(&key_from_unlock_secret(secret), &context, &joined.key),
                server,
                device,
                generation: joined.generation,
                recovery: None,
            },
        }
    }

    /// A synced Vault takes over the envelope of the Recovery Code from its
    /// contents, so that both are always the same.
    pub fn take_recovery(&mut self, record: Option<&RecoveryRecord>) -> Result<(), VaultError> {
        if let Envelopes::SignIn { recovery, .. } = &mut self.envelopes {
            let envelope = record.map(|record| record.envelope.0.as_slice().try_into());
            *recovery = envelope.transpose().map_err(|_| VaultError::Damaged)?;
        }
        Ok(())
    }

    fn kind(&self) -> Kind {
        match self.envelopes {
            Envelopes::Password { recovery: None, .. } => Kind::Backup,
            _ => Kind::Vault,
        }
    }

    pub fn protection(&self) -> Protection {
        match &self.envelopes {
            Envelopes::Password { .. } => Protection::Password,
            Envelopes::SignIn { server, device, .. } => Protection::SignIn {
                server: server.clone(),
                device: *device,
            },
        }
    }

    /// Which key a synced Vault has.
    pub fn generation(&self) -> Option<KeyGeneration> {
        match self.envelopes {
            Envelopes::Password { .. } => None,
            Envelopes::SignIn { generation, .. } => Some(generation),
        }
    }

    /// What guessing the password costs. `WrongKind` if there is none.
    pub fn cost(&self) -> Result<KdfCost, VaultError> {
        match self.envelopes {
            Envelopes::Password { cost, .. } => Ok(cost),
            Envelopes::SignIn { .. } => Err(VaultError::WrongKind),
        }
    }

    /// `None` if it is another password, `WrongKind` if there is none.
    pub fn open_with_password(&self, password: &Password) -> Result<Option<VaultKey>, VaultError> {
        let Envelopes::Password {
            cost,
            salt,
            password: envelope,
            ..
        } = &self.envelopes
        else {
            return Err(VaultError::WrongKind);
        };
        let envelope_key =
            key_from_password(password.as_bytes(), salt, *cost).map_err(unreadable)?;
        let context = password_context(self.kind(), self.vault_id, *cost, salt);
        Ok(unseal(&envelope_key, &context, envelope))
    }

    /// `None` if it is another code, `WrongKind` if the file has no password that
    /// the code replaces.
    pub fn open_with_recovery_code(
        &self,
        code: &RecoveryCode,
    ) -> Result<Option<VaultKey>, VaultError> {
        let Envelopes::Password {
            cost,
            salt,
            recovery: Some(envelope),
            ..
        } = &self.envelopes
        else {
            return Err(VaultError::WrongKind);
        };
        let context = password_context(self.kind(), self.vault_id, *cost, salt);
        Ok(unseal(
            &key_from_recovery_code(code, salt),
            &context,
            envelope,
        ))
    }

    /// `None` if it is another secret, `WrongKind` if the Vault is not synced.
    pub fn open_with_unlock_secret(
        &self,
        secret: &UnlockSecret,
    ) -> Result<Option<VaultKey>, VaultError> {
        let Envelopes::SignIn {
            server,
            device,
            generation,
            unlock_secret: envelope,
            ..
        } = &self.envelopes
        else {
            return Err(VaultError::WrongKind);
        };
        let context = sign_in_context(self.vault_id, server, *device, *generation);
        Ok(unseal(&key_from_unlock_secret(secret), &context, envelope))
    }

    /// `None` if it is another code or this device has no envelope for it yet,
    /// `WrongKind` if the Vault is not synced.
    pub fn open_synced_with_recovery_code(
        &self,
        code: &RecoveryCode,
    ) -> Result<Option<VaultKey>, VaultError> {
        let Envelopes::SignIn {
            generation,
            recovery,
            ..
        } = &self.envelopes
        else {
            return Err(VaultError::WrongKind);
        };
        let envelope = recovery.as_ref();
        Ok(envelope.and_then(|envelope| code.unseal(envelope, self.vault_id, *generation)))
    }

    fn to_bytes(&self, content_length: usize) -> Vec<u8> {
        let mut bytes = MAGIC.to_vec();
        bytes.extend(VERSION.to_le_bytes());
        bytes.push(self.kind() as u8);
        match &self.envelopes {
            Envelopes::Password {
                cost,
                salt,
                password,
                recovery,
            } => {
                bytes.push(PASSWORD);
                bytes.extend(self.vault_id.0);
                bytes.extend(cost.to_bytes());
                bytes.extend(salt);
                bytes.extend(password);
                bytes.extend(recovery.iter().flatten());
            }
            Envelopes::SignIn {
                server,
                device,
                generation,
                unlock_secret,
                recovery,
            } => {
                bytes.push(SIGN_IN);
                bytes.extend(self.vault_id.0);
                push_sync(&mut bytes, server, *device, *generation);
                bytes.extend(unlock_secret);
                bytes.push(recovery.is_some().into());
                bytes.extend(recovery.iter().flatten());
            }
        }
        bytes.extend((content_length as u64).to_le_bytes());
        bytes.extend(Sha256::digest(&bytes));
        bytes
    }

    /// Reads what comes after the kind of the file.
    fn take(rest: &mut &[u8], version: u16, kind: Kind) -> Result<Self, VaultError> {
        let protection = match version {
            1 => PASSWORD,
            _ => take::<1>(rest)?[0],
        };
        let vault_id = VaultId(take(rest)?);
        let envelopes = match (protection, kind) {
            (PASSWORD, _) => Envelopes::Password {
                cost: KdfCost {
                    memory_kib: u32::from_le_bytes(take(rest)?),
                    passes: u32::from_le_bytes(take(rest)?),
                    lanes: u32::from_le_bytes(take(rest)?),
                },
                salt: take(rest)?,
                password: take(rest)?,
                recovery: match kind {
                    Kind::Vault => Some(take(rest)?),
                    Kind::Backup => None,
                },
            },
            (SIGN_IN, Kind::Vault) => Envelopes::SignIn {
                server: take_address(rest)?,
                device: DeviceId(take(rest)?),
                generation: KeyGeneration {
                    number: u32::from_le_bytes(take(rest)?),
                    id: take(rest)?,
                },
                unlock_secret: take(rest)?,
                recovery: match take(rest)? {
                    [0] => None,
                    [1] => Some(take(rest)?),
                    _ => return Err(VaultError::Damaged),
                },
            },
            _ => return Err(VaultError::Damaged),
        };
        Ok(Self {
            vault_id,
            envelopes,
        })
    }
}

/// What the envelopes of a password authenticate: the beginning of a file of
/// version 1.
fn password_context(
    kind: Kind,
    vault_id: VaultId,
    cost: KdfCost,
    salt: &[u8; SALT_LENGTH],
) -> Vec<u8> {
    let mut bytes = MAGIC.to_vec();
    bytes.extend(1u16.to_le_bytes());
    bytes.push(kind as u8);
    bytes.extend(vault_id.0);
    bytes.extend(cost.to_bytes());
    bytes.extend(salt);
    bytes
}

/// What the envelope for the unlock secret authenticates: the header up to it.
fn sign_in_context(
    vault_id: VaultId,
    server: &ServerAddress,
    device: DeviceId,
    generation: KeyGeneration,
) -> Vec<u8> {
    let mut bytes = MAGIC.to_vec();
    bytes.extend(FIRST_SYNCED_VERSION.to_le_bytes());
    bytes.extend([Kind::Vault as u8, SIGN_IN]);
    bytes.extend(vault_id.0);
    push_sync(&mut bytes, server, device, generation);
    bytes
}

fn push_sync(
    bytes: &mut Vec<u8>,
    server: &ServerAddress,
    device: DeviceId,
    generation: KeyGeneration,
) {
    bytes.extend((server.as_str().len() as u32).to_le_bytes());
    bytes.extend(server.as_str().as_bytes());
    bytes.extend(device.0);
    push_generation(bytes, generation);
}

fn push_generation(bytes: &mut Vec<u8>, generation: KeyGeneration) {
    bytes.extend(generation.number.to_le_bytes());
    bytes.extend(generation.id);
}

/// What everything authenticates that is the same on all devices.
pub fn key_context(vault_id: VaultId, generation: KeyGeneration) -> Vec<u8> {
    let mut bytes = vault_id.0.to_vec();
    push_generation(&mut bytes, generation);
    bytes
}

impl RecoveryCode {
    pub(crate) fn seal(&self, joined: &JoinedKey) -> Blob {
        let salt = *random();
        let context = key_context(joined.vault_id, joined.generation);
        let envelope = seal(&key_from_recovery_code(self, &salt), &context, &joined.key);
        Blob([salt.as_slice(), &envelope].concat())
    }

    fn unseal(
        &self,
        envelope: &RecoveryEnvelope,
        vault_id: VaultId,
        generation: KeyGeneration,
    ) -> Option<VaultKey> {
        let (salt, envelope) = envelope.split_first_chunk().expect("the salt comes first");
        let envelope = envelope.try_into().expect("the rest is the envelope");
        let context = key_context(vault_id, generation);
        unseal(&key_from_recovery_code(self, salt), &context, envelope)
    }

    /// Opens the envelope from the Sync Server. `None` if it is another code, or
    /// if the envelope belongs to another Vault or key.
    pub fn open(
        &self,
        envelope: &Blob,
        vault_id: VaultId,
        generation: KeyGeneration,
    ) -> Option<JoinedKey> {
        let envelope = envelope.0.as_slice().try_into().ok()?;
        let key = self.unseal(envelope, vault_id, generation)?;
        Some(JoinedKey {
            vault_id,
            generation,
            key,
        })
    }
}

fn seal(envelope_key: &Key, context: &[u8], key: &VaultKey) -> Envelope {
    crypto::encrypt(envelope_key, context, key.as_bytes())
        .try_into()
        .expect("a key has 32 bytes")
}

fn unseal(envelope_key: &Key, context: &[u8], envelope: &Envelope) -> Option<VaultKey> {
    let key = crypto::decrypt(envelope_key, context, envelope)?;
    key.as_slice().try_into().ok().map(VaultKey::from_bytes)
}

/// A file that has been read, but not decrypted.
pub struct VaultFile {
    pub header: Header,
    /// An older version of the format than the one that is written.
    pub is_old_version: bool,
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
        let version = u16::from_le_bytes(take(&mut rest)?);
        match version {
            0 => return Err(VaultError::Damaged),
            1..=VERSION => {}
            _ => return Err(VaultError::NewerVersion),
        }
        if bytes.len() > MAX_FILE_LENGTH {
            return Err(VaultError::Damaged);
        }
        let [kind] = take(&mut rest)?;
        let kind = Kind::from_byte(kind).ok_or(VaultError::Damaged)?;
        if kind != expected {
            return Err(VaultError::WrongKind);
        }
        let header = Header::take(&mut rest, version, kind)?;
        let content_length = u64::from_le_bytes(take(&mut rest)?);
        let checked = &bytes[..bytes.len() - rest.len()];
        let checksum: [u8; 32] = take(&mut rest)?;
        if Sha256::digest(checked).as_slice() != checksum {
            return Err(VaultError::Damaged);
        }
        let is_acceptable = match header.envelopes {
            Envelopes::Password { cost, .. } => cost.is_acceptable(),
            Envelopes::SignIn { .. } => true,
        };
        if !is_acceptable || content_length != rest.len() as u64 {
            return Err(VaultError::Damaged);
        }
        Ok(Self {
            header,
            is_old_version: version < VERSION,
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
    let json = to_padded_json(contents)?;
    let mut bytes = header.to_bytes(json.len() + ENCRYPTION_OVERHEAD);
    if bytes.len() + json.len() + ENCRYPTION_OVERHEAD > MAX_FILE_LENGTH {
        return Err(not_written(io::ErrorKind::FileTooLarge.into()));
    }
    let content = crypto::encrypt(&contents_key(key), &bytes, &json);
    bytes.extend(content);
    Ok(bytes)
}

pub fn to_padded_json(value: &impl Serialize) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    // Counted first, because a Vec that grows leaves parts of the content
    // behind in memory.
    let mut length = Length(0);
    serde_json::to_writer(&mut length, value).map_err(|error| not_written(error.into()))?;
    let padded = length.0.next_multiple_of(PADDING);
    let mut json = Zeroizing::new(Vec::with_capacity(padded));
    serde_json::to_writer(&mut *json, value).map_err(|error| not_written(error.into()))?;
    json.resize(padded, b' ');
    Ok(json)
}

/// Why what the Sync Server has does not open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SealedError {
    /// It belongs to another Vault, or the Vault has got another key.
    #[error("the vault on the server has another key")]
    OtherKey,
    #[error("the vault on the server was written by a newer version of CryTerm")]
    NewerVersion,
    /// Somebody has changed it, or it was not made by one of the devices.
    #[error("the vault on the server is damaged")]
    Damaged,
}

/// The form that goes to the Sync Server: the version of the format, then the
/// JSON, padded and encrypted like the content of a file.
pub fn seal_shared(
    shared: &Shared,
    key: &VaultKey,
    vault_id: VaultId,
    generation: KeyGeneration,
) -> Result<Blob, VaultError> {
    let version = VERSION.to_le_bytes();
    let json = to_padded_json(shared)?;
    if version.len() + json.len() + ENCRYPTION_OVERHEAD > MAX_SEALED_VAULT {
        return Err(VaultError::TooLargeToSync);
    }
    let context = [version.as_slice(), &key_context(vault_id, generation)].concat();
    let encrypted = crypto::encrypt(&sealed_vault_key(key), &context, &json);
    Ok(Blob([version.as_slice(), &encrypted].concat()))
}

/// Before the key, because what a newer version has written must not be replaced,
/// whatever its key is.
pub fn check_version(stored: &StoredVault) -> Result<(), SealedError> {
    let version = stored.sealed.0.first_chunk().ok_or(SealedError::Damaged)?;
    match u16::from_le_bytes(*version) > VERSION {
        true => Err(SealedError::NewerVersion),
        false => Ok(()),
    }
}

pub fn open_shared(
    stored: &StoredVault,
    key: &VaultKey,
    vault_id: VaultId,
    generation: KeyGeneration,
) -> Result<Shared, SealedError> {
    check_version(stored)?;
    let (version, encrypted): (&[u8; 2], _) = stored
        .sealed
        .0
        .split_first_chunk()
        .ok_or(SealedError::Damaged)?;
    if (stored.vault_id, stored.generation) != (vault_id, generation) {
        return Err(SealedError::OtherKey);
    }
    let context = [version.as_slice(), &key_context(vault_id, generation)].concat();
    let json = crypto::decrypt(&sealed_vault_key(key), &context, encrypted);
    serde_json::from_slice(&json.ok_or(SealedError::Damaged)?).map_err(|_| SealedError::Damaged)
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
            if (1..=VERSION).contains(&u16::from_le_bytes([low, high]))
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

fn take_address(bytes: &mut &[u8]) -> Result<ServerAddress, VaultError> {
    let length = u32::from_le_bytes(take(bytes)?) as usize;
    let (address, rest) = bytes.split_at_checked(length).ok_or(VaultError::Damaged)?;
    *bytes = rest;
    let address = str::from_utf8(address).map_err(|_| VaultError::Damaged)?;
    ServerAddress::parse(address).map_err(|_| VaultError::Damaged)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::contents::Contents;

    /// The header of a synced Vault. Only its key opens it.
    pub fn synced_header(recovery: Option<[u8; 88]>) -> Header {
        Header {
            vault_id: VaultId([1; 16]),
            envelopes: Envelopes::SignIn {
                server: ServerAddress::parse("https://sync.example.org").unwrap(),
                device: DeviceId([2; 16]),
                generation: KeyGeneration {
                    number: 3,
                    id: [4; 16],
                },
                unlock_secret: [5; 72],
                recovery,
            },
        }
    }

    /// Everything after the kind of the file, with the right checksum.
    fn damaged(after_kind: &[u8], kind: Kind) -> bool {
        let mut bytes = MAGIC.to_vec();
        bytes.extend(VERSION.to_le_bytes());
        bytes.push(kind as u8);
        bytes.extend(after_kind);
        bytes.extend(Sha256::digest(&bytes));
        matches!(VaultFile::parse(&bytes, kind), Err(VaultError::Damaged))
    }

    #[test]
    fn reads_the_header_of_a_synced_vault() {
        let key = VaultKey::random();
        let contents = Contents::empty();
        for recovery in [None, Some([6; 88])] {
            let header = synced_header(recovery);
            let bytes = encode(&header, &key, &contents).unwrap();
            let file = VaultFile::parse(&bytes, Kind::Vault).unwrap();
            assert!(file.header.envelopes == header.envelopes);
            assert_eq!(file.header.vault_id, header.vault_id);
            assert!(file.decrypt::<Contents>(&key).unwrap().unwrap() == contents);

            for length in 0..file.header_bytes.len() {
                let cut_off = VaultFile::parse(&bytes[..length], Kind::Vault);
                assert!(matches!(cut_off, Err(VaultError::Damaged)), "{length}");
            }
        }
        // Without the content, the header alone is undamaged.
        let header = &synced_header(None).to_bytes(0)[10..];
        let header = &header[..header.len() - 32];
        assert!(!damaged(header, Kind::Vault));
        assert!(damaged(header, Kind::Backup));
        let with = |position: usize, value: u8| {
            let mut changed = header.to_vec();
            changed[position] = value;
            changed
        };
        // Neither a password nor signing in.
        assert!(damaged(&with(0, 3), Kind::Vault));
        // Neither with an envelope of the Recovery Code nor without.
        let recovery = header.len() - 9;
        assert_eq!(header[recovery], 0);
        assert!(damaged(&with(recovery, 2), Kind::Vault));
        // The length of the address, then its first letter.
        assert!(damaged(&with(20, 255), Kind::Vault));
        assert!(damaged(&with(21, b'x'), Kind::Vault));
        assert!(damaged(&with(21, 255), Kind::Vault));
    }
}
