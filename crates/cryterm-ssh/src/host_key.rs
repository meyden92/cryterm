use russh::keys::{Algorithm, HashAlg, PublicKey};
use tokio::sync::oneshot;

use crate::key::is_supported;

/// The text is no host key, or one of a type that CryTerm does not use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("this is not an Ed25519, ECDSA or RSA host key in OpenSSH format")]
pub struct UnusableHostKey;

/// The public key a Host proves its identity with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostKey {
    key: PublicKey,
    algorithm: Algorithm,
}

impl HostKey {
    pub(crate) fn new(key: PublicKey) -> Self {
        Self {
            algorithm: key.algorithm(),
            // Without the comment, which would make the same key another one.
            key: key.key_data().clone().into(),
        }
    }

    /// Reads what [`Self::to_openssh`] writes. A comment behind it is left out.
    pub fn from_openssh(text: &str) -> Result<Self, UnusableHostKey> {
        let key = PublicKey::from_openssh(text).map_err(|_| UnusableHostKey)?;
        match is_supported(&key.algorithm()) {
            true => Ok(Self::new(key)),
            false => Err(UnusableHostKey),
        }
    }

    /// One line with the type and the key, as in the files of OpenSSH.
    pub fn to_openssh(&self) -> String {
        let text = self.key.to_openssh();
        text.expect("a key that has been read can be written")
    }

    /// The name of the key type in SSH, like `ssh-ed25519`.
    pub fn key_type(&self) -> &str {
        self.algorithm.as_str()
    }

    /// An RSA key can sign with several algorithms, which differ in the hash.
    pub(crate) fn can_sign_with(&self, algorithm: &Algorithm) -> bool {
        match algorithm {
            Algorithm::Rsa { .. } => matches!(self.algorithm, Algorithm::Rsa { .. }),
            algorithm => self.algorithm == *algorithm,
        }
    }

    /// The SHA-256 fingerprint in the notation of OpenSSH.
    pub fn fingerprint(&self) -> String {
        self.key.fingerprint(HashAlg::Sha256).to_string()
    }
}

/// Asks whether to trust a Host. Dropping it means no.
#[derive(Debug)]
pub struct HostKeyPrompt {
    host_key: HostKey,
    answer: oneshot::Sender<bool>,
}

impl HostKeyPrompt {
    /// The prompt, and the place where its answer arrives.
    pub(crate) fn new(host_key: HostKey) -> (Self, oneshot::Receiver<bool>) {
        let (answer, receiver) = oneshot::channel();
        (Self { host_key, answer }, receiver)
    }

    pub fn host_key(&self) -> &HostKey {
        &self.host_key
    }

    pub fn accept(self) {
        // Fails when the session is over by now.
        let _ = self.answer.send(true);
    }

    pub fn reject(self) {
        let _ = self.answer.send(false);
    }
}
