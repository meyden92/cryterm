use std::fmt;

use serde::{Deserialize, Serialize};
use url::{Host, Url};

/// The address of a Sync Server or a Sign-in Service, without a slash at the
/// end, so that a path can be appended.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ServerAddress(String);

/// Why an address cannot be used. It does not quote the address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AddressError {
    #[error("not the address of a server")]
    Invalid,
    #[error("only localhost and 127.0.0.1 can be reached without https://")]
    Unencrypted,
}

impl ServerAddress {
    /// Takes `sync.example.org` as well as `https://sync.example.org:8443/path/`.
    /// Only `localhost` and `127.0.0.1` may have `http://`.
    pub fn parse(address: &str) -> Result<Self, AddressError> {
        let address = address.trim();
        let url = if address.contains("://") {
            Url::parse(address)
        } else {
            Url::parse(&format!("https://{address}"))
        }
        .map_err(|_| AddressError::Invalid)?;

        let has_more_than_an_address = !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some();
        if has_more_than_an_address {
            return Err(AddressError::Invalid);
        }
        let is_this_device = match url.host() {
            Some(Host::Domain(domain)) => domain == "localhost",
            Some(Host::Ipv4(address)) => address.octets() == [127, 0, 0, 1],
            _ => false,
        };
        match url.scheme() {
            "https" => {}
            "http" if is_this_device => {}
            "http" => return Err(AddressError::Unencrypted),
            _ => return Err(AddressError::Invalid),
        }
        Ok(Self(url.as_str().trim_end_matches('/').to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Leaves the address out: it tells where the user's server is.
impl fmt::Debug for ServerAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ServerAddress")
    }
}

impl fmt::Display for ServerAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for ServerAddress {
    type Error = AddressError;

    fn try_from(address: String) -> Result<Self, AddressError> {
        Self::parse(&address)
    }
}

impl From<ServerAddress> for String {
    fn from(address: ServerAddress) -> Self {
        address.0
    }
}
