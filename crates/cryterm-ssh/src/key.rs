use std::{
    io::{self, Write},
    path::Path,
};

use getrandom::{SysRng, rand_core::UnwrapErr};
pub use russh::keys::PrivateKey;
use russh::keys::{Algorithm, HashAlg};
use ssh_key::{Cipher, Kdf, LineEnding};
use tempfile::NamedTempFile;
use zeroize::{Zeroize, Zeroizing};

use crate::file;

/// The largest RSA keys take about 13 KB.
const MAX_KEY_SIZE: usize = 1024 * 1024;

/// How often a passphrase is hashed. ssh-keygen does it 24 times by itself, and
/// 500 times take about 4 seconds. A file may ask for two thousand times more.
const MAX_ROUNDS: u32 = 500;

const MAX_COMMENT_CHARS: usize = 255;

/// Why a text or a file cannot be used as a private key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum KeyError {
    #[error("the file does not exist")]
    NotFound,
    #[error("the file cannot be read")]
    Unreadable,
    #[error("the key is protected with a passphrase")]
    PassphraseNeeded,
    #[error("the passphrase is wrong")]
    WrongPassphrase,
    #[error(
        "its passphrase takes too long to try; `ssh-keygen -p -a 100 -f <file>` makes it faster"
    )]
    TooManyRounds,
    #[error("this is not an Ed25519, ECDSA or RSA private key in OpenSSH format")]
    Unsupported,
}

/// Reads a private key in OpenSSH format that has no passphrase.
pub fn load_private_key(path: &Path) -> Result<PrivateKey, KeyError> {
    parse_private_key(&read_key_file(path)?, None)
}

/// Reads the text of a key file for `parse_private_key`, which can then be
/// tried with several passphrases. Refuses pipes, devices and files that are
/// too large for a key.
pub fn read_key_file(path: &Path) -> Result<Zeroizing<String>, KeyError> {
    let content = file::read(path, MAX_KEY_SIZE).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => KeyError::NotFound,
        io::ErrorKind::FileTooLarge => KeyError::Unsupported,
        _ => KeyError::Unreadable,
    })?;
    match String::from_utf8(content) {
        Ok(text) => Ok(Zeroizing::new(text)),
        Err(error) => {
            // It may be a key all the same.
            error.into_bytes().zeroize();
            Err(KeyError::Unsupported)
        }
    }
}

/// Reads the text of a private key in OpenSSH format. A passphrase makes this
/// slow on purpose, so it does not belong on the UI thread. One that is not
/// needed is ignored. The comment of the key becomes a single line of limited
/// length.
pub fn parse_private_key(text: &str, passphrase: Option<&str>) -> Result<PrivateKey, KeyError> {
    if text.len() > MAX_KEY_SIZE {
        return Err(KeyError::Unsupported);
    }
    let key = PrivateKey::from_openssh(text.trim()).map_err(|_| KeyError::Unsupported)?;
    // Known without the passphrase.
    if !is_supported(&key.algorithm()) || key.cipher() == Cipher::TdesCbc {
        return Err(KeyError::Unsupported);
    }
    if !key.is_encrypted() {
        return Ok(with_plain_comment(key));
    }
    if matches!(key.kdf(), Kdf::Bcrypt { rounds, .. } if *rounds > MAX_ROUNDS) {
        return Err(KeyError::TooManyRounds);
    }
    let passphrase = passphrase.ok_or(KeyError::PassphraseNeeded)?;
    key.decrypt(passphrase)
        .map(with_plain_comment)
        .map_err(|_| KeyError::WrongPassphrase)
}

/// The SHA-256 fingerprint of a private key in OpenSSH format, in the notation of
/// OpenSSH. The text tells it without the passphrase, but nothing proves it before
/// the key is opened.
pub fn private_key_fingerprint(text: &str) -> Option<String> {
    let key = PrivateKey::from_openssh(text.trim()).ok()?;
    Some(key.fingerprint(HashAlg::Sha256).to_string())
}

/// The file may hold any bytes there, but a line break in the public key would
/// make it two lines of `authorized_keys`.
fn with_plain_comment(mut key: PrivateKey) -> PrivateKey {
    let comment = String::from_utf8_lossy(key.comment().as_ref());
    let plain = comment.chars().take(MAX_COMMENT_CHARS);
    let plain = plain.map(|it| if it.is_control() { ' ' } else { it });
    key.set_comment(plain.collect::<String>());
    key
}

/// Makes a new Ed25519 key.
pub fn generate_private_key() -> PrivateKey {
    PrivateKey::random(&mut UnwrapErr(SysRng), Algorithm::Ed25519)
        .expect("Ed25519 keys can be made")
}

/// The key in OpenSSH format without a passphrase, which `parse_private_key`
/// reads. Whoever has this text can log in with the key.
pub fn private_key_text(key: &PrivateKey) -> Zeroizing<String> {
    key.to_openssh(LineEnding::LF)
        .expect("a key that has been read can be written")
}

/// Writes a private key to a file in OpenSSH format, encrypted if there is a
/// passphrase, which must not be empty. On macOS and Linux only the user can
/// ever read the file, on Windows the rights of the folder apply. Replaces an
/// existing file, and after an error leaves it as it was. A passphrase makes
/// this slow on purpose.
pub fn write_private_key(
    path: &Path,
    key: &PrivateKey,
    passphrase: Option<&str>,
) -> io::Result<()> {
    let text = match passphrase {
        Some(passphrase) => {
            let encrypted = key
                .encrypt(&mut SysRng, passphrase)
                .map_err(|_| io::Error::other("the key cannot be encrypted"))?;
            private_key_text(&encrypted)
        }
        None => private_key_text(key),
    };
    let folder = match path.parent() {
        Some(folder) if folder != Path::new("") => folder,
        _ => Path::new("."),
    };
    // Created with the rights 0600 and removed again unless it is persisted.
    let mut file = NamedTempFile::new_in(folder)?;
    file.write_all(text.as_bytes())?;
    // Not synced: some network drives cannot, and the key stays in the Vault.
    file.persist(path)?;
    Ok(())
}

/// Whether CryTerm can use keys of this type.
pub(crate) fn is_supported(algorithm: &Algorithm) -> bool {
    matches!(
        algorithm,
        Algorithm::Ed25519 | Algorithm::Ecdsa { .. } | Algorithm::Rsa { .. }
    )
}
