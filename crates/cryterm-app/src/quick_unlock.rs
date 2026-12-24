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
    /// Whether the other two can work now. Asks the user nothing, but may block for
    /// as long as the system does not answer.
    fn availability(&self) -> Availability;

    /// Seals the key in an envelope that is no secret. Asks the user nothing.
    fn seal(&self, key: &VaultKey) -> Result<Vec<u8>, QuickUnlockError>;

    /// Prepares to ask the user once.
    fn question(&self) -> Arc<dyn QuickUnlockQuestion>;
}

/// A single question to the user.
pub trait QuickUnlockQuestion: Send + Sync {
    /// Asks the user, and blocks until they have answered.
    fn open(&self, envelope: &[u8]) -> Result<VaultKey, QuickUnlockError>;

    /// Closes the dialog of [`Self::open`], or keeps it from appearing at all. May
    /// block for as long as the system does not answer.
    fn withdraw(&self);
}

type Answer = oneshot::Sender<Result<VaultKey, QuickUnlockError>>;
type Question = (Arc<dyn QuickUnlockQuestion>, Vec<u8>, Answer);

/// A question that the user can still answer. Dropping it withdraws it.
pub(crate) struct Asked(Arc<dyn QuickUnlockQuestion>);

impl Drop for Asked {
    fn drop(&mut self) {
        let question = self.0.clone();
        thread::spawn(move || question.withdraw());
    }
}

/// The access of the app to [`QuickUnlock`]. Without this global there is none.
pub struct QuickUnlocker {
    system: Arc<dyn QuickUnlock>,
    questions: mpsc::Sender<Question>,
    checks: mpsc::Sender<oneshot::Sender<Availability>>,
}

impl Global for QuickUnlocker {}

impl QuickUnlocker {
    /// The questions to the user get a thread of their own, one after the other, and
    /// so do the checks whether it is available. Nothing waits for them, not even
    /// quitting.
    pub fn new(system: Arc<dyn QuickUnlock>) -> Self {
        let (questions, waiting) = mpsc::channel::<Question>();
        thread::spawn(move || {
            for (question, envelope, answer) in waiting {
                // Nobody may want to know any more once the one before is answered.
                if !answer.is_closed() {
                    let _ = answer.send(question.open(&envelope));
                }
            }
        });
        let (checks, waiting) = mpsc::channel::<oneshot::Sender<Availability>>();
        let checked = system.clone();
        thread::spawn(move || {
            for answer in waiting {
                let _ = answer.send(checked.availability());
            }
        });
        Self {
            system,
            questions,
            checks,
        }
    }

    pub(crate) fn system(cx: &App) -> Option<Arc<dyn QuickUnlock>> {
        Some(cx.try_global::<Self>()?.system.clone())
    }

    /// Finds out whether it can be used now.
    pub(crate) fn check(&self) -> oneshot::Receiver<Availability> {
        let (answer, answered) = oneshot::channel();
        // If this fails, so does the answer.
        let _ = self.checks.send(answer);
        answered
    }

    /// Asks the user.
    pub(crate) fn open(
        &self,
        envelope: Vec<u8>,
    ) -> (Asked, oneshot::Receiver<Result<VaultKey, QuickUnlockError>>) {
        let (answer, answered) = oneshot::channel();
        let question = self.system.question();
        // If this fails, so does the answer.
        let _ = self.questions.send((question.clone(), envelope, answer));
        (Asked(question), answered)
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

    fn question(&self) -> Arc<dyn QuickUnlockQuestion> {
        Arc::new(cryterm_quick_unlock::Question::default())
    }
}

impl QuickUnlockQuestion for cryterm_quick_unlock::Question {
    fn open(&self, envelope: &[u8]) -> Result<VaultKey, QuickUnlockError> {
        let key = self.open(envelope, REASON)?;
        Ok(VaultKey::from_bytes(&key))
    }

    fn withdraw(&self) {
        self.withdraw();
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
