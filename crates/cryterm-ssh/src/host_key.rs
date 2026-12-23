use russh::keys::{Algorithm, HashAlg, PublicKey};
use tokio::sync::oneshot;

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

    /// The name of the key type in SSH, like `ssh-ed25519`.
    pub fn key_type(&self) -> &str {
        self.algorithm.as_str()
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
