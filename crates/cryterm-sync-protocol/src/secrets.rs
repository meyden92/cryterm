use std::{fmt, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};
use zeroize::{Zeroize, Zeroizing};

use crate::encoding::{DecodeError, base64};

macro_rules! secret {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, PartialEq, Eq)]
        pub struct $name([u8; 32]);

        impl $name {
            pub fn new(bytes: [u8; 32]) -> Self {
                Self(bytes)
            }

            pub fn expose(&self) -> &[u8; 32] {
                &self.0
            }

            /// The secret as it is sent, in Base64.
            pub fn encode(&self) -> Zeroizing<String> {
                Zeroizing::new(base64::encode(&self.0))
            }
        }

        impl Drop for $name {
            fn drop(&mut self) {
                self.0.zeroize();
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(stringify!($name))
            }
        }

        impl FromStr for $name {
            type Err = DecodeError;

            fn from_str(text: &str) -> Result<Self, DecodeError> {
                base64::decode(text).map(Self)
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(&self.encode())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                Zeroizing::new(String::deserialize(deserializer)?)
                    .parse()
                    .map_err(D::Error::custom)
            }
        }
    };
}

secret! {
    /// Proves to the Sync Server which device sends a request, as
    /// `Authorization: Bearer <token>`.
    DeviceToken
}
secret! {
    /// Opens the Local Copy of one device after signing in.
    UnlockSecret
}
secret! {
    /// Proves to the Sync Server that the user knows the Recovery Code.
    RecoveryProof
}
