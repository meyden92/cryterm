use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

use crate::encoding::{DecodeError, hex};

macro_rules! id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub struct $name(#[serde(with = "hex")] pub [u8; 16]);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&hex::encode(&self.0))
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({self})", stringify!($name))
            }
        }

        impl FromStr for $name {
            type Err = DecodeError;

            fn from_str(text: &str) -> Result<Self, DecodeError> {
                hex::decode(text).map(Self)
            }
        }
    };
}

id! {
    /// A device, which chooses its ID itself.
    DeviceId
}
id! {
    /// A Vault, from its creation on and on all devices.
    VaultId
}
id! {
    /// One state of the Vault on the Sync Server, which chooses the ID at
    /// random. It does not tell which of two states is newer.
    StateId
}
id! {
    /// One Device Approval, for which the Sync Server chooses the ID at random. A device
    /// that asks again gets another one.
    ApprovalId
}

/// Which key the Vault is encrypted with. The number grows with every new key,
/// the ID tells two keys with the same number apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct KeyGeneration {
    pub number: u32,
    #[serde(with = "hex")]
    pub id: [u8; 16],
}
