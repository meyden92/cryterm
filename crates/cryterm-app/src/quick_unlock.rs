use std::{
    fs, io,
    path::Path,
    sync::{Arc, mpsc},
    thread,
};

pub use cryterm_quick_unlock::{Availability, QuickUnlockError};
use cryterm_vault::{Vault, VaultError, VaultId, VaultKey};
use gpui_kit::{App, Global};
use tokio::sync::oneshot;

/// Ends the sentence of the system that says what CryTerm is trying to do.
const REASON: &str = "unlock your vault";

/// In the folder of the Vault: its ID as text, and right behind it the envelope.
const FILE_NAME: &str = "quick-unlock";
/// Far more than an envelope takes.
const MAX_FILE_LENGTH: u64 = 64 * 1024;

/// The fingerprint or face check of the system, which guards the key of a Vault.
pub trait QuickUnlock: Send + Sync {
    /// Whether the other two can work now. Asks the user nothing.
    fn availability(&self) -> Availability;

    /// Seals the key in an envelope that is no secret. Asks the user nothing.
    fn seal(&self, key: &VaultKey) -> Result<Vec<u8>, QuickUnlockError>;

    /// Asks the user, and blocks until they have answered.
    fn open(&self, envelope: &[u8]) -> Result<VaultKey, QuickUnlockError>;
}

struct Question {
    envelope: Vec<u8>,
    answer: oneshot::Sender<Result<VaultKey, QuickUnlockError>>,
}

/// The access of the app to [`QuickUnlock`]. Without this global there is none.
pub struct QuickUnlocker {
    system: Arc<dyn QuickUnlock>,
    questions: mpsc::Sender<Question>,
}

impl Global for QuickUnlocker {}

impl QuickUnlocker {
    /// The questions to the user get a thread of their own, one after the other.
    /// Nothing waits for it, not even quitting.
    pub fn new(system: Arc<dyn QuickUnlock>) -> Self {
        let (questions, waiting) = mpsc::channel::<Question>();
        let asked = system.clone();
        thread::spawn(move || {
            for Question { envelope, answer } in waiting {
                // Nobody may want to know any more once the one before is answered.
                if !answer.is_closed() {
                    let _ = answer.send(asked.open(&envelope));
                }
            }
        });
        Self { system, questions }
    }

    pub(crate) fn system(cx: &App) -> Option<Arc<dyn QuickUnlock>> {
        Some(cx.try_global::<Self>()?.system.clone())
    }

    /// Asks the user. Dropping the answer does not close the dialog of the system.
    pub(crate) fn open(
        &self,
        envelope: Vec<u8>,
    ) -> oneshot::Receiver<Result<VaultKey, QuickUnlockError>> {
        let (answer, answered) = oneshot::channel();
        // If this fails, so does the answer.
        let _ = self.questions.send(Question { envelope, answer });
        answered
    }
}

/// The one of this system. Only the `cryterm` binary may use it.
pub struct SystemQuickUnlock;

impl QuickUnlock for SystemQuickUnlock {
    fn availability(&self) -> Availability {
        cryterm_quick_unlock::availability()
    }

    fn seal(&self, key: &VaultKey) -> Result<Vec<u8>, QuickUnlockError> {
        cryterm_quick_unlock::seal(key.as_bytes())
    }

    fn open(&self, envelope: &[u8]) -> Result<VaultKey, QuickUnlockError> {
        let key = cryterm_quick_unlock::open(envelope, REASON)?;
        Ok(VaultKey::from_bytes(&key))
    }
}

/// `None` unless the file is there, can be read and belongs to this Vault.
pub(crate) fn read_envelope(dir: &Path, vault: VaultId) -> Option<Vec<u8>> {
    let path = dir.join(FILE_NAME);
    let metadata = fs::metadata(&path).ok()?;
    // Reading a pipe could take forever.
    if !metadata.is_file() || metadata.len() > MAX_FILE_LENGTH {
        return None;
    }
    let file = fs::read(path).ok()?;
    let envelope = file.strip_prefix(vault.to_string().as_bytes())?;
    Some(envelope.to_vec())
}

pub(crate) fn write_envelope(vault: &Vault, envelope: &[u8]) -> Result<(), VaultError> {
    let file = [vault.id().to_string().as_bytes(), envelope].concat();
    vault.write_beside(FILE_NAME, &file)
}

pub(crate) fn delete_envelope(dir: &Path) -> io::Result<()> {
    match fs::remove_file(dir.join(FILE_NAME)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}
