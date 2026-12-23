use std::{
    collections::HashMap,
    sync::{Arc, Condvar, Mutex},
};

use cryterm_app::{KeyStore, KeyStoreError};
use cryterm_vault::{VaultId, VaultKey};

/// Stands in for the credential store of the system. All clones are the same one.
#[derive(Clone, Default)]
pub struct TestKeyStore(Arc<Shared>);

#[derive(Default)]
struct Shared {
    content: Mutex<Content>,
    let_go: Condvar,
}

#[derive(Default)]
struct Content {
    keys: HashMap<VaultId, [u8; 32]>,
    is_missing: bool,
    refused: Vec<Access>,
    hangs: bool,
    /// The calls that have come in, also those that hang.
    calls: Vec<Access>,
    answered: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Load,
    Store,
    Delete,
}

impl TestKeyStore {
    /// The system offers none.
    pub fn missing() -> Self {
        let store = Self::default();
        store.set_missing(true);
        store
    }

    /// Whether the system offers it. Its keys stay.
    pub fn set_missing(&self, is_missing: bool) {
        self.0.content.lock().unwrap().is_missing = is_missing;
    }

    pub fn key(&self, vault: VaultId) -> Option<VaultKey> {
        let content = self.0.content.lock().unwrap();
        content.keys.get(&vault).map(VaultKey::from_bytes)
    }

    pub fn put(&self, vault: VaultId, key: &VaultKey) {
        let mut content = self.0.content.lock().unwrap();
        content.keys.insert(vault, *key.as_bytes());
    }

    pub fn is_empty(&self) -> bool {
        self.0.content.lock().unwrap().keys.is_empty()
    }

    /// From now on, it refuses exactly these.
    pub fn refuse(&self, refused: &[Access]) {
        self.0.content.lock().unwrap().refused = refused.to_vec();
    }

    /// From now on, it keeps every call waiting, or lets them go on again.
    pub fn hang(&self, hangs: bool) {
        self.0.content.lock().unwrap().hangs = hangs;
        self.0.let_go.notify_all();
    }

    pub fn calls(&self) -> Vec<Access> {
        self.0.content.lock().unwrap().calls.clone()
    }

    pub fn has_answered_all(&self) -> bool {
        let content = self.0.content.lock().unwrap();
        content.answered == content.calls.len()
    }

    fn call<R>(
        &self,
        access: Access,
        action: impl FnOnce(&mut HashMap<VaultId, [u8; 32]>) -> R,
    ) -> Result<R, KeyStoreError> {
        let mut content = self.0.content.lock().unwrap();
        content.calls.push(access);
        let mut content = self
            .0
            .let_go
            .wait_while(content, |content| content.hangs)
            .unwrap();
        content.answered += 1;
        if content.is_missing {
            return Err(KeyStoreError::Missing);
        }
        match content.refused.contains(&access) {
            true => Err(KeyStoreError::Refused),
            false => Ok(action(&mut content.keys)),
        }
    }
}

impl KeyStore for TestKeyStore {
    fn check(&mut self) -> Result<(), KeyStoreError> {
        match self.0.content.lock().unwrap().is_missing {
            true => Err(KeyStoreError::Missing),
            false => Ok(()),
        }
    }

    fn load(&mut self, vault: VaultId) -> Result<Option<VaultKey>, KeyStoreError> {
        self.call(Access::Load, |keys| {
            keys.get(&vault).map(VaultKey::from_bytes)
        })
    }

    fn store(&mut self, vault: VaultId, key: &VaultKey) -> Result<(), KeyStoreError> {
        let key = *key.as_bytes();
        self.call(Access::Store, |keys| {
            keys.insert(vault, key);
        })
    }

    fn delete(&mut self, vault: VaultId) -> Result<(), KeyStoreError> {
        self.call(Access::Delete, |keys| {
            keys.remove(&vault);
        })
    }
}
