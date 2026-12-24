//! Everything that encrypts or derives a key, built only from
//! XChaCha20-Poly1305, Argon2id and HKDF-SHA-256.

use std::{
    io,
    time::{Duration, Instant},
};

use argon2::{Algorithm, Argon2, Block, Params, Version};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use cryterm_sync_protocol::{RecoveryProof, UnlockSecret, VaultId};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::{
    hex, hide_in_debug,
    secret::{RecoveryCode, SecretText, VaultKey},
};

pub const SALT_LENGTH: usize = 16;
const NONCE_LENGTH: usize = 24;
const TAG_LENGTH: usize = 16;
/// How much longer a text gets when it is encrypted.
pub const ENCRYPTION_OVERHEAD: usize = NONCE_LENGTH + TAG_LENGTH;

pub type Key = Zeroizing<[u8; 32]>;

/// Fills with bytes from the random number generator of the operating system.
pub fn fill_random(bytes: &mut [u8]) {
    getrandom::fill(bytes).expect("the operating system has random numbers");
}

pub fn random<const N: usize>() -> Zeroizing<[u8; N]> {
    let mut bytes = Zeroizing::new([0; N]);
    fill_random(bytes.as_mut_slice());
    bytes
}

/// How much work it takes to try one password.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KdfCost {
    pub(crate) memory_kib: u32,
    pub(crate) passes: u32,
    pub(crate) lanes: u32,
}

impl KdfCost {
    /// The least a Vault is created with.
    pub const MINIMUM: Self = Self {
        memory_kib: 64 * 1024,
        passes: 3,
        lanes: 4,
    };

    /// Beyond this, a file from elsewhere could bring the app to a halt.
    const MAXIMUM: Self = Self {
        memory_kib: 1024 * 1024,
        passes: 64,
        lanes: 16,
    };

    /// The cost with which this device needs about a second per password, or
    /// less if it is so fast that it reaches the limit on passes.
    pub fn calibrate() -> Self {
        const TARGET: Duration = Duration::from_secs(1);
        let start = Instant::now();
        if key_from_password(b"calibration", &[0; SALT_LENGTH], Self::MINIMUM).is_err() {
            return Self::MINIMUM;
        }
        let time_per_pass = start.elapsed() / Self::MINIMUM.passes;
        let passes = TARGET.div_duration_f64(time_per_pass) as u32;
        Self {
            passes: passes.clamp(Self::MINIMUM.passes, Self::MAXIMUM.passes),
            ..Self::MINIMUM
        }
    }

    /// Whether Argon2id takes these values and they stay within `MAXIMUM`. Has
    /// to be asked before a cost from a file is used.
    pub(crate) fn is_acceptable(self) -> bool {
        self.memory_kib <= Self::MAXIMUM.memory_kib
            && self.passes <= Self::MAXIMUM.passes
            && self.lanes <= Self::MAXIMUM.lanes
            && self.params().is_ok()
    }

    pub(crate) fn to_bytes(self) -> Vec<u8> {
        [self.memory_kib, self.passes, self.lanes]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect()
    }

    fn params(self) -> argon2::Result<Params> {
        Params::new(self.memory_kib, self.passes, self.lanes, Some(32))
    }
}

/// The key that opens the envelope of a password. Fails only if the memory for
/// it is not available.
pub fn key_from_password(
    password: &[u8],
    salt: &[u8; SALT_LENGTH],
    cost: KdfCost,
) -> io::Result<Key> {
    let params = cost.params().map_err(io::Error::other)?;
    let mut memory = Zeroizing::new(Vec::new());
    memory.try_reserve_exact(params.block_count())?;
    memory.resize(params.block_count(), Block::new());
    let mut key = Key::default();
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into_with_memory(password, salt, key.as_mut_slice(), memory.as_mut_slice())
        .map_err(io::Error::other)?;
    Ok(key)
}

/// The key that opens the envelope of the Recovery Code. The code is random
/// enough that guessing it needs no slowing down.
pub fn key_from_recovery_code(code: &RecoveryCode, salt: &[u8; SALT_LENGTH]) -> Key {
    derive(code.as_bytes(), Some(salt), "cryterm recovery code")
}

/// For the envelope that a device opens after signing in.
pub fn key_from_unlock_secret(secret: &UnlockSecret) -> Key {
    derive(secret.expose(), None, "cryterm unlock secret")
}

/// What proves to the Sync Server that somebody knows the code. It opens nothing.
pub fn recovery_proof(code: &RecoveryCode, vault_id: VaultId) -> RecoveryProof {
    let proof = derive(code.as_bytes(), Some(&vault_id.0), "cryterm recovery proof");
    RecoveryProof::new(*proof)
}

/// For the form of the Vault that goes to the Sync Server.
pub fn sealed_vault_key(key: &VaultKey) -> Key {
    derive(key.as_bytes(), None, "cryterm sealed vault")
}

/// The key for the content of the file.
pub fn contents_key(key: &VaultKey) -> Key {
    derive(key.as_bytes(), None, "cryterm contents")
}

/// For the files of the open tabs.
pub fn open_tabs_key(key: &VaultKey) -> Key {
    derive(key.as_bytes(), None, "cryterm open tabs")
}

fn secrets_key(key: &VaultKey) -> Key {
    derive(key.as_bytes(), None, "cryterm sealed secret")
}

fn derive(secret: &[u8], salt: Option<&[u8]>, purpose: &str) -> Key {
    let mut key = Key::default();
    Hkdf::<Sha256>::new(salt, secret)
        .expand(purpose.as_bytes(), key.as_mut_slice())
        .expect("HKDF gives up to 8160 bytes");
    key
}

/// Encrypts with a new nonce, which comes first in the result. Decrypting needs
/// the same `context`, which is not part of the result.
pub fn encrypt(key: &Key, context: &[u8], plaintext: &[u8]) -> Vec<u8> {
    let nonce = random::<NONCE_LENGTH>();
    let ciphertext = XChaCha20Poly1305::new((&**key).into())
        .encrypt(
            &XNonce::from(*nonce),
            Payload {
                msg: plaintext,
                aad: context,
            },
        )
        .expect("the text is far below the limit of 256 GiB");
    [nonce.as_slice(), &ciphertext].concat()
}

/// `None` if the key or the context is another one, or the data was changed.
pub fn decrypt(key: &Key, context: &[u8], encrypted: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let (nonce, ciphertext) = encrypted.split_first_chunk::<NONCE_LENGTH>()?;
    XChaCha20Poly1305::new((&**key).into())
        .decrypt(
            &XNonce::from(*nonce),
            Payload {
                msg: ciphertext,
                aad: context,
            },
        )
        .ok()
        .map(Zeroizing::new)
}

/// A private key or password, encrypted on its own, so that an open Vault does
/// not hold it readable in memory. Only the Vault that sealed it opens it.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SealedSecret(#[serde(with = "hex")] Vec<u8>);

impl SealedSecret {
    pub(crate) fn seal(key: &VaultKey, secret: &SecretText) -> Self {
        Self(encrypt(&secrets_key(key), &[], secret.as_str().as_bytes()))
    }

    pub(crate) fn unseal(&self, key: &VaultKey) -> Option<SecretText> {
        let mut bytes = decrypt(&secrets_key(key), &[], &self.0)?;
        String::from_utf8(std::mem::take(&mut *bytes))
            .ok()
            .map(SecretText::new)
    }

    /// Whether both hold the same secret. The same one looks different each time
    /// it is sealed.
    pub(crate) fn holds_same(&self, other: &Self, key: &VaultKey) -> bool {
        self == other
            || match (self.unseal(key), other.unseal(key)) {
                (Some(own), Some(other)) => own.as_str() == other.as_str(),
                _ => false,
            }
    }
}

hide_in_debug!(SealedSecret);
