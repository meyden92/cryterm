use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
    time::SystemTime,
};

use crate::{
    contents::{AutoLock, Contents, KeyId, Settings},
    crypto::{KdfCost, SealedSecret},
    file::{self, Header, VaultFile, VaultId},
    hide_in_debug,
    secret::{Password, RecoveryCode, SecretText, VaultKey},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum VaultError {
    /// There is no Vault, or no key with the ID that was asked for.
    #[error("there is no vault, or no such key in it")]
    Missing,
    #[error("the vault is already open in another CryTerm")]
    InUse,
    #[error("the password, recovery code or key is not the right one")]
    WrongSecret,
    #[error("the vault is damaged")]
    Damaged,
    #[error("the vault was written by a newer version of CryTerm")]
    NewerVersion,
    #[error("the vault cannot be read: {0}")]
    Unreadable(io::ErrorKind),
    #[error("the vault cannot be written: {0}")]
    NotWritten(io::ErrorKind),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VaultStatus {
    Missing,
    Present(VaultId),
}

/// Whether there is a Vault in this folder. Opens nothing.
pub fn status(dir: &Path) -> Result<VaultStatus, VaultError> {
    match VaultFile::read(dir) {
        Ok(file) => Ok(VaultStatus::Present(file.header.vault_id)),
        Err(VaultError::Missing) => Ok(VaultStatus::Missing),
        Err(error) => Err(error),
    }
}

/// The open Vault.
pub struct Vault {
    dir: PathBuf,
    header: Header,
    key: VaultKey,
    contents: Contents,
    /// Released when the Vault is dropped.
    _lock: File,
}

impl Vault {
    /// Creates an empty Vault, and the folder if it is missing. Never replaces
    /// a Vault: that is `NotWritten` with `AlreadyExists`.
    pub fn create(
        dir: &Path,
        password: &Password,
        cost: KdfCost,
    ) -> Result<(Self, RecoveryCode), VaultError> {
        file::create_folder(dir).map_err(not_written)?;
        let lock = file::lock(dir)?;
        if file::exists(dir).map_err(unreadable)? {
            return Err(not_written(io::ErrorKind::AlreadyExists.into()));
        }
        let key = VaultKey::random();
        let (header, recovery_code) =
            Header::new(VaultId::random(), cost, &key, password).map_err(not_written)?;
        let contents = Contents {
            hosts: Vec::new(),
            identities: Vec::new(),
            keys: Vec::new(),
            known_hosts: Vec::new(),
            settings: Settings {
                auto_lock: AutoLock::AfterMinutes(10),
                password_entered_at: SystemTime::now(),
            },
        };
        file::write(dir, &header, &key, &contents)?;
        let vault = Self {
            dir: dir.to_owned(),
            header,
            key,
            contents,
            _lock: lock,
        };
        Ok((vault, recovery_code))
    }

    pub fn unlock(dir: &Path, password: &Password) -> Result<Self, VaultError> {
        let lock = file::lock(dir)?;
        let file = VaultFile::read(dir)?;
        let key = file
            .header
            .open_with_password(password)
            .map_err(unreadable)?
            .ok_or(VaultError::WrongSecret)?;
        // The key is right, so the content is wrong.
        let contents = file.decrypt(&key).ok_or(VaultError::Damaged)??;
        Ok(Self::open(dir, lock, file, key, contents))
    }

    /// Also answers `WrongSecret` if the content was changed but kept its length.
    /// [`Vault::unlock`] tells that apart.
    pub fn unlock_with_key(dir: &Path, key: &VaultKey) -> Result<Self, VaultError> {
        let lock = file::lock(dir)?;
        let file = VaultFile::read(dir)?;
        let contents = file.decrypt(key).ok_or(VaultError::WrongSecret)??;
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
        let lock = file::lock(dir)?;
        let file = VaultFile::read(dir)?;
        let key = file
            .header
            .open_with_recovery_code(recovery_code)
            .ok_or(VaultError::WrongSecret)?;
        let contents = file.decrypt(&key).ok_or(VaultError::Damaged)??;
        let mut vault = Self::open(dir, lock, file, key, contents);
        let new_code = vault.change_password(new_password)?;
        Ok((vault, new_code))
    }

    fn open(dir: &Path, lock: File, file: VaultFile, key: VaultKey, contents: Contents) -> Self {
        Self {
            dir: dir.to_owned(),
            header: file.header,
            key,
            contents,
            _lock: lock,
        }
    }

    pub fn id(&self) -> VaultId {
        self.header.vault_id
    }

    /// Opens this Vault until the Master Password changes.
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
            .map_err(unreadable)
    }

    /// Changes the contents and writes them. If that fails, nothing has changed.
    ///
    /// `WrongSecret` if the change adds a secret that another Vault sealed, or
    /// this one before its Master Password changed.
    pub fn change<T>(&mut self, change: impl FnOnce(&mut Contents) -> T) -> Result<T, VaultError> {
        let mut contents = self.contents.clone();
        let result = change(&mut contents);
        // A secret that does not open would keep the Master Password from ever
        // being changed or reset again.
        let known: Vec<&SealedSecret> = self
            .contents
            .sealed_secrets_mut()
            .map(|sealed| &*sealed)
            .collect();
        if contents
            .sealed_secrets_mut()
            .any(|sealed| !known.contains(&&*sealed) && sealed.unseal(&self.key).is_none())
        {
            return Err(VaultError::WrongSecret);
        }
        file::write(&self.dir, &self.header, &self.key, &contents)?;
        self.contents = contents;
        Ok(result)
    }

    /// Encrypts everything again with a new key, so that the old password, the
    /// old Recovery Code and the old key do not open what is written from now
    /// on.
    pub fn change_password(&mut self, new_password: &Password) -> Result<RecoveryCode, VaultError> {
        let key = VaultKey::random();
        let mut contents = self.contents.clone();
        for sealed in contents.sealed_secrets_mut() {
            *sealed = SealedSecret::seal(&key, &self.unseal(sealed)?);
        }
        let (header, recovery_code) =
            Header::new(self.header.vault_id, self.header.cost, &key, new_password)
                .map_err(not_written)?;
        file::write(&self.dir, &header, &key, &contents)?;
        self.header = header;
        self.key = key;
        self.contents = contents;
        Ok(recovery_code)
    }

    pub fn seal(&self, secret: &SecretText) -> SealedSecret {
        SealedSecret::seal(&self.key, secret)
    }

    /// `Damaged` if another Vault sealed it, or this one before its Master
    /// Password changed.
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

fn unreadable(error: io::Error) -> VaultError {
    VaultError::Unreadable(error.kind())
}

fn not_written(error: io::Error) -> VaultError {
    VaultError::NotWritten(error.kind())
}
