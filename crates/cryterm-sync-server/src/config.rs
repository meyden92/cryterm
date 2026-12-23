use std::{
    env::{self, VarError},
    fmt,
    net::SocketAddr,
};

use cryterm_sync_protocol::ServerAddress;
use sqlx::postgres::PgConnectOptions;

const DATABASE_URL: &str = "DATABASE_URL";
const DATABASE_URL_FORMAT: &str = "postgres://user:password@host:port/database";
const LISTEN_ADDR: &str = "CRYTERM_LISTEN_ADDR";
const LISTEN_ADDR_FORMAT: &str = "an IP address with a port";
const DEFAULT_LISTEN_ADDR: &str = "127.0.0.1:8080";
const PUBLIC_URL: &str = "CRYTERM_PUBLIC_URL";
const OIDC_ISSUER: &str = "CRYTERM_OIDC_ISSUER";
const ADDRESS_FORMAT: &str =
    "an address with https://, or with http:// for localhost and 127.0.0.1";
const OIDC_CLIENT_ID: &str = "CRYTERM_OIDC_CLIENT_ID";
const OIDC_CLIENT_ID_FORMAT: &str = "the ID of the client at the sign-in service";
const OIDC_CLIENT_SECRET: &str = "CRYTERM_OIDC_CLIENT_SECRET";
const OIDC_CLIENT_SECRET_FORMAT: &str = "the secret of the client at the sign-in service";

/// What the Sync Server needs to run.
pub struct Config {
    pub database_url: String,
    pub listen_addr: SocketAddr,
    /// Where devices and browsers reach the Sync Server.
    pub public_url: ServerAddress,
    pub oidc_issuer: ServerAddress,
    pub oidc_client_id: String,
    pub oidc_client_secret: String,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("database_url", &"<hidden>")
            .field("listen_addr", &self.listen_addr)
            .field("public_url", &self.public_url)
            .field("oidc_issuer", &self.oidc_issuer)
            .field("oidc_client_id", &self.oidc_client_id)
            .field("oidc_client_secret", &"<hidden>")
            .finish()
    }
}

/// A variable that keeps the Sync Server from starting. It names the variable
/// and never its value, which can hold credentials.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{variable} is not set, expected {expected}")]
    Missing {
        variable: &'static str,
        expected: &'static str,
    },
    #[error("{variable} is invalid, expected {expected}")]
    Invalid {
        variable: &'static str,
        expected: &'static str,
    },
}

impl Config {
    /// Reads the environment variables. Only `CRYTERM_LISTEN_ADDR` may be missing.
    pub fn from_env() -> Result<Self, ConfigError> {
        let database_url = read(DATABASE_URL, DATABASE_URL_FORMAT)?;
        if !is_postgres_url(&database_url) {
            return Err(ConfigError::Invalid {
                variable: DATABASE_URL,
                expected: DATABASE_URL_FORMAT,
            });
        }

        let listen_addr = match read(LISTEN_ADDR, LISTEN_ADDR_FORMAT) {
            Err(ConfigError::Missing { .. }) => DEFAULT_LISTEN_ADDR.to_owned(),
            other => other?,
        };
        let listen_addr = listen_addr.parse().map_err(|_| ConfigError::Invalid {
            variable: LISTEN_ADDR,
            expected: LISTEN_ADDR_FORMAT,
        })?;

        Ok(Self {
            database_url,
            listen_addr,
            public_url: read_address(PUBLIC_URL)?,
            oidc_issuer: read_address(OIDC_ISSUER)?,
            oidc_client_id: read_text(OIDC_CLIENT_ID, OIDC_CLIENT_ID_FORMAT)?,
            oidc_client_secret: read_text(OIDC_CLIENT_SECRET, OIDC_CLIENT_SECRET_FORMAT)?,
        })
    }
}

fn read_address(variable: &'static str) -> Result<ServerAddress, ConfigError> {
    ServerAddress::parse(&read(variable, ADDRESS_FORMAT)?).map_err(|_| ConfigError::Invalid {
        variable,
        expected: ADDRESS_FORMAT,
    })
}

fn read_text(variable: &'static str, expected: &'static str) -> Result<String, ConfigError> {
    let text = read(variable, expected)?;
    if text.is_empty() {
        return Err(ConfigError::Invalid { variable, expected });
    }
    Ok(text)
}

fn read(variable: &'static str, expected: &'static str) -> Result<String, ConfigError> {
    env::var(variable).map_err(|error| match error {
        VarError::NotPresent => ConfigError::Missing { variable, expected },
        VarError::NotUnicode(_) => ConfigError::Invalid { variable, expected },
    })
}

/// sqlx takes a URL with any scheme, so `localhost:5432/cryterm` would pass as
/// the scheme `localhost` and connect to the default database.
fn is_postgres_url(url: &str) -> bool {
    (url.starts_with("postgres://") || url.starts_with("postgresql://"))
        && url.parse::<PgConnectOptions>().is_ok()
}
