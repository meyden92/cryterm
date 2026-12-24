//! How a device that has the Vault gives its key to a new one, although only
//! the Sync Server is between them and they do not trust it.
//!
//! The model is the numeric comparison of Bluetooth pairing. Both devices
//! derive a number of six digits from everything that they have sent and
//! received. If the server puts itself in between with keys of its own, the
//! numbers differ, and the user sees it.
//!
//! | | From | Content |
//! | --: | :-- | :-- |
//! | 1 | new | Its public key and its ID |
//! | 2 | existing | Commitment to 32 random bytes, its public key and ID, ID of the Vault |
//! | 3 | new | 32 random bytes and its name, encrypted for the existing device |
//! | 4 | existing | The 32 random bytes of the commitment |
//! | 5 | existing | Key of the Vault, encrypted for the new device |
//!
//! Every message begins with its number. What is encrypted also contains a hash
//! of all messages before, so that nothing from another approval fits.
//!
//! The commitment keeps the server from trying keys until both numbers happen
//! to be the same: when it has to choose its messages, it does not know yet
//! what the other side adds. So it has one try in a million for each approval.
//! That is why an approval that has failed must never begin again by itself.
//!
//! The number has to be confirmed on both devices. Without the one on the new
//! device, the server could pass off a Vault of its own there and get the Hosts
//! that the new device already has.
//!
//! The name of the new device is only hidden from a server that keeps to the
//! protocol. One that sends a key of its own in the second message can read it.
//!
//! None of this helps against somebody who controls one of the two devices, or
//! a user who confirms without comparing.

use std::fmt;

use cryterm_sync_protocol::{Blob, DeviceId, KeyGeneration, PublicKey, RemovalNotice, VaultId};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::{
    crypto::random,
    device_key::DevicePrivateKey,
    hide_in_debug,
    secret::VaultKey,
    sync::JoinedKey,
    vault::{Vault, VaultError},
};

const COMMITMENT: &str = "cryterm approval commitment";
const TRANSCRIPT: &str = "cryterm approval transcript";
const NUMBER: &str = "cryterm approval number";
const NONCE: &str = "cryterm approval nonce";
const KEY: &str = "cryterm approval key";
const REMOVAL: &str = "cryterm removal notice";

/// In characters. A computer name has at most 63.
const LONGEST_DEVICE_NAME: usize = 64;

/// Why a Device Approval has ended. A new one may only begin when the user asks
/// for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ApprovalError {
    #[error("a message of the device approval is missing or came twice")]
    OutOfOrder,
    #[error("a message of the device approval was changed or belongs to another one")]
    Tampered,
    /// The synced Vault that began the approval is not open any more.
    #[error("the vault is locked")]
    Locked,
}

type Nonce = Zeroizing<[u8; 32]>;

/// What both devices show, so that the user can compare it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ComparisonNumber(u32);

impl ComparisonNumber {
    fn new(messages: &[Blob]) -> Self {
        let hash = hash_messages(NUMBER, messages);
        let (start, _) = hash.split_first_chunk().expect("a hash has 32 bytes");
        // Of 128 bits, so that all numbers are equally likely.
        Self((u128::from_le_bytes(*start) % 1_000_000) as u32)
    }
}

impl fmt::Display for ComparisonNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:03} {:03}", self.0 / 1000, self.0 % 1000)
    }
}

/// The new device, waiting for the second message.
pub struct Newcomer {
    key: DevicePrivateKey,
    device_name: String,
    messages: Vec<Blob>,
}

impl Newcomer {
    /// Returns the first message as well.
    pub fn start(id: DeviceId, key: &DevicePrivateKey, device_name: &str) -> (Self, Blob) {
        let message = message(1, &[&key.public_key().0, &id.0]);
        let newcomer = Self {
            key: key.clone(),
            device_name: device_name.to_owned(),
            messages: vec![message.clone()],
        };
        (newcomer, message)
    }

    /// Takes the second message and returns the third.
    pub fn commitment(
        mut self,
        message: &Blob,
    ) -> Result<(NewcomerCommitted, Blob), ApprovalError> {
        let mut rest = content(message, 2)?;
        let commitment = take(&mut rest)?;
        let approver = Approving {
            key: PublicKey(take(&mut rest)?),
            device: DeviceId(take(&mut rest)?),
            vault_id: VaultId(take(&mut rest)?),
        };
        if !rest.is_empty() {
            return Err(ApprovalError::Tampered);
        }
        self.messages.push(message.clone());
        let nonce: Nonce = random();
        let plaintext = Zeroizing::new(
            [
                hash_messages(TRANSCRIPT, &self.messages).as_slice(),
                nonce.as_slice(),
                self.device_name.as_bytes(),
            ]
            .concat(),
        );
        let answer = sealed_message(3, &self.key, &approver.key, NONCE, &plaintext)?;
        self.messages.push(answer.clone());
        let committed = NewcomerCommitted {
            key: self.key,
            messages: self.messages,
            approver,
            commitment,
        };
        Ok((committed, answer))
    }
}

/// What the new device learns about the existing one.
struct Approving {
    key: PublicKey,
    device: DeviceId,
    vault_id: VaultId,
}

/// The new device, waiting for the fourth message.
pub struct NewcomerCommitted {
    key: DevicePrivateKey,
    messages: Vec<Blob>,
    approver: Approving,
    commitment: [u8; 32],
}

impl NewcomerCommitted {
    pub fn reveal(mut self, message: &Blob) -> Result<NewcomerCompared, ApprovalError> {
        let nonce = content(message, 4)?
            .try_into()
            .map_err(|_| ApprovalError::Tampered)?;
        if self.approver.commitment(&self.messages[0], nonce) != self.commitment {
            return Err(ApprovalError::Tampered);
        }
        self.messages.push(message.clone());
        Ok(NewcomerCompared {
            key: self.key,
            messages: self.messages,
            approver: self.approver,
        })
    }
}

/// The new device, waiting for the user to compare the numbers.
pub struct NewcomerCompared {
    key: DevicePrivateKey,
    messages: Vec<Blob>,
    approver: Approving,
}

impl NewcomerCompared {
    pub fn number(&self) -> ComparisonNumber {
        ComparisonNumber::new(&self.messages)
    }

    /// Which Vault the existing device has.
    pub fn vault_id(&self) -> VaultId {
        self.approver.vault_id
    }

    /// The user has seen the same number on the other device.
    pub fn confirm(self) -> NewcomerConfirmed {
        NewcomerConfirmed(self)
    }
}

/// The new device, waiting for the fifth message.
pub struct NewcomerConfirmed(NewcomerCompared);

impl NewcomerConfirmed {
    pub fn finish(self, message: &Blob) -> Result<JoinedKey, ApprovalError> {
        let Self(NewcomerCompared {
            key,
            messages,
            approver,
        }) = self;
        let plaintext = open_message(5, &key, &approver.key, KEY, message, &messages)?;
        let mut rest = plaintext.content();
        let generation = KeyGeneration {
            number: u32::from_le_bytes(take(&mut rest)?),
            id: take(&mut rest)?,
        };
        let key = rest.try_into().map_err(|_| ApprovalError::Tampered)?;
        Ok(JoinedKey {
            vault_id: approver.vault_id,
            generation,
            key: VaultKey::from_bytes(key),
        })
    }
}

/// The existing device, waiting for the third message.
pub struct Approver {
    key: DevicePrivateKey,
    vault_id: VaultId,
    newcomer: PublicKey,
    nonce: Nonce,
    messages: Vec<Blob>,
}

impl Approver {
    /// Takes the first message and returns the second. `newcomer` is the device
    /// that waits according to the Sync Server.
    pub fn start(
        vault: &Vault,
        newcomer: DeviceId,
        message: &Blob,
    ) -> Result<(Self, Blob), ApprovalError> {
        let (device, key) = vault.own_device().ok_or(ApprovalError::Locked)?;
        let mut rest = content(message, 1)?;
        let newcomer_key = PublicKey(take(&mut rest)?);
        if rest != newcomer.0 {
            return Err(ApprovalError::Tampered);
        }
        let own = Approving {
            key: key.public_key(),
            device,
            vault_id: vault.id(),
        };
        let nonce: Nonce = random();
        let commitment = own.commitment(message, &nonce);
        let answer = self::message(
            2,
            &[&commitment, &own.key.0, &own.device.0, &own.vault_id.0],
        );
        let approver = Self {
            key: key.clone(),
            vault_id: own.vault_id,
            newcomer: newcomer_key,
            nonce,
            messages: vec![message.clone(), answer.clone()],
        };
        Ok((approver, answer))
    }

    /// Takes the third message and returns the fourth.
    pub fn nonce(mut self, message: &Blob) -> Result<(ApproverCompared, Blob), ApprovalError> {
        let plaintext = open_message(3, &self.key, &self.newcomer, NONCE, message, &self.messages)?;
        let mut rest = plaintext.content();
        // Its message is part of the number, and that is all it is for.
        let _nonce: [u8; 32] = take(&mut rest)?;
        let device_name = str::from_utf8(rest).map_err(|_| ApprovalError::Tampered)?;
        // Whoever has signed in chooses it, and it must not push the number away.
        let visible = device_name.chars().filter(|char| !char.is_control());
        let device_name = visible.take(LONGEST_DEVICE_NAME).collect();
        let answer = self::message(4, &[self.nonce.as_slice()]);
        self.messages.extend([message.clone(), answer.clone()]);
        let compared = ApproverCompared {
            key: self.key,
            vault_id: self.vault_id,
            newcomer: self.newcomer,
            device_name,
            messages: self.messages,
        };
        Ok((compared, answer))
    }
}

/// The existing device, waiting for the user to compare the numbers.
pub struct ApproverCompared {
    key: DevicePrivateKey,
    vault_id: VaultId,
    newcomer: PublicKey,
    device_name: String,
    messages: Vec<Blob>,
}

impl ApproverCompared {
    pub fn number(&self) -> ComparisonNumber {
        ComparisonNumber::new(&self.messages)
    }

    /// What the new device calls itself.
    pub fn device_name(&self) -> &str {
        &self.device_name
    }

    /// The user has seen the same number on the other device. Returns the fifth
    /// message, with the key that the Vault has now.
    pub fn confirm(self, vault: &Vault) -> Result<Blob, ApprovalError> {
        let is_the_same = vault.id() == self.vault_id
            && vault.own_device().is_some_and(|(_, key)| *key == self.key);
        let generation = vault.generation().filter(|_| is_the_same);
        let generation = generation.ok_or(ApprovalError::Locked)?;
        let plaintext = Zeroizing::new(
            [
                hash_messages(TRANSCRIPT, &self.messages).as_slice(),
                &generation.number.to_le_bytes(),
                &generation.id,
                vault.key().as_bytes(),
            ]
            .concat(),
        );
        sealed_message(5, &self.key, &self.newcomer, KEY, &plaintext)
    }
}

impl Approving {
    /// It covers everything else in the second message, so that the new device
    /// notices any change to it.
    fn commitment(&self, first_message: &Blob, nonce: &[u8; 32]) -> [u8; 32] {
        let Self {
            key,
            device,
            vault_id,
        } = self;
        let parts = [&first_message.0, &key.0[..], &device.0, &vault_id.0, nonce];
        hash(COMMITMENT, parts)
    }
}

impl Vault {
    /// Tells another device that this one has removed it. `Missing` if the Vault
    /// does not know it, `WrongKind` if the Vault is not synced, `Damaged` if what
    /// it has as the key of the other device is none.
    pub fn removal_notice(&self, removed: DeviceId) -> Result<RemovalNotice, VaultError> {
        let (sender, key) = self.own_device().ok_or(VaultError::WrongKind)?;
        let mut devices = self.contents().devices.iter();
        let device = devices.find(|device| device.id == removed);
        let public_key = device.ok_or(VaultError::Missing)?.public_key;
        let sealed = key.seal_to(&public_key, REMOVAL, &removed.0);
        let sealed = sealed.ok_or(VaultError::Damaged)?;
        Ok(RemovalNotice { sender, sealed })
    }

    /// Whether a device that this one knows, and that has not been removed
    /// itself, has removed this one. Without this, the Sync Server could make
    /// every device delete its Vault.
    pub fn accepts_removal(&self, notice: &RemovalNotice) -> bool {
        let Some((own_id, key)) = self.own_device() else {
            return false;
        };
        let mut devices = self.contents().devices.iter();
        devices
            .find(|device| device.id == notice.sender && device.removed.is_none())
            .and_then(|sender| key.open_from(sender.genuine_key()?, REMOVAL, &notice.sealed))
            .is_some_and(|removed| *removed == own_id.0)
    }
}

fn message(number: u8, parts: &[&[u8]]) -> Blob {
    Blob([&[number], parts.concat().as_slice()].concat())
}

/// What follows the number of the message.
fn content(message: &Blob, number: u8) -> Result<&[u8], ApprovalError> {
    match message.0.split_first() {
        Some((found, content)) if *found == number => Ok(content),
        Some(_) => Err(ApprovalError::OutOfOrder),
        None => Err(ApprovalError::Tampered),
    }
}

fn sealed_message(
    number: u8,
    from: &DevicePrivateKey,
    to: &PublicKey,
    purpose: &str,
    plaintext: &[u8],
) -> Result<Blob, ApprovalError> {
    let sealed = from.seal_to(to, purpose, plaintext);
    // Without a secret in the exchange, everybody could read the message, and the
    // third one would add nothing random to the number.
    let sealed = sealed.ok_or(ApprovalError::Tampered)?;
    Ok(message(number, &[&sealed.0]))
}

/// What was in an encrypted message, after the hash of the messages before.
struct Opened(Zeroizing<Vec<u8>>);

impl Opened {
    fn content(&self) -> &[u8] {
        &self.0[size_of::<[u8; 32]>()..]
    }
}

fn open_message(
    number: u8,
    key: &DevicePrivateKey,
    from: &PublicKey,
    purpose: &str,
    message: &Blob,
    before: &[Blob],
) -> Result<Opened, ApprovalError> {
    let sealed = Blob(content(message, number)?.to_vec());
    key.open_from(from, purpose, &sealed)
        .filter(|plaintext| plaintext.starts_with(&hash_messages(TRANSCRIPT, before)))
        .map(Opened)
        .ok_or(ApprovalError::Tampered)
}

fn hash_messages(purpose: &str, messages: &[Blob]) -> [u8; 32] {
    hash(purpose, messages.iter().map(|message| message.0.as_slice()))
}

/// Every part with its length, so that nothing can move from one to the next.
fn hash<'a>(purpose: &'a str, parts: impl IntoIterator<Item = &'a [u8]>) -> [u8; 32] {
    let mut hash = Sha256::new();
    for part in [purpose.as_bytes()].into_iter().chain(parts) {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    hash.finalize().into()
}

fn take<const N: usize>(bytes: &mut &[u8]) -> Result<[u8; N], ApprovalError> {
    let (taken, rest) = bytes.split_first_chunk().ok_or(ApprovalError::Tampered)?;
    *bytes = rest;
    Ok(*taken)
}

hide_in_debug!(
    ComparisonNumber,
    Newcomer,
    NewcomerCommitted,
    NewcomerCompared,
    NewcomerConfirmed,
    Approver,
    ApproverCompared
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_always_has_two_groups_of_three_digits() {
        for (number, text) in [(0, "000 000"), (7_042, "007 042"), (999_999, "999 999")] {
            assert_eq!(ComparisonNumber(number).to_string(), text);
        }
    }
}
