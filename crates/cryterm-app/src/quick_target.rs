use std::{
    fmt,
    net::{Ipv4Addr, Ipv6Addr},
};

use cryterm_ssh::local_user;

use crate::hosts::{DEFAULT_PORT, address_with_port};

/// Where Quick Connect leads. Stays out of logs, so it has no `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct QuickTarget {
    pub user: String,
    pub address: String,
    pub port: u16,
    /// Whether the user has given nothing else, so that the address may be the name of
    /// a Host.
    pub may_be_name: bool,
}

impl fmt::Display for QuickTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&user_at_address(&self.user, &self.address, self.port))
    }
}

/// The spelling that [`parse_quick_target`] understands.
pub(crate) fn user_at_address(user: &str, address: &str, port: u16) -> String {
    if port != DEFAULT_PORT && address.contains(':') {
        return format!("{user}@[{address}]:{port}");
    }
    format!("{user}@{}", address_with_port(address, port))
}

/// Why a text is no [`QuickTarget`]. Shown to the user, but not for a log either.
#[derive(Clone, PartialEq, Eq)]
pub enum QuickTargetError {
    /// An option of `ssh` besides `-p` and `-l`.
    Option(String),
    /// The first word after the address.
    Command(String),
    NoUser,
    /// It is not repeated, because it may contain a password.
    BadUser,
    NoAddress,
    BadAddress(String),
    /// Ends like an IPv4 address, but is none.
    UnfinishedAddress(String),
    NoPort,
    BadPort(String),
}

impl fmt::Display for QuickTargetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Option(option) if option == "-J" => {
                f.write_str("-J is not supported here. Save the host to use a jump host.")
            }
            Self::Option(option) => write!(f, "{option} is not supported here."),
            Self::Command(word) => write!(
                f,
                "“{word}” is not supported here. Nothing can follow the address."
            ),
            Self::NoUser => f.write_str("The user is missing."),
            Self::BadUser => f.write_str("A user cannot contain “:” or “/”."),
            Self::NoAddress => f.write_str("The address is missing."),
            Self::BadAddress(address) => write!(f, "“{address}” is not an address."),
            Self::UnfinishedAddress(address) => {
                write!(f, "“{address}” is not a complete IP address.")
            }
            Self::NoPort => f.write_str("The port is missing."),
            Self::BadPort(port) => {
                write!(f, "“{port}” is not a port. Ports go from 1 to 65535.")
            }
        }
    }
}

/// Reads `user@host`, also with a port, and the `ssh` command with `-p` and `-l`. As
/// there, the first of two users or ports counts. `None` for everything else, which is
/// an ordinary search.
pub fn parse_quick_target(text: &str) -> Option<Result<QuickTarget, QuickTargetError>> {
    let mut words = text.split_whitespace().peekable();
    let is_command = *words.peek()? == "ssh";
    if is_command {
        words.next();
        words.peek()?;
    } else if !words.peek()?.contains('@') {
        return None;
    }
    match read(words, is_command) {
        // Someone looks for a Host by the start of its address.
        Err(QuickTargetError::UnfinishedAddress(_)) if !is_command => None,
        target => Some(target),
    }
}

fn read<'a>(
    mut words: impl Iterator<Item = &'a str>,
    is_command: bool,
) -> Result<QuickTarget, QuickTargetError> {
    let (mut user, mut address, mut port) = (None, None, None);
    while let Some(word) = words.next() {
        if let Some(option) = word.strip_prefix('-') {
            let mut option = option.chars();
            let name = option.next();
            let value = Some(option.as_str()).filter(|value| !value.is_empty());
            let mut value = || value.or_else(|| words.next()).unwrap_or_default();
            match name {
                Some('l') => {
                    let value = read_user(value())?;
                    user.get_or_insert(value);
                }
                Some('p') => {
                    let value = read_port(value())?;
                    port.get_or_insert(value);
                }
                name => {
                    let name = name.map(String::from).unwrap_or_default();
                    return Err(QuickTargetError::Option(format!("-{name}")));
                }
            }
        } else if address.is_some() {
            return Err(QuickTargetError::Command(word.to_owned()));
        } else {
            // The name of a user may contain an @ itself.
            let place = match word.rsplit_once('@') {
                Some((before, place)) => {
                    let before = read_user(before)?;
                    user.get_or_insert(before);
                    place
                }
                None => word,
            };
            let (place, port_after) = split_port(place);
            address = Some(read_address(place)?);
            if let Some(port_after) = port_after {
                let port_after = read_port(port_after)?;
                port.get_or_insert(port_after);
            }
        }
    }
    let address = address.ok_or(QuickTargetError::NoAddress)?;
    let may_be_name = is_command && user.is_none() && port.is_none();
    Ok(QuickTarget {
        user: match user {
            Some(user) => user,
            None => read_user(&local_user())?,
        },
        address,
        port: port.unwrap_or(DEFAULT_PORT),
        may_be_name,
    })
}

fn read_user(user: &str) -> Result<String, QuickTargetError> {
    if user.is_empty() {
        return Err(QuickTargetError::NoUser);
    }
    match user.contains([':', '/']) {
        true => Err(QuickTargetError::BadUser),
        false => Ok(user.to_owned()),
    }
}

/// An IPv6 address needs brackets to have a port.
fn split_port(place: &str) -> (&str, Option<&str>) {
    if let Some(end) = place.rfind(']') {
        let (address, port) = place.split_at(end + 1);
        return match port.strip_prefix(':') {
            Some(port) => (address, Some(port)),
            None => (place, None),
        };
    }
    match place.split_once(':') {
        Some((address, port)) if !port.contains(':') => (address, Some(port)),
        _ => (place, None),
    }
}

fn read_address(address: &str) -> Result<String, QuickTargetError> {
    if address.is_empty() {
        return Err(QuickTargetError::NoAddress);
    }
    let bare = address.strip_prefix('[').and_then(|a| a.strip_suffix(']'));
    if bare.is_some() || address.contains(':') {
        let bare = bare.unwrap_or(address);
        // A link-local address names the network interface as well.
        let ip = bare.split_once('%').map_or(bare, |(ip, _)| ip);
        return match ip.parse::<Ipv6Addr>() {
            Ok(_) => Ok(bare.to_owned()),
            Err(_) => Err(QuickTargetError::BadAddress(address.to_owned())),
        };
    }
    let is_allowed = |c: char| c.is_alphanumeric() || matches!(c, '-' | '.' | '_');
    if !address.chars().all(is_allowed) {
        return Err(QuickTargetError::BadAddress(address.to_owned()));
    }
    let end = address.strip_suffix('.').unwrap_or(address);
    let end = end.rsplit('.').next().unwrap_or_default();
    let is_ip = end.bytes().all(|byte| byte.is_ascii_digit());
    match is_ip && address.parse::<Ipv4Addr>().is_err() {
        true => Err(QuickTargetError::UnfinishedAddress(address.to_owned())),
        false => Ok(address.to_owned()),
    }
}

fn read_port(port: &str) -> Result<u16, QuickTargetError> {
    if port.is_empty() {
        return Err(QuickTargetError::NoPort);
    }
    // Rust would accept a plus sign.
    let is_number = port.bytes().all(|byte| byte.is_ascii_digit());
    let number = port.parse().ok().filter(|port| is_number && *port != 0);
    number.ok_or_else(|| QuickTargetError::BadPort(port.to_owned()))
}
