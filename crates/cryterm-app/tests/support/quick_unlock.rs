use std::{
    collections::HashMap,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use cryterm_app::{Availability, QuickUnlock, QuickUnlockError, QuickUnlockQuestion};
use cryterm_vault::{Vault, VaultKey};

/// Tells the envelopes of all devices apart.
static NEXT_ENVELOPE: AtomicUsize = AtomicUsize::new(0);

/// Stands in for the fingerprint check of one device. Every question waits until
/// the test answers it, also if it is withdrawn, unless the test has it closed then.
/// All clones are the same one.
#[derive(Clone, Default)]
pub struct TestQuickUnlock(Arc<Shared>);

#[derive(Default)]
struct Shared {
    content: Mutex<Content>,
    changed: Condvar,
}

#[derive(Default)]
struct Content {
    /// `None` if it works.
    availability: Option<Availability>,
    /// Whether the check for it gets no answer.
    hangs: bool,
    closes_withdrawn: bool,
    seal_error: Option<QuickUnlockError>,
    keys: HashMap<Vec<u8>, [u8; 32]>,
    questions: usize,
    answered: usize,
    /// What the user has just done in the dialog.
    reply: Option<Result<(), QuickUnlockError>>,
}

impl TestQuickUnlock {
    /// Puts the key of the Vault beside it, as switching on does.
    pub fn switch_on(&self, vault: &Vault) {
        let mut file = vault.id().to_string().into_bytes();
        file.extend(self.seal(vault.key()).unwrap());
        vault.write_beside("quick-unlock", &file).unwrap();
    }

    pub fn set_availability(&self, availability: Availability) {
        self.0.content.lock().unwrap().availability = Some(availability);
    }

    /// From now on, it keeps every check of the availability waiting, or lets them go on
    /// again.
    pub fn hang(&self, hangs: bool) {
        self.0.content.lock().unwrap().hangs = hangs;
        self.0.changed.notify_all();
    }

    /// From now on, the dialog of a withdrawn question closes, like the real one.
    pub fn close_withdrawn(&self) {
        self.0.content.lock().unwrap().closes_withdrawn = true;
    }

    /// From now on, it seals nothing.
    pub fn refuse_to_seal(&self, error: QuickUnlockError) {
        self.0.content.lock().unwrap().seal_error = Some(error);
    }

    /// How often it has asked the user.
    pub fn questions(&self) -> usize {
        self.0.content.lock().unwrap().questions
    }

    pub fn is_asking(&self) -> bool {
        let content = self.0.content.lock().unwrap();
        content.questions > content.answered
    }

    /// The user puts the right finger on the sensor.
    #[track_caller]
    pub fn confirm(&self) {
        self.reply(Ok(()));
    }

    /// The dialog ends with this error.
    #[track_caller]
    pub fn refuse(&self, error: QuickUnlockError) {
        self.reply(Err(error));
    }

    #[track_caller]
    fn reply(&self, reply: Result<(), QuickUnlockError>) {
        assert!(self.is_asking(), "no dialog is open");
        let mut content = self.0.content.lock().unwrap();
        content.reply = Some(reply);
        self.0.changed.notify_all();
        drop(
            self.0
                .changed
                .wait_while(content, |content| content.reply.is_some())
                .unwrap(),
        );
    }
}

impl QuickUnlock for TestQuickUnlock {
    fn availability(&self) -> Availability {
        let content = self.0.content.lock().unwrap();
        let content = self
            .0
            .changed
            .wait_while(content, |content| content.hangs)
            .unwrap();
        content.availability.unwrap_or(Availability::Available)
    }

    fn seal(&self, key: &VaultKey) -> Result<Vec<u8>, QuickUnlockError> {
        let mut content = self.0.content.lock().unwrap();
        if let Some(error) = &content.seal_error {
            return Err(error.clone());
        }
        let number = NEXT_ENVELOPE.fetch_add(1, Ordering::Relaxed);
        let envelope = format!("envelope {number}").into_bytes();
        content.keys.insert(envelope.clone(), *key.as_bytes());
        Ok(envelope)
    }

    fn question(&self) -> Arc<dyn QuickUnlockQuestion> {
        Arc::new(TestQuestion {
            system: self.clone(),
            is_withdrawn: AtomicBool::new(false),
        })
    }
}

struct TestQuestion {
    system: TestQuickUnlock,
    is_withdrawn: AtomicBool,
}

impl TestQuestion {
    fn is_closed(&self, content: &Content) -> bool {
        content.closes_withdrawn && self.is_withdrawn.load(Ordering::Relaxed)
    }
}

impl QuickUnlockQuestion for TestQuestion {
    fn open(&self, envelope: &[u8]) -> Result<VaultKey, QuickUnlockError> {
        let shared = &self.system.0;
        let mut content = shared.content.lock().unwrap();
        // Without a dialog, like the real one.
        let Some(key) = content.keys.get(envelope).map(VaultKey::from_bytes) else {
            return Err(QuickUnlockError::Invalidated);
        };
        content.questions += 1;
        let mut content = shared
            .changed
            .wait_while(content, |content| {
                content.reply.is_none() && !self.is_closed(content)
            })
            .unwrap();
        content.answered += 1;
        let reply = content.reply.take();
        shared.changed.notify_all();
        reply.unwrap_or(Err(QuickUnlockError::Cancelled))?;
        Ok(key)
    }

    fn withdraw(&self) {
        let _content = self.system.0.content.lock().unwrap();
        self.is_withdrawn.store(true, Ordering::Relaxed);
        self.system.0.changed.notify_all();
    }
}
