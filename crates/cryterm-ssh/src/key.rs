use std::{io, path::Path};

pub use russh::keys::PrivateKey;
use russh::keys::{Algorithm, ssh_key};

/// Why a file cannot be used as a private key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum KeyError {
    #[error("the file does not exist")]
    NotFound,
    #[error("the file cannot be read")]
    Unreadable,
    #[error("the key is protected with a passphrase, which CryTerm does not support yet")]
    Encrypted,
    #[error("the file is not an Ed25519, ECDSA or RSA private key in OpenSSH format")]
    Unsupported,
}

/// Reads a private key in OpenSSH format.
pub fn load_private_key(path: &Path) -> Result<PrivateKey, KeyError> {
    let key = PrivateKey::read_openssh_file(path).map_err(|error| match error {
        ssh_key::Error::Io(io::ErrorKind::NotFound) => KeyError::NotFound,
        // Not even text.
        ssh_key::Error::Io(io::ErrorKind::InvalidData) => KeyError::Unsupported,
        ssh_key::Error::Io(_) => KeyError::Unreadable,
        _ => KeyError::Unsupported,
    })?;
    if key.is_encrypted() {
        return Err(KeyError::Encrypted);
    }
    match key.algorithm() {
        Algorithm::Ed25519 | Algorithm::Ecdsa { .. } | Algorithm::Rsa { .. } => Ok(key),
        _ => Err(KeyError::Unsupported),
    }
}
