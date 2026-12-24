use std::array;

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

/// The key that the content of one Vault is encrypted with.
///
/// It is boxed and written only in there, because moving an array leaves a copy
/// behind.
pub struct VaultKey(Box<Zeroizing<[u8; 32]>>);

impl VaultKey {
    pub fn from_bytes(bytes: &[u8; 32]) -> Self {
        let mut key = Self::zeros();
        key.0.copy_from_slice(bytes);
        key
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// The key as text, for a store that takes nothing else.
    pub fn to_hex(&self) -> SecretText {
        // A String that grows would leave a part of the key behind.
        let mut digits = Zeroizing::new(String::with_capacity(64));
        for byte in self.as_bytes() {
            for digit in [byte >> 4, byte & 0xf] {
                digits.push(char::from(HEX_DIGITS[usize::from(digit)]));
            }
        }
        SecretText(digits)
    }

    /// `None` if the text does not come from [`VaultKey::to_hex`].
    pub fn from_hex(text: &SecretText) -> Option<Self> {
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

    pub(crate) fn random() -> Self {
        let mut key = Self::zeros();
        fill_random(key.0.as_mut_slice());
        key
    }

    fn zeros() -> Self {
        Self(Box::new(Zeroizing::new([0; 32])))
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
