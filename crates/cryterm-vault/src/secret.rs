use std::array;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};
use unicode_normalization::UnicodeNormalization;
use zeroize::Zeroizing;

use crate::{
    crypto::{fill_random, random},
    hide_in_debug,
};

const MIN_PASSWORD_CHARS: usize = 12;

/// The digits of Crockford's Base32, five bits each.
const RECOVERY_CODE_DIGITS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const RECOVERY_CODE_LENGTH: usize = 32;

const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PasswordError {
    #[error("the password needs at least {MIN_PASSWORD_CHARS} characters")]
    TooShort,
}

/// A password that opens a file, such as the Master Password.
pub struct Password(Zeroizing<String>);

impl Password {
    /// Normalizes to Unicode NFC, because systems compose umlauts differently.
    pub fn new(text: &str) -> Result<Self, PasswordError> {
        // NFC makes UTF-8 at most three times as long. A String that grows
        // would leave a part of the password behind.
        let mut normalized = Zeroizing::new(String::with_capacity(text.len() * 3));
        normalized.extend(text.nfc());
        if normalized.chars().count() < MIN_PASSWORD_CHARS {
            return Err(PasswordError::TooShort);
        }
        Ok(Self(normalized))
    }

    pub(crate) fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

/// The Recovery Code: 160 random bits as 32 digits.
#[derive(Clone, PartialEq, Eq)]
pub struct RecoveryCode(Zeroizing<String>);

impl RecoveryCode {
    pub(crate) fn random() -> Self {
        // 256 is a multiple of 32, so every digit is equally likely.
        let bytes = random::<RECOVERY_CODE_LENGTH>();
        let mut digits = Zeroizing::new(String::with_capacity(RECOVERY_CODE_LENGTH));
        digits.extend(
            bytes
                .iter()
                .map(|byte| char::from(RECOVERY_CODE_DIGITS[usize::from(byte % 32)])),
        );
        Self(digits)
    }

    /// Reads a code as typed: the case, spaces and hyphens do not matter, and
    /// neither do letters mistaken for the digits 0 and 1. `None` if it is not
    /// a complete code.
    pub fn parse(text: &str) -> Option<Self> {
        let mut digits = Zeroizing::new(String::with_capacity(RECOVERY_CODE_LENGTH));
        for typed in text.chars() {
            let digit = match typed.to_ascii_uppercase() {
                '-' => continue,
                space if space.is_whitespace() => continue,
                'O' => '0',
                'I' | 'L' => '1',
                other => other,
            };
            let known = RECOVERY_CODE_DIGITS.iter().any(|&d| char::from(d) == digit);
            if !known || digits.len() == RECOVERY_CODE_LENGTH {
                return None;
            }
            digits.push(digit);
        }
        (digits.len() == RECOVERY_CODE_LENGTH).then_some(Self(digits))
    }

    /// The code in four digits each, as the user writes it down.
    pub fn groups(&self) -> [&str; 8] {
        array::from_fn(|group| &self.0[group * 4..][..4])
    }

    pub(crate) fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

impl Serialize for RecoveryCode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for RecoveryCode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = Zeroizing::new(String::deserialize(deserializer)?);
        Self::parse(&text).ok_or_else(|| D::Error::custom("not a recovery code"))
    }
}

/// The key that the content of one Vault is encrypted with.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct VaultKey(SecretBytes);

impl VaultKey {
    pub fn from_bytes(bytes: &[u8; 32]) -> Self {
        let mut key = SecretBytes::zeros();
        key.0.copy_from_slice(bytes);
        Self(key)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        self.0.as_bytes()
    }

    /// The key as text, for a store that takes nothing else.
    pub fn to_hex(&self) -> SecretText {
        self.0.to_hex()
    }

    /// `None` if the text does not come from [`VaultKey::to_hex`].
    pub fn from_hex(text: &SecretText) -> Option<Self> {
        SecretBytes::from_hex(text).map(Self)
    }

    pub(crate) fn random() -> Self {
        Self(SecretBytes::random())
    }
}

/// A key of 32 bytes, as hexadecimal text in the file.
///
/// It is boxed and written only in there, because moving an array leaves a copy
/// behind.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct SecretBytes(Box<Zeroizing<[u8; 32]>>);

impl SecretBytes {
    pub(crate) fn random() -> Self {
        let mut bytes = Self::zeros();
        fill_random(bytes.0.as_mut_slice());
        bytes
    }

    pub(crate) fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    fn zeros() -> Self {
        Self(Box::new(Zeroizing::new([0; 32])))
    }

    fn to_hex(&self) -> SecretText {
        // A String that grows would leave a part of the key behind.
        let mut digits = Zeroizing::new(String::with_capacity(64));
        for byte in self.as_bytes() {
            for digit in [byte >> 4, byte & 0xf] {
                digits.push(char::from(HEX_DIGITS[usize::from(digit)]));
            }
        }
        SecretText(digits)
    }

    fn from_hex(text: &SecretText) -> Option<Self> {
        let value = |digit: &u8| HEX_DIGITS.iter().position(|known| known == digit);
        let digits = text.as_str().as_bytes();
        if digits.len() != 64 {
            return None;
        }
        let mut key = Self::zeros();
        for (byte, pair) in key.0.iter_mut().zip(digits.chunks(2)) {
            *byte = (value(&pair[0])? << 4 | value(&pair[1])?) as u8;
        }
        Some(key)
    }
}

impl Serialize for SecretBytes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.to_hex().as_str())
    }
}

impl<'de> Deserialize<'de> for SecretBytes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = SecretText::new(String::deserialize(deserializer)?);
        Self::from_hex(&text).ok_or_else(|| D::Error::custom("not a key in hex"))
    }
}

/// A text that is overwritten when it is dropped, such as a private key.
pub struct SecretText(Zeroizing<String>);

impl SecretText {
    pub fn new(text: String) -> Self {
        Self(Zeroizing::new(text))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

hide_in_debug!(Password, RecoveryCode, VaultKey, SecretText);
