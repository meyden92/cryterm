use std::{ffi::OsString, path::PathBuf};

use cryterm_ssh::{KeyError, PrivateKey, SessionTimings, load_private_key};

pub const USAGE: &str =
    "Usage: cryterm [--host <address> [--port <port>] --user <name> --identity <key file>]";

const DEFAULT_PORT: u16 = 22;

/// How to reach a Host and log in to it. The start arguments name one that is
/// not in the Vault.
#[derive(Clone)]
pub struct LaunchTarget {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub key: PrivateKey,
    /// Not an argument, but tests need shorter ones.
    pub timings: SessionTimings,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum LaunchError {
    #[error("unknown argument {0:?}")]
    UnknownArgument(OsString),
    #[error("{0} needs a value")]
    MissingValue(&'static str),
    #[error("{0} is missing")]
    MissingArgument(&'static str),
    #[error("{argument} cannot be {value:?}")]
    InvalidValue {
        argument: &'static str,
        value: OsString,
    },
    #[error("cannot use the key file {}: {reason}", path.display())]
    Key { path: PathBuf, reason: KeyError },
}

impl LaunchTarget {
    /// The usual way to write who logs in where, such as "root@192.0.2.1".
    pub(crate) fn user_at_host(&self) -> String {
        format!("{}@{}", self.user, self.host)
    }

    /// Reads the start arguments, without the name of the program, and the
    /// key file. Without any argument there is no target.
    pub fn from_args(
        args: impl IntoIterator<Item = OsString>,
    ) -> Result<Option<Self>, LaunchError> {
        let mut args = args.into_iter().peekable();
        if args.peek().is_none() {
            return Ok(None);
        }

        let mut host = None;
        let mut port = DEFAULT_PORT;
        let mut user = None;
        let mut identity = None;
        while let Some(name) = args.next() {
            let mut value = |argument| args.next().ok_or(LaunchError::MissingValue(argument));
            match name.to_str() {
                Some("--host") => host = Some(text("--host", value("--host")?)?),
                Some("--port") => port = port_number("--port", value("--port")?)?,
                Some("--user") => user = Some(text("--user", value("--user")?)?),
                Some("--identity") => identity = Some(PathBuf::from(value("--identity")?)),
                _ => return Err(LaunchError::UnknownArgument(name)),
            }
        }

        let host = host.ok_or(LaunchError::MissingArgument("--host"))?;
        let user = user.ok_or(LaunchError::MissingArgument("--user"))?;
        let path = identity.ok_or(LaunchError::MissingArgument("--identity"))?;
        let key = load_private_key(&path).map_err(|reason| LaunchError::Key { path, reason })?;
        Ok(Some(Self {
            host,
            port,
            user,
            key,
            timings: SessionTimings::default(),
        }))
    }
}

fn text(argument: &'static str, value: OsString) -> Result<String, LaunchError> {
    match value.to_str() {
        Some(text) if !text.is_empty() => Ok(text.to_owned()),
        _ => Err(LaunchError::InvalidValue { argument, value }),
    }
}

fn port_number(argument: &'static str, value: OsString) -> Result<u16, LaunchError> {
    match value.to_str().and_then(|text| text.parse().ok()) {
        Some(port) if port != 0 => Ok(port),
        _ => Err(LaunchError::InvalidValue { argument, value }),
    }
}
