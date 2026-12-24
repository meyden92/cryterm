use std::{sync::mpsc, thread};

use cryterm_vault::{SecretText, VaultId, VaultKey};
use gpui_kit::{App, Global};
use keyring::Entry;
use tokio::sync::oneshot;

use crate::background::Unfinished;

/// The name of the entries in the store of the system. The account is the ID of
/// the Vault.
const SERVICE: &str = "CryTerm";

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum KeyStoreError {
    #[error("this system has no credential store")]
    Missing,
    #[error("the credential store has refused")]
    Refused,
    #[error("the credential store does not answer")]
    NoAnswer,
}

/// Where the key of a Vault stays that is kept open across restarts. Every call
/// may block for as long as the system asks the user, or forever.
pub trait KeyStore: Send {
    /// Whether there is one at all. Asks the user nothing.
    fn check(&mut self) -> Result<(), KeyStoreError>;

    /// `None` if it has no key of this Vault.
    fn load(&mut self, vault: VaultId) -> Result<Option<VaultKey>, KeyStoreError>;

    /// Replaces the key of this Vault that is already there.
    fn store(&mut self, vault: VaultId, key: &VaultKey) -> Result<(), KeyStoreError>;

    /// Succeeds as well if it has no key of this Vault.
    fn delete(&mut self, vault: VaultId) -> Result<(), KeyStoreError>;
}

type Request = Box<dyn FnOnce(&mut dyn KeyStore) + Send>;

/// Fails if the thread of the store has ended.
pub(crate) type Answer<T> = oneshot::Receiver<Result<T, KeyStoreError>>;

/// The access of the app to its [`KeyStore`]. Without this global there is none.
///
/// The store answers on a thread of its own, one request after the other, so that
/// it keeps nobody else waiting and the last request decides what is in it.
pub struct StoredKeys(mpsc::Sender<Request>);

impl Global for StoredKeys {}

impl StoredKeys {
    pub fn new(mut store: Box<dyn KeyStore>) -> Self {
        let (requests, waiting) = mpsc::channel::<Request>();
        thread::spawn(move || {
            for request in waiting {
                request(&mut *store);
            }
        });
        Self(requests)
    }

    pub(crate) fn check(&self) -> Answer<()> {
        self.request(None, |store| store.check())
    }

    pub(crate) fn load(&self, vault: VaultId) -> Answer<Option<VaultKey>> {
        self.request(None, move |store| store.load(vault))
    }

    /// Quitting waits for it. `None` without a store.
    pub(crate) fn store(vault: VaultId, key: VaultKey, cx: &mut App) -> Option<Answer<()>> {
        Self::change(move |store| store.store(vault, &key), cx)
    }

    /// Quitting waits for it. `None` without a store.
    pub(crate) fn delete(vault: VaultId, cx: &mut App) -> Option<Answer<()>> {
        Self::change(move |store| store.delete(vault), cx)
    }

    fn change(
        call: impl FnOnce(&mut dyn KeyStore) -> Result<(), KeyStoreError> + Send + 'static,
        cx: &mut App,
    ) -> Option<Answer<()>> {
        let unfinished = Unfinished::new(cx);
        let stored_keys = cx.try_global::<Self>()?;
        Some(stored_keys.request(Some(unfinished), call))
    }

    fn request<T: Send + 'static>(
        &self,
        unfinished: Option<Unfinished>,
        call: impl FnOnce(&mut dyn KeyStore) -> Result<T, KeyStoreError> + Send + 'static,
    ) -> Answer<T> {
        let (answer, answered) = oneshot::channel();
        let request: Request = Box::new(move |store| {
            // Fails when nobody waits for it any more.
            let _ = answer.send(call(store));
            drop(unfinished);
        });
        // If this fails, so does the answer.
        let _ = self.0.send(request);
        answered
    }
}

/// The store of the system: the login keychain on macOS, the Credential Manager on
/// Windows, the Secret Service on Linux. Only the `cryterm` binary may use it.
pub struct CredentialStore;

impl CredentialStore {
    #[cfg(not(windows))]
    fn entry(vault: VaultId) -> keyring::Result<Entry> {
        Entry::new(SERVICE, &vault.to_string())
    }

    /// By default Windows would take the entry along to the other computers of a
    /// user with a roaming profile.
    #[cfg(windows)]
    fn entry(vault: VaultId) -> keyring::Result<Entry> {
        if Entry::store_status().is_err() {
            return Err(keyring::Error::NoDefaultStore);
        }
        let modifiers = std::collections::HashMap::from([("persistence", "local")]);
        let account = vault.to_string();
        let inner = keyring_core::Entry::new_with_modifiers(SERVICE, &account, &modifiers)?;
        Ok(Entry { inner })
    }
}

impl KeyStore for CredentialStore {
    fn check(&mut self) -> Result<(), KeyStoreError> {
        match Entry::store_status() {
            Ok(()) => Ok(()),
            Err(error) => {
                tracing::warn!("this system has no usable credential store: {error}");
                Err(KeyStoreError::Missing)
            }
        }
    }

    fn load(&mut self, vault: VaultId) -> Result<Option<VaultKey>, KeyStoreError> {
        let text = match Self::entry(vault).and_then(|entry| entry.get_password()) {
            Ok(text) => SecretText::new(text),
            Err(keyring::Error::NoEntry) => return Ok(None),
            Err(error) => return Err(told(error)),
        };
        match VaultKey::from_hex(&text) {
            Some(key) => Ok(Some(key)),
            None => {
                tracing::warn!("the entry in the credential store is not a key");
                Err(KeyStoreError::Refused)
            }
        }
    }

    /// As text, because KDE Wallet takes nothing else.
    fn store(&mut self, vault: VaultId, key: &VaultKey) -> Result<(), KeyStoreError> {
        Self::entry(vault)
            .and_then(|entry| entry.set_password(key.to_hex().as_str()))
            .map_err(told)
    }

    fn delete(&mut self, vault: VaultId) -> Result<(), KeyStoreError> {
        match Self::entry(vault).and_then(|entry| entry.delete_credential()) {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(told(error)),
        }
    }
}

/// Writes the reason to the log. Its `Debug` could show what is in the entry.
fn told(error: keyring::Error) -> KeyStoreError {
    if matches!(error, keyring::Error::NoDefaultStore) {
        return KeyStoreError::Missing;
    }
    tracing::warn!("the credential store has refused: {error}");
    KeyStoreError::Refused
}
