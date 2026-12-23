use std::{fs, io, path::Path};

use getrandom::{SysRng, rand_core::UnwrapErr};
use russh::keys::Algorithm;
pub use russh::keys::PrivateKey;
use ssh_key::{Cipher, LineEnding};
use zeroize::Zeroizing;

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
    let text = fs::read_to_string(path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => KeyError::NotFound,
        // Not even text.
        io::ErrorKind::InvalidData => KeyError::Unsupported,
        _ => KeyError::Unreadable,
    })?;
    parse_private_key(&Zeroizing::new(text), None)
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

/// Whether CryTerm can use keys of this type.
fn is_supported(algorithm: &Algorithm) -> bool {
    matches!(
        algorithm,
        Algorithm::Ed25519 | Algorithm::Ecdsa { .. } | Algorithm::Rsa { .. }
    )
}
