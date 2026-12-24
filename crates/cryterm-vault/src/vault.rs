mod key_change;

use std::{
    collections::HashSet,
    fs::File,
    io, mem,
    path::{Path, PathBuf},
    time::SystemTime,
};

use cryterm_sync_protocol::{
    Blob, DeviceId, DeviceToken, KeyGeneration, NewVault, Push, StateId, StoredVault, UnlockSecret,
    VaultId,
};

use crate::{
    backup::{Backup, PreparedBackup},
    contents::{Contents, KeyId},
    crypto::{KdfCost, SealedSecret, random},
    device_key::DevicePrivateKey,
    file::{self, Header, Protection, SealedError, VaultFile},
    folder, hide_in_debug,
    secret::{Password, RecoveryCode, SecretText, VaultKey},
    sync::{Base, Device, DeviceKeys, JoinSync, JoinedKey, RemovalKind, Shared, SyncRecord},
};

pub use key_change::OlderState;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum VaultError {
    /// There is no Vault or Backup, or no key with the ID that was asked for.
    #[error("there is no vault or backup, or no such key in it")]
    Missing,
    #[error("the vault is already open in another CryTerm")]
    InUse,
    #[error("the password, recovery code or key is not the right one")]
    WrongSecret,
    #[error("the vault or backup is damaged")]
    Damaged,
    /// A Backup where a Vault is needed, or the other way round, or a Vault
    /// without a Master Password where one with it is needed.
    #[error("the file is a vault instead of a backup or the other way round, or has no password")]
    WrongKind,
    #[error("the vault or backup was written by a newer version of CryTerm")]
    NewerVersion,
    #[error("the vault or backup cannot be read: {0}")]
    Unreadable(io::ErrorKind),
    #[error("the vault or backup cannot be written: {0}")]
    NotWritten(io::ErrorKind),
    #[error("the vault is too large for the sync server")]
    TooLargeToSync,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VaultStatus {
    Missing,
    Present {
        /// Stays the same when the Master Password changes.
        id: VaultId,
        protection: Protection,
    },
}

/// Whether there is a Vault in this folder. Opens nothing.
pub fn status(dir: &Path) -> Result<VaultStatus, VaultError> {
    match folder::read(dir) {
        Ok(file) => Ok(VaultStatus::Present {
            id: file.header.vault_id,
            protection: file.header.protection(),
        }),
        Err(VaultError::Missing) => Ok(VaultStatus::Missing),
        Err(error) => Err(error),
    }
}

/// Deletes the Vault in this folder without opening it, and everything that is
/// kept beside it. `InUse` as long as somebody has it open, also this app. If
/// something cannot be deleted, the Vault is still there.
pub fn delete(dir: &Path) -> Result<(), VaultError> {
    let _lock = folder::lock(dir)?;
    folder::delete(dir).map_err(not_written)
}

/// The open Vault.
pub struct Vault {
    dir: PathBuf,
    header: Header,
    key: VaultKey,
    contents: Contents,
    /// Whether the file still has an older version of the format. The first
    /// change converts it, and keeps the old file until the new one has been
    /// opened.
    is_old_version: bool,
    /// Released when the Vault is dropped.
    _lock: File,
}

/// How a state of the Sync Server relates to the last one that this device had in
/// common with it. How often each device had sent tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relation {
    /// It builds on that one, or is the same.
    Successor,
    /// It is older, such as from a restored backup of the server.
    Ancestor,
    /// Other devices have gone on from an older state, or there is no common one.
    Parallel,
}

impl Vault {
    /// Creates an empty Vault, and the folder if it is missing. Never replaces
    /// a Vault: that is `NotWritten` with `AlreadyExists`.
    pub fn create(
        dir: &Path,
        password: &Password,
        cost: KdfCost,
    ) -> Result<(Self, RecoveryCode), VaultError> {
        let lock = lock_without_vault(dir)?;
        Self::write_new(dir, lock, password, cost, folder::write, |_| {
            Ok(Contents::empty())
        })
    }

    /// Creates a Vault with the contents of a Backup, but with an ID, a
    /// Recovery Code and settings of its own. Like [`Vault::create`], it never
    /// replaces a Vault.
    pub fn create_from_backup(
        dir: &Path,
        backup: Backup,
        password: &Password,
        cost: KdfCost,
    ) -> Result<(Self, RecoveryCode), VaultError> {
        let lock = lock_without_vault(dir)?;
        Self::write_new(dir, lock, password, cost, folder::write, |key| {
            backup.into_contents(key, Contents::empty())
        })
    }

    /// Like [`Vault::create_from_backup`], but replaces the Vault in the folder
    /// without opening it, also a damaged one.
    ///
    /// Every Vault replaced this way is kept as `vault.cryterm.<number>.old`
    /// until one has been opened again, for which the one this returns does not
    /// count. If anything goes wrong, the old one stays the Vault. Its open tabs
    /// are deleted.
    pub fn replace_with_backup(
        dir: &Path,
        backup: Backup,
        password: &Password,
        cost: KdfCost,
    ) -> Result<(Self, RecoveryCode), VaultError> {
        let lock = folder::lock(dir)?;
        let new = Self::write_new(dir, lock, password, cost, folder::replace, |key| {
            backup.into_contents(key, Contents::empty())
        })?;
        // No reason to keep the user out of the new Vault, which cannot read them.
        if let Err(error) = folder::delete_open_tabs(dir) {
            tracing::warn!(reason = %error.kind(), "the open tabs of a replaced vault could not be removed");
        }
        Ok(new)
    }

    fn write_new(
        dir: &Path,
        lock: File,
        password: &Password,
        cost: KdfCost,
        write: fn(&Path, &Header, &VaultKey, &Contents) -> Result<(), VaultError>,
        contents: impl FnOnce(&VaultKey) -> Result<Contents, VaultError>,
    ) -> Result<(Self, RecoveryCode), VaultError> {
        let key = VaultKey::random();
        let contents = contents(&key)?;
        let (header, recovery_code) =
            Header::for_vault(VaultId(*random()), cost, &key, password).map_err(not_written)?;
        write(dir, &header, &key, &contents)?;
        let vault = Self {
            dir: dir.to_owned(),
            header,
            key,
            contents,
            is_old_version: false,
            _lock: lock,
        };
        Ok((vault, recovery_code))
    }

    pub fn unlock(dir: &Path, password: &Password) -> Result<Self, VaultError> {
        Self::unlock_with(dir, |header| header.open_with_password(password))
    }

    /// Opens a synced Vault with what the Sync Server gives out after signing in.
    /// `WrongKind` if the Vault is not synced.
    pub fn unlock_with_secret(dir: &Path, secret: &UnlockSecret) -> Result<Self, VaultError> {
        Self::unlock_with(dir, |header| header.open_with_unlock_secret(secret))
    }

    /// Opens a synced Vault without the Sync Server. `WrongKind` if the Vault is
    /// not synced: then the code only serves for [`Vault::reset_password`].
    pub fn unlock_with_recovery_code(
        dir: &Path,
        recovery_code: &RecoveryCode,
    ) -> Result<Self, VaultError> {
        Self::unlock_with(dir, |header| {
            header.open_synced_with_recovery_code(recovery_code)
        })
    }

    fn unlock_with(
        dir: &Path,
        open_key: impl FnOnce(&Header) -> Result<Option<VaultKey>, VaultError>,
    ) -> Result<Self, VaultError> {
        let lock = folder::lock(dir)?;
        let file = folder::read(dir)?;
        let key = open_key(&file.header)?.ok_or(VaultError::WrongSecret)?;
        // The key is right, so the content is wrong.
        let contents = file.decrypt(&key).ok_or(VaultError::Damaged)??;
        Ok(Self::open(dir, lock, file, key, contents))
    }

    /// Also answers `WrongSecret` if the content was changed but kept its length.
    /// [`Vault::unlock`] tells that apart. The key of a device that is locked out counts as
    /// wrong too.
    pub fn unlock_with_key(dir: &Path, key: &VaultKey) -> Result<Self, VaultError> {
        let lock = folder::lock(dir)?;
        let file = folder::read(dir)?;
        let contents: Contents = file.decrypt(key).ok_or(VaultError::WrongSecret)??;
        if contents
            .sync
            .as_ref()
            .is_some_and(|sync| sync.is_locked_out)
        {
            return Err(VaultError::WrongSecret);
        }
        let key = VaultKey::from_bytes(key.as_bytes());
        Ok(Self::open(dir, lock, file, key, contents))
    }

    /// Opens the Vault with the Recovery Code by giving it a new Master
    /// Password and a new Recovery Code.
    pub fn reset_password(
        dir: &Path,
        recovery_code: &RecoveryCode,
        new_password: &Password,
    ) -> Result<(Self, RecoveryCode), VaultError> {
        let mut vault =
            Self::unlock_with(dir, |header| header.open_with_recovery_code(recovery_code))?;
        let new_code = vault.change_password(new_password)?;
        Ok((vault, new_code))
    }

    fn open(dir: &Path, lock: File, file: VaultFile, key: VaultKey, contents: Contents) -> Self {
        folder::remove_old(dir);
        Self {
            dir: dir.to_owned(),
            header: file.header,
            key,
            contents,
            is_old_version: file.is_old_version,
            _lock: lock,
        }
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn id(&self) -> VaultId {
        self.header.vault_id
    }

    pub fn protection(&self) -> Protection {
        self.header.protection()
    }

    /// Opens this Vault until it gets another one, as with a new Master Password.
    pub fn key(&self) -> &VaultKey {
        &self.key
    }

    pub fn contents(&self) -> &Contents {
        &self.contents
    }

    pub fn verify_password(&self, password: &Password) -> Result<bool, VaultError> {
        self.header
            .open_with_password(password)
            .map(|key| key.is_some())
    }

    /// The same for what the Sync Server gives out after signing in. `WrongKind` if
    /// the Vault is not synced.
    pub fn verify_unlock_secret(&self, secret: &UnlockSecret) -> Result<bool, VaultError> {
        self.header
            .open_with_unlock_secret(secret)
            .map(|key| key.is_some())
    }

    /// Which key a synced Vault has.
    pub fn generation(&self) -> Option<KeyGeneration> {
        self.header.generation()
    }

    /// This device and its key. `None` if the Vault is not synced.
    pub(crate) fn own_device(&self) -> Option<(DeviceId, &DevicePrivateKey)> {
        let sync = self.contents.sync.as_ref()?;
        Some((self.device()?, &sync.private_key))
    }

    /// Which device this is. `None` if the Vault is not synced.
    fn device(&self) -> Option<DeviceId> {
        match self.header.protection() {
            Protection::Password => None,
            Protection::SignIn { device, .. } => Some(device),
        }
    }

    /// Changes the contents and writes them. If that fails, nothing has changed.
    /// What the change does to the entries goes into their History.
    ///
    /// `WrongSecret` if the change adds a secret that another Vault sealed, or
    /// this one with an earlier key.
    pub fn change<T>(&mut self, change: impl FnOnce(&mut Contents) -> T) -> Result<T, VaultError> {
        let mut contents = self.contents.clone();
        let result = change(&mut contents);
        // A secret that does not open would keep the Vault from ever getting
        // another key.
        let known: HashSet<&SealedSecret> = self
            .contents
            .sealed_secrets_mut()
            .map(|sealed| &*sealed)
            .collect();
        if contents
            .sealed_secrets_mut()
            .any(|sealed| !known.contains(&*sealed) && sealed.unseal(&self.key).is_none())
        {
            return Err(VaultError::WrongSecret);
        }
        contents.end_settled_conflicts(&self.key);
        contents.record_changes(&self.contents, &self.key, self.device());
        self.write(self.header.clone(), self.key.clone(), contents)?;
        Ok(result)
    }

    /// If this fails, nothing has changed.
    fn write(
        &mut self,
        mut header: Header,
        key: VaultKey,
        contents: Contents,
    ) -> Result<(), VaultError> {
        header.take_recovery(contents.recovery.as_ref())?;
        match self.is_old_version {
            true => folder::replace(&self.dir, &header, &key, &contents)?,
            false => folder::write(&self.dir, &header, &key, &contents)?,
        }
        let (former_id, former_key) = (self.id(), mem::replace(&mut self.key, key));
        self.header = header;
        self.contents = contents;
        self.is_old_version = false;
        if (former_id, &former_key) != (self.id(), &self.key) {
            self.reseal_open_tabs(former_id, &former_key);
        }
        Ok(())
    }

    /// Turns the sync on. Only the unlock secret of this device and the Recovery
    /// Code open the Vault afterwards, and nothing that opened it before.
    ///
    /// The user has to have confirmed that they have written down the code.
    /// `TooLargeToSync` if the Sync Server would not take the Vault.
    pub fn enable_sync(
        &mut self,
        join: JoinSync,
        recovery_code: &RecoveryCode,
    ) -> Result<(), VaultError> {
        let joined = new_key(self.id(), self.last_key_number() + 1);
        self.sync_with(join, joined, Some(recovery_code))
    }

    /// Turns the sync off. Only the password and the new Recovery Code open the Vault
    /// afterwards, and nothing that opened it before. `WrongKind` if it is not synced.
    ///
    /// The Sync Server still knows this device, and what it needs to sign off is gone from
    /// here.
    pub fn disable_sync(
        &mut self,
        password: &Password,
        cost: KdfCost,
    ) -> Result<RecoveryCode, VaultError> {
        let mut contents = self.contents.clone();
        contents.sync.take().ok_or(VaultError::WrongKind)?;
        contents.devices.clear();
        contents.recovery = None;
        contents.unconfirmed_recovery_code = None;
        contents.last_key_number = self.last_key_number();
        self.protect_with(password, cost, contents)
    }

    fn sync_with(
        &mut self,
        join: JoinSync,
        joined: JoinedKey,
        recovery_code: Option<&RecoveryCode>,
    ) -> Result<(), VaultError> {
        let mut contents = self.contents.clone();
        contents.reseal(&self.key, &joined.key)?;
        if joined.vault_id != self.id() {
            // They must not get the next key of the other Vault from here, because one of
            // them may have been stolen.
            contents.devices.retain(|device| device.id == join.keys.id);
        }
        let is_same_vault = joined.vault_id == self.id() && recovery_code.is_none();
        let former = contents.sync.take().filter(|_| is_same_vault);
        let former_device = self.device().filter(|&device| device != join.keys.id);
        let envelope = contents.recovery.take();
        let header = contents.join_sync(join, &joined, recovery_code);
        // Otherwise everything that has changed since would become a Conflict.
        if let (Some(former), Some(sync)) = (former, &mut contents.sync) {
            sync.base = former.base;
            // Whether that has arrived shows only in how often this device has sent.
            sync.sent = former.sent.filter(|_| former_device.is_none());
            // The one for a new key comes from the Sync Server.
            if self.generation() == Some(joined.generation) {
                contents.recovery = envelope;
                contents
                    .unconfirmed_recovery_code
                    .clone_from(&self.contents.unconfirmed_recovery_code);
            }
            match former.pending_key {
                // Only the answer was lost.
                Some(made_here) if made_here.generation == joined.generation => {
                    contents.unconfirmed_recovery_code = Some(made_here.recovery_code);
                }
                pending => sync.pending_key = pending,
            }
        }
        if let Some(former) = former_device {
            contents.mark_removed(former, RemovalKind::Removed);
        }
        // Before the Vault gives up its password for a sync that never works.
        file::seal_shared(
            &contents.shared(),
            &joined.key,
            joined.vault_id,
            joined.generation,
        )?;
        self.write(header, joined.key, contents)
    }

    /// Puts this device into the sync of a Vault whose key it has got from another
    /// device or with the Recovery Code. What is in this Vault stays.
    ///
    /// So does its key, if that of the others is not a later one of the same Vault, such as
    /// after an old backup of the Sync Server: somebody with a lost device may have it. If
    /// neither is later, a new one is to replace both. A key that has never been on the server
    /// does not count: another device was faster.
    pub fn join_sync(&mut self, join: JoinSync, joined: JoinedKey) -> Result<(), VaultError> {
        let sync = self.contents.sync.as_ref();
        let own = self
            .generation()
            .filter(|_| sync.is_some_and(|sync| sync.base.is_some()));
        let is_later = |own: KeyGeneration| {
            joined.vault_id != self.id()
                || joined.generation == own
                || joined.generation.number > own.number
        };
        let Some(own) = own.filter(|&own| !is_later(own)) else {
            return self.sync_with(join, joined, None);
        };
        self.sync_with(join, self.joined()?, None)?;
        match joined.generation.number == own.number {
            true => self.request_new_key(),
            false => Ok(()),
        }
    }

    /// The same for a device that has no Vault yet. Like [`Vault::create`], it never
    /// replaces a Vault.
    pub fn create_joined(
        dir: &Path,
        join: JoinSync,
        joined: JoinedKey,
    ) -> Result<Self, VaultError> {
        Self::write_synced(dir, join, joined, None)
    }

    /// Makes this another device of the same Vault, because the Sync Server does not know
    /// it any more. It still needs access there. What it was before counts as removed.
    /// `WrongKind` if the Vault is not synced.
    pub fn register_again(
        &mut self,
        keys: DeviceKeys,
        token: DeviceToken,
    ) -> Result<(), VaultError> {
        let known = self.contents.join_again(&self.protection());
        let known = known.ok_or(VaultError::WrongKind)?;
        let joined = self.joined()?;
        self.join_sync(
            JoinSync {
                keys,
                token,
                ..known
            },
            joined,
        )
    }

    /// Creates an empty Vault that is synced from the beginning. Like
    /// [`Vault::create`], it never replaces a Vault.
    pub fn create_synced(
        dir: &Path,
        join: JoinSync,
        recovery_code: &RecoveryCode,
    ) -> Result<Self, VaultError> {
        let joined = new_key(VaultId(*random()), 1);
        Self::write_synced(dir, join, joined, Some(recovery_code))
    }

    fn write_synced(
        dir: &Path,
        join: JoinSync,
        joined: JoinedKey,
        recovery_code: Option<&RecoveryCode>,
    ) -> Result<Self, VaultError> {
        let lock = lock_without_vault(dir)?;
        let mut contents = Contents::empty();
        let mut header = contents.join_sync(join, &joined, recovery_code);
        header.take_recovery(contents.recovery.as_ref())?;
        folder::write(dir, &header, &joined.key, &contents)?;
        Ok(Self {
            dir: dir.to_owned(),
            header,
            key: joined.key,
            contents,
            is_old_version: false,
            _lock: lock,
        })
    }

    /// The first state of the Vault for the Sync Server. `WrongKind` if the Vault
    /// is not synced or this device does not have the envelope of the Recovery
    /// Code yet.
    pub fn new_upload(&self) -> Result<NewVault, VaultError> {
        let shared = self.contents.shared();
        let recovery = self.contents.recovery.clone();
        let recovery = recovery.ok_or(VaultError::WrongKind)?;
        Ok(NewVault {
            vault_id: self.id(),
            generation: self.generation().ok_or(VaultError::WrongKind)?,
            sealed: self.seal_shared(&shared)?,
            recovery_envelope: recovery.envelope,
            recovery_proof_hash: recovery.proof_hash,
        })
    }

    /// How a state that the Sync Server has came about.
    pub fn relation(&self, server: &Shared) -> Relation {
        let common = self.device().zip(self.contents.sync.as_ref());
        let common = common.and_then(|(device, sync)| sync.last_common(device, server));
        let Some(common) = common else {
            return Relation::Parallel;
        };
        let has_more = |one: &Shared, other: &Shared| {
            let mut devices = one.devices.iter();
            devices.any(|device| device.pushes > other.pushes_of(device.id))
        };
        match (has_more(server, common), has_more(common, server)) {
            (_, false) => Relation::Successor,
            (false, true) => Relation::Ancestor,
            (true, true) => Relation::Parallel,
        }
    }

    /// Merges a state that the Sync Server has with what is here, and remembers it
    /// as the last one that both had. If this fails, nothing has changed.
    /// `WrongKind` if the Vault is not synced.
    ///
    /// Not for a [`Relation::Ancestor`]: newer entries would look like deleted ones.
    pub fn accept(&mut self, state: StateId, server: Shared) -> Result<(), VaultError> {
        let (header, contents) = (self.header.clone(), self.contents.clone());
        self.merge(header, self.key.clone(), contents, state, server)
    }

    /// `header` and `contents` are the own ones, for this `key`.
    fn merge(
        &mut self,
        header: Header,
        key: VaultKey,
        mut contents: Contents,
        state: StateId,
        server: Shared,
    ) -> Result<(), VaultError> {
        let device = self.device().ok_or(VaultError::WrongKind)?;
        let own = contents.shared();
        let is_parallel = self.relation(&server) == Relation::Parallel;
        let sync = contents.sync.as_mut().ok_or(VaultError::WrongKind)?;
        let base = sync.last_common(device, &server).filter(|_| !is_parallel);
        let merged = Shared::merge(base, &own, &server, &key, device)?;
        sync.base = Some(Base {
            state,
            shared: server,
        });
        sync.sent = None;
        contents.set_shared(merged.shared);
        self.write(header, key, contents)
    }

    /// What the Sync Server lacks since the last state that both had. `None` if it
    /// lacks nothing. `WrongKind` if there is no such state yet.
    ///
    /// `ancestor` is what the Sync Server has instead, if that is an older state. It
    /// always lacks something then.
    pub fn prepare_push(&mut self, ancestor: Option<StateId>) -> Result<Option<Push>, VaultError> {
        let sync = self.contents.sync.as_ref();
        let base = sync.and_then(|sync| sync.base.as_ref());
        let base = base.ok_or(VaultError::WrongKind)?;
        if ancestor.is_none() && self.contents.shared() == base.shared {
            return Ok(None);
        }
        let expected = ancestor.unwrap_or(base.state);
        let shared = self.note_push()?;
        let sealed = self.seal_shared(&shared)?;
        Ok(Some(Push { expected, sealed }))
    }

    /// The Sync Server has accepted what [`Vault::prepare_push`] has returned.
    pub fn pushed(&mut self, state: StateId) -> Result<(), VaultError> {
        let (header, key) = (self.header.clone(), self.key.clone());
        self.settle(header, key, self.contents.clone(), state)
    }

    /// What was sent last is now what this device and the Sync Server have in common.
    fn settle(
        &mut self,
        header: Header,
        key: VaultKey,
        mut contents: Contents,
        state: StateId,
    ) -> Result<(), VaultError> {
        let sync = contents.sync.as_mut().ok_or(VaultError::WrongKind)?;
        let shared = sync.sent.take().ok_or(VaultError::WrongKind)?;
        contents.recovery.clone_from(&shared.recovery);
        sync.base = Some(Base { state, shared });
        self.write(header, key, contents)
    }

    /// Like [`Vault::new_upload`], but counts it as sent.
    pub fn prepare_upload(&mut self) -> Result<NewVault, VaultError> {
        self.note_push()?;
        self.new_upload()
    }

    /// Notes that this device sends what is here now, and returns it.
    fn note_push(&mut self) -> Result<Shared, VaultError> {
        let mut contents = self.count_push(false)?;
        let shared = contents.shared();
        let sync = contents.sync.as_mut().ok_or(VaultError::WrongKind)?;
        sync.sent = Some(shared.clone());
        self.write(self.header.clone(), self.key.clone(), contents)?;
        Ok(shared)
    }

    /// The contents after this device has sent them once more. Sending the same again
    /// must not look like a new state to those who have a later one, unless it `is_new`
    /// in another way.
    fn count_push(&self, is_new: bool) -> Result<Contents, VaultError> {
        let own = self.device().ok_or(VaultError::WrongKind)?;
        let mut contents = self.contents.clone();
        let base = self.contents.sync.as_ref().and_then(|it| it.base.as_ref());
        if is_new || base.is_none_or(|base| base.shared != contents.shared()) {
            for device in &mut contents.devices {
                if device.id == own {
                    device.pushes += 1;
                }
            }
        }
        Ok(contents)
    }

    /// Encrypts for the Sync Server. `WrongKind` if the Vault is not synced,
    /// `TooLargeToSync` if the Sync Server would not take it.
    pub fn seal_shared(&self, shared: &Shared) -> Result<Blob, VaultError> {
        let generation = self.generation().ok_or(VaultError::WrongKind)?;
        file::seal_shared(shared, &self.key, self.id(), generation)
    }

    /// Opens what the Sync Server has. A Vault that is not synced has another key.
    pub fn open_shared(&self, stored: &StoredVault) -> Result<Shared, SealedError> {
        let generation = self.generation().ok_or(SealedError::OtherKey)?;
        file::open_shared(stored, &self.key, self.id(), generation)
    }

    /// Encrypts everything again with a new key, so that the old password, the
    /// old Recovery Code and the old key do not open what is written from now
    /// on.
    pub fn change_password(&mut self, new_password: &Password) -> Result<RecoveryCode, VaultError> {
        self.protect_with(new_password, self.header.cost()?, self.contents.clone())
    }

    fn protect_with(
        &mut self,
        password: &Password,
        cost: KdfCost,
        mut contents: Contents,
    ) -> Result<RecoveryCode, VaultError> {
        let key = VaultKey::random();
        contents.reseal(&self.key, &key)?;
        let (header, recovery_code) =
            Header::for_vault(self.header.vault_id, cost, &key, password).map_err(not_written)?;
        self.write(header, key, contents)?;
        Ok(recovery_code)
    }

    /// Makes a Backup that only `password` opens, and checks that everything in it
    /// can be brought back. It stays in
    /// memory until [`PreparedBackup::write`], which needs the Vault no more.
    pub fn prepare_backup(
        &self,
        password: &Password,
        cost: KdfCost,
    ) -> Result<PreparedBackup, VaultError> {
        PreparedBackup::new(
            &self.dir,
            self.id(),
            &self.contents,
            &self.key,
            password,
            cost,
        )
    }

    /// Both steps at once, for whoever may block the Vault with the drive.
    pub fn write_backup(
        &self,
        path: &Path,
        password: &Password,
        cost: KdfCost,
    ) -> Result<(), VaultError> {
        self.prepare_backup(password, cost)?.write(path)
    }

    /// Replaces the contents with those of the Backup. The settings, the devices,
    /// the sync and everything that opens this Vault stay. If this fails, nothing
    /// has changed.
    pub fn restore(&mut self, backup: Backup) -> Result<(), VaultError> {
        let contents = backup.into_contents(&self.key, self.contents.clone())?;
        self.change(|current| *current = contents)
    }

    /// Writes a file of this name beside the Vault, replacing it as a whole. Only
    /// the user can read it.
    pub fn write_beside(&self, name: &str, bytes: &[u8]) -> Result<(), VaultError> {
        folder::write_file(&self.dir, name, bytes)
    }

    pub fn seal(&self, secret: &SecretText) -> SealedSecret {
        SealedSecret::seal(&self.key, secret)
    }

    /// `Damaged` if another Vault sealed it, or this one with an earlier key.
    pub fn unseal(&self, sealed: &SealedSecret) -> Result<SecretText, VaultError> {
        sealed.unseal(&self.key).ok_or(VaultError::Damaged)
    }

    /// Finds a key in the Trash as well. `Missing` if there is none.
    pub fn private_key(&self, id: KeyId) -> Result<SecretText, VaultError> {
        let key = self.contents.keys.iter().find(|key| key.id == id);
        self.unseal(&key.ok_or(VaultError::Missing)?.private_key)
    }
}

hide_in_debug!(Vault);

fn new_key(vault_id: VaultId, number: u32) -> JoinedKey {
    let generation = KeyGeneration {
        number,
        id: *random(),
    };
    JoinedKey {
        vault_id,
        generation,
        key: VaultKey::random(),
    }
}

impl Contents {
    /// What this device needs to join once more, because it lacks the key that the
    /// Vault on the Sync Server has now. `None` if `protection` is not that of a synced
    /// Vault.
    pub fn join_again(&self, protection: &Protection) -> Option<JoinSync> {
        let Protection::SignIn { server, device } = protection else {
            return None;
        };
        let sync = self.sync.as_ref()?;
        let mut devices = self.devices.iter();
        Some(JoinSync {
            server: server.clone(),
            device_name: devices.find(|known| known.id == *device)?.name.clone(),
            keys: DeviceKeys {
                id: *device,
                private_key: sync.private_key.clone(),
                unlock_secret: sync.unlock_secret.clone(),
            },
            token: sync.token.clone(),
        })
    }

    /// Makes this the contents of a synced Vault that has not been in touch with
    /// the Sync Server yet.
    fn join_sync(
        &mut self,
        join: JoinSync,
        joined: &JoinedKey,
        recovery_code: Option<&RecoveryCode>,
    ) -> Header {
        let JoinSync {
            server,
            device_name,
            keys,
            token,
        } = join;
        let header = Header::for_synced_vault(joined, server, keys.id, &keys.unlock_secret);
        // One that joins again counts on.
        if self.devices.iter().all(|device| device.id != keys.id) {
            self.devices.push(Device {
                id: keys.id,
                name: device_name,
                public_key: keys.private_key.public_key(),
                added_at: SystemTime::now(),
                pushes: 0,
                removed: None,
            });
        }
        self.recovery = recovery_code.map(|code| code.record(joined));
        self.unconfirmed_recovery_code = None;
        self.sync = Some(SyncRecord {
            token,
            private_key: keys.private_key,
            unlock_secret: keys.unlock_secret,
            base: None,
            sent: None,
            pending_key: None,
            is_locked_out: false,
        });
        header
    }
}

/// Locks a folder that holds no Vault yet, and creates it if it is missing.
fn lock_without_vault(dir: &Path) -> Result<File, VaultError> {
    folder::create(dir).map_err(not_written)?;
    let lock = folder::lock(dir)?;
    if folder::exists(dir).map_err(unreadable)? {
        return Err(not_written(io::ErrorKind::AlreadyExists.into()));
    }
    Ok(lock)
}

pub fn unreadable(error: io::Error) -> VaultError {
    VaultError::Unreadable(error.kind())
}

pub fn not_written(error: io::Error) -> VaultError {
    VaultError::NotWritten(error.kind())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        contents::{Host, HostId, HostLogin, Login},
        file::tests::synced_header,
    };

    #[test]
    fn a_synced_vault_names_its_device_and_has_no_password() {
        let dir = tempfile::tempdir().unwrap();
        let key = VaultKey::random();
        let mut contents = Contents::empty();
        contents.hosts.push(Host {
            id: HostId::random(),
            name: "gatehouse".to_owned(),
            address: "gatehouse.example".to_owned(),
            port: 22,
            login: HostLogin::Own(Login {
                user: "bosun".to_owned(),
                key: None,
                password: None,
            }),
            forwarded_keys: Vec::new(),
            group: None,
            tags: Vec::new(),
            notes: String::new(),
            jump_host: None,
            is_production: false,
            terminal: Default::default(),
            last_used: None,
            deleted_at: None,
        });
        let header = synced_header(None);
        folder::write(dir.path(), &header, &key, &contents).unwrap();
        let protection = header.protection();
        let Protection::SignIn { device, .. } = protection else {
            panic!("a synced vault is opened by signing in");
        };
        let present = VaultStatus::Present {
            id: header.vault_id,
            protection,
        };
        assert_eq!(status(dir.path()), Ok(present));

        let mut vault = Vault::unlock_with_key(dir.path(), &key).unwrap();
        vault
            .change(|contents| contents.hosts[0].port = 2222)
            .unwrap();
        assert_eq!(vault.contents().history[0].device, Some(device));

        let password = Password::new("correct horse battery").unwrap();
        let wrong = VaultError::WrongKind;
        assert_eq!(vault.verify_password(&password), Err(wrong));
        assert_eq!(vault.change_password(&password).err(), Some(wrong));
        drop(vault);
        assert_eq!(Vault::unlock(dir.path(), &password).err(), Some(wrong));
        let code = RecoveryCode::random();
        let reset = Vault::reset_password(dir.path(), &code, &password);
        assert_eq!(reset.err(), Some(wrong));
    }
}
