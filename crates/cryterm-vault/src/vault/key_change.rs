//! A new key for a synced Vault, so that what is written from then on is safe from
//! whoever has the former one.

use cryterm_sync_protocol::{DeviceId, KeyChange, KeyGeneration, KeyWrap, StateId, StoredVault};

use zeroize::Zeroizing;

use super::{Relation, Vault, VaultError, new_key};
use crate::{
    contents::Contents,
    file::{self, Header, Protection, SealedError},
    secret::{RecoveryCode, VaultKey},
    sync::{Device, JoinedKey, PendingKey, Removal, RemovalKind, Shared},
};

const NEW_KEY: &str = "cryterm new vault key";

/// What the Sync Server has, if this device has already had something later in common
/// with it. That is so after an old backup of the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OlderState {
    pub state: StateId,
    pub has_older_key: bool,
}

impl Vault {
    /// Asks for a new key, with a new Recovery Code. Both apply once the Sync Server has
    /// accepted them, see [`Self::prepare_key_change`]. A device that is marked as lost
    /// asks for them as well. `WrongKind` if the Vault is not synced.
    pub fn request_new_key(&mut self) -> Result<(), VaultError> {
        let sync = self.contents.sync.as_ref();
        if sync.is_some_and(|sync| sync.pending_key.is_some()) {
            // One is on its way, and the Sync Server may be about to accept it.
            return Ok(());
        }
        let (_, pending) = self.next_key()?;
        let mut contents = self.contents.clone();
        let sync = contents.sync.as_mut().ok_or(VaultError::WrongKind)?;
        sync.pending_key = Some(pending);
        self.write(self.header.clone(), self.key.clone(), contents)
    }

    pub(super) fn next_key(&self) -> Result<(JoinedKey, PendingKey), VaultError> {
        let own = self.generation().ok_or(VaultError::WrongKind)?;
        let sync = self.contents.sync.as_ref();
        let pending = sync.and_then(|sync| sync.pending_key.as_ref());
        // Above every one that the Sync Server has got before, or it could pass that off as
        // the latest.
        let last = pending.map_or(own.number, |it| it.generation.number.max(own.number));
        let next = new_key(self.id(), last + 1);
        // The same as in the attempts before: the Sync Server may still come up with one of
        // them, and then the user has to know the code.
        let recovery_code = pending.map(|pending| pending.recovery_code.clone());
        let pending = PendingKey {
            key: next.key.clone(),
            generation: next.generation,
            recovery_code: recovery_code.unwrap_or_else(RecoveryCode::random),
        };
        Ok((next, pending))
    }

    /// Whether the user has asked for a new key, or a device got the key of the last
    /// common state that counts as lost by now.
    fn needs_new_key(&self) -> bool {
        let Some(sync) = &self.contents.sync else {
            return false;
        };
        sync.pending_key.is_some() || self.has_new_loss(&self.contents.devices)
    }

    /// Whether one of these devices counts as lost that did not in the last common state.
    fn has_new_loss(&self, devices: &[Device]) -> bool {
        let sync = self.contents.sync.as_ref();
        let base = sync.and_then(|sync| sync.base.as_ref());
        base.is_some_and(|base| {
            let known = lost(&base.shared.devices);
            lost(devices).iter().any(|id| !known.contains(id))
        })
    }

    /// Whether whoever has a lost device may know the key of this state. The app never brings
    /// that about: it gives the Vault a new key together with the loss. But a changed one could
    /// mark its own device as lost, so that no other device sees a need for a new key.
    fn is_open_to_a_lost_device(&self, stored: &StoredVault, shared: &Shared) -> bool {
        if self.generation() == Some(stored.generation) {
            return self.has_new_loss(&shared.devices);
        }
        let maker = stored.wrap.as_ref().map(|wrap| wrap.sender);
        maker.is_some_and(|maker| lost(&shared.devices).contains(&maker))
    }

    /// What is here now, encrypted with another key than what the Sync Server has. `None`
    /// if it has the right one. All devices of the Vault that are not removed get the key.
    ///
    /// The Vault keeps the key it has until the Sync Server has accepted this, which
    /// [`Self::key_changed`] tells it, or else the next state in [`Self::take_over`]. Until
    /// then, every call makes a new key: others may know the one of a former call.
    pub fn prepare_key_change(
        &mut self,
        older: Option<OlderState>,
    ) -> Result<Option<KeyChange>, VaultError> {
        let needs_new_key = self.needs_new_key();
        if !needs_new_key && !older.is_some_and(|older| older.has_older_key) {
            return Ok(None);
        }
        let mut contents = self.count_push(needs_new_key)?;
        let mut shared = contents.shared();
        let sync = contents.sync.as_mut().ok_or(VaultError::WrongKind)?;
        let base = sync.base.as_ref().map(|base| base.state);
        let expected = older.map(|older| older.state).or(base);
        let expected = expected.ok_or(VaultError::WrongKind)?;
        let joined = if needs_new_key {
            let (joined, pending) = self.next_key()?;
            shared.recovery = Some(pending.recovery_code.record(&joined));
            sync.pending_key = Some(pending);
            joined
        } else {
            self.joined()?
        };
        let recovery = shared.recovery.clone().ok_or(VaultError::WrongKind)?;
        // Like everything else here, until the new key applies.
        sync.sent = Some(shared.clone());
        shared.reseal(&self.key, &joined.key)?;

        let devices = || contents.devices.iter();
        let kept = devices().filter(|device| device.removed.is_none());
        let removed = devices().filter(|device| device.removed.is_some());
        let change = KeyChange {
            expected,
            generation: joined.generation,
            sealed: file::seal_shared(&shared, &joined.key, joined.vault_id, joined.generation)?,
            // One with an unusable key cannot get anything, and has to be approved again.
            wraps: kept
                .filter_map(|device| Some((device.id, self.wrap(&joined, device)?)))
                .collect(),
            recovery_envelope: recovery.envelope,
            recovery_proof_hash: recovery.proof_hash,
            removed: removed
                .filter_map(|device| Some((device.id, self.removal_notice(device.id).ok()?)))
                .collect(),
        };
        self.write(self.header.clone(), self.key.clone(), contents)?;
        Ok(Some(change))
    }

    /// The Sync Server has accepted a change to this key. The user may have asked for another
    /// one meanwhile.
    pub fn key_changed(
        &mut self,
        generation: KeyGeneration,
        state: StateId,
    ) -> Result<(), VaultError> {
        let sync = self.contents.sync.as_ref();
        let pending = sync.and_then(|sync| sync.pending_key.as_ref());
        let Some(pending) = pending.filter(|it| it.generation == generation) else {
            return self.pushed(state);
        };
        let joined = JoinedKey {
            vault_id: self.id(),
            generation,
            key: pending.key.clone(),
        };
        let (header, contents) = self.with_key(&joined)?;
        self.settle(header, joined.key, contents, state)
    }

    pub(super) fn joined(&self) -> Result<JoinedKey, VaultError> {
        Ok(JoinedKey {
            vault_id: self.id(),
            generation: self.generation().ok_or(VaultError::WrongKind)?,
            key: self.key.clone(),
        })
    }

    fn wrap(&self, joined: &JoinedKey, device: &Device) -> Option<KeyWrap> {
        let (sender, private_key) = self.own_device()?;
        let context = file::key_context(joined.vault_id, joined.generation);
        let plaintext = Zeroizing::new([&*context, joined.key.as_bytes()].concat());
        Some(KeyWrap {
            sender,
            sealed: private_key.seal_to(&device.public_key, NEW_KEY, &plaintext)?,
        })
    }

    /// The key that another device has made. Only from one that this device knows and that
    /// has not been removed, because the Sync Server could send one of its own.
    fn unwrap(&self, wrap: &KeyWrap, generation: KeyGeneration) -> Option<VaultKey> {
        let (_, private_key) = self.own_device()?;
        let mut devices = self.contents.devices.iter();
        let sender = devices.find(|device| device.id == wrap.sender && device.removed.is_none())?;
        let plaintext = private_key.open_from(&sender.public_key, NEW_KEY, &wrap.sealed)?;
        let key = plaintext.strip_prefix(&*file::key_context(self.id(), generation))?;
        Some(VaultKey::from_bytes(key.try_into().ok()?))
    }

    /// Merges what the Sync Server has into the Vault, unless that is an older state.
    /// Then nothing changes, and it is to be replaced.
    ///
    /// If the Vault has got a new key, this device takes it over as well. `OtherKey` if
    /// it has not got it from a device it knows.
    pub fn take_over(
        &mut self,
        stored: &StoredVault,
    ) -> Result<Result<Option<OlderState>, SealedError>, VaultError> {
        let older = |has_older_key| OlderState {
            state: stored.state,
            has_older_key,
        };
        let (joined, shared) = match self.open_stored(stored) {
            Ok(Some(opened)) => opened,
            Ok(None) => return Ok(Ok(Some(older(true)))),
            Err(error) => return Ok(Err(error)),
        };
        let own = self.generation();
        let has_new_key = own != Some(joined.generation);
        if has_new_key && own.is_some_and(|own| own.number == joined.generation.number) {
            // Two devices have changed the key, and in between the server got an old backup.
            // Neither key would win over the other.
            self.request_new_key()?;
            return Ok(Ok(Some(older(true))));
        }
        let (header, mut contents) = match has_new_key {
            true => self.with_key(&joined)?,
            false => (self.header.clone(), self.contents.clone()),
        };
        if self.is_open_to_a_lost_device(stored, &shared)
            && let Some(sync) = &mut contents.sync
        {
            sync.pending_key = Some(self.next_key()?.1);
        }
        // The one here belongs to the former key, or is missing after joining once more.
        let has_new_record = has_new_key || contents.recovery.is_none();
        if has_new_record {
            contents.recovery.clone_from(&shared.recovery);
            // Of a former attempt of this device. The latest one goes on.
            let pending = contents
                .sync
                .as_ref()
                .and_then(|it| it.pending_key.as_ref());
            let code = pending.map(|pending| &pending.recovery_code);
            let is_of = |code: &&RecoveryCode| {
                let record = shared.recovery.as_ref();
                record.is_some_and(|record| code.proof_hash(joined.vault_id) == record.proof_hash)
            };
            if let Some(code) = code.filter(is_of).cloned() {
                contents.unconfirmed_recovery_code = Some(code);
            }
        }
        if self.relation(&shared) == Relation::Ancestor {
            if has_new_record {
                self.write(header, joined.key, contents)?;
            }
            return Ok(Ok(Some(older(false))));
        }
        match self.merge(header, joined.key, contents, stored.state, shared) {
            Ok(()) => Ok(Ok(None)),
            // Not of the file here, but of what has come.
            Err(VaultError::Damaged) => Ok(Err(SealedError::Damaged)),
            Err(error) => Err(error),
        }
    }

    /// `None` if it has an earlier key than this Vault, or one as late while this device is
    /// about to make the next. Whoever got only that one could have written it.
    fn open_stored(
        &self,
        stored: &StoredVault,
    ) -> Result<Option<(JoinedKey, Shared)>, SealedError> {
        file::check_version(stored)?;
        let own = self.joined().map_err(|_| SealedError::OtherKey)?;
        if stored.vault_id != own.vault_id {
            return Err(SealedError::OtherKey);
        }
        let generation = stored.generation;
        let sync = self.contents.sync.as_ref();
        // Otherwise the Sync Server could bring about a new key with a number alone.
        let is_next_coming = sync.is_some_and(|sync| sync.pending_key.is_some());
        let is_earlier = generation.number < own.generation.number
            || generation.number == own.generation.number && is_next_coming;
        let key = if generation == own.generation {
            Some(own.key)
        } else if is_earlier {
            return Ok(None);
        } else {
            // Also one that this device has made, if the answer was lost.
            let wrap = stored.wrap.as_ref();
            wrap.and_then(|wrap| self.unwrap(wrap, generation))
        };
        let joined = JoinedKey {
            vault_id: own.vault_id,
            generation,
            key: key.ok_or(SealedError::OtherKey)?,
        };
        let shared = file::open_shared(stored, &joined.key, joined.vault_id, generation)?;
        Ok(Some((joined, shared)))
    }

    /// What is here, sealed with another key of the same Vault. If this device has made it,
    /// the user gets to see the Recovery Code.
    fn with_key(&self, joined: &JoinedKey) -> Result<(Header, Contents), VaultError> {
        let Protection::SignIn { server, device } = self.protection() else {
            return Err(VaultError::WrongKind);
        };
        let mut contents = self.contents.clone();
        contents.reseal(&self.key, &joined.key)?;
        let sync = contents.sync.as_mut().ok_or(VaultError::WrongKind)?;
        let header = Header::for_synced_vault(joined, server, device, &sync.unlock_secret);
        let is_own = |pending: &mut PendingKey| pending.generation == joined.generation;
        let made_here = sync.pending_key.take_if(is_own);
        // An earlier one is of no use any more.
        contents.unconfirmed_recovery_code = made_here.map(|pending| pending.recovery_code);
        Ok((header, contents))
    }
}

fn lost(devices: &[Device]) -> Vec<DeviceId> {
    let lost = devices.iter().filter(|device| {
        let kind = device.removed.map(|Removal { kind, .. }| kind);
        kind == Some(RemovalKind::Lost)
    });
    lost.map(|device| device.id).collect()
}
