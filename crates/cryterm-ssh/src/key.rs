use std::{
    io::{self, Write},
    path::Path,
};

use getrandom::{SysRng, rand_core::UnwrapErr};
use russh::keys::Algorithm;
pub use russh::keys::PrivateKey;
use ssh_key::{Cipher, LineEnding};
use tempfile::NamedTempFile;
use zeroize::Zeroizing;

use crate::file;

/// The largest RSA keys take about 13 KB.
const MAX_KEY_SIZE: usize = 1024 * 1024;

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
    #[error("this is not an Ed25519, ECDSA or RSA private key in OpenSSH format")]
    Unsupported,
}

/// Reads a private key in OpenSSH format that has no passphrase.
pub fn load_private_key(path: &Path) -> Result<PrivateKey, KeyError> {
    let content = file::read(path, MAX_KEY_SIZE).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => KeyError::NotFound,
        io::ErrorKind::FileTooLarge => KeyError::Unsupported,
        _ => KeyError::Unreadable,
    })?;
    let content = Zeroizing::new(content);
    let text = str::from_utf8(&content).map_err(|_| KeyError::Unsupported)?;
    parse_private_key(text, None)
}

/// Reads the text of a private key in OpenSSH format. A passphrase makes this
/// slow on purpose, so it does not belong on the UI thread. One that is not
/// needed is ignored.
pub fn parse_private_key(text: &str, passphrase: Option<&str>) -> Result<PrivateKey, KeyError> {
    let key = PrivateKey::from_openssh(text.trim()).map_err(|_| KeyError::Unsupported)?;
    // Known without the passphrase.
    if !is_supported(&key.algorithm()) || key.cipher() == Cipher::TdesCbc {
        return Err(KeyError::Unsupported);
    }
    if !key.is_encrypted() {
        return Ok(key);
    }
    let passphrase = passphrase.ok_or(KeyError::PassphraseNeeded)?;
    key.decrypt(passphrase)
        .map_err(|_| KeyError::WrongPassphrase)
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
    file.as_file().sync_all()?;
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
