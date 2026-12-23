//! Bytes as text, for `#[serde(with = "…")]`.

/// A text that is not the expected number of bytes in hex or Base64. It does
/// not quote the text, which can be a secret.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("expected {length} bytes in {encoding}")]
pub struct DecodeError {
    pub(crate) length: usize,
    pub(crate) encoding: &'static str,
}

pub(crate) mod hex {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    use super::DecodeError;

    pub fn encode(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    pub fn decode<const N: usize>(text: &str) -> Result<[u8; N], DecodeError> {
        let error = DecodeError {
            length: N,
            encoding: "hex",
        };
        // `from_str_radix` alone would take a sign as well.
        if text.len() != 2 * N || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(error);
        }
        let mut bytes = [0; N];
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&text[2 * index..2 * index + 2], 16).map_err(|_| error)?;
        }
        Ok(bytes)
    }

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>, const N: usize>(
        deserializer: D,
    ) -> Result<[u8; N], D::Error> {
        decode(&String::deserialize(deserializer)?).map_err(D::Error::custom)
    }
}

pub(crate) mod base64 {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde::{Deserialize, Deserializer, Serializer, de::Error};
    use zeroize::Zeroizing;

    use super::DecodeError;

    pub fn encode(bytes: &[u8]) -> String {
        STANDARD.encode(bytes)
    }

    pub fn decode<const N: usize>(text: &str) -> Result<[u8; N], DecodeError> {
        let error = DecodeError {
            length: N,
            encoding: "Base64",
        };
        // Can be a secret, so nothing of it is left behind.
        let bytes = Zeroizing::new(STANDARD.decode(text).map_err(|_| error)?);
        bytes.as_slice().try_into().map_err(|_| error)
    }

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>, const N: usize>(
        deserializer: D,
    ) -> Result<[u8; N], D::Error> {
        decode(&String::deserialize(deserializer)?).map_err(D::Error::custom)
    }

    pub fn deserialize_vec<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<u8>, D::Error> {
        STANDARD
            .decode(String::deserialize(deserializer)?)
            .map_err(|_| D::Error::custom("expected Base64"))
    }
}
