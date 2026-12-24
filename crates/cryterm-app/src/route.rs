//! The way to a Host over its Jump Hosts.

use std::fmt;

use cryterm_vault::{Contents, Host, HostId, Login, PortForward};

use crate::hosts::NoAccess;

/// Why there is no way to a Host. Its name may be an address, so this has no `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub enum RouteError {
    /// A Jump Host is gone.
    Missing,
    InTrash {
        name: String,
    },
    Loop,
}

/// Why nobody can connect to a Host.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Obstacle {
    /// The Host is gone.
    MissingHost,
    HostInTrash {
        name: String,
    },
    Route(RouteError),
    /// `jump_host` is the name of the one on the way, or `None` for the Host itself.
    Login {
        jump_host: Option<String>,
        reason: NoAccess,
    },
}

/// One of the Hosts on the way, and how to log in to it.
pub(crate) struct Waypoint {
    pub host: Host,
    pub login: Login,
}

impl fmt::Display for Obstacle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingHost => f.write_str("The host is no longer in the vault."),
            Self::HostInTrash { name } => write!(f, "The host {name} is in the trash."),
            Self::Route(RouteError::Missing) => {
                f.write_str("A jump host on the way to this host is no longer in the vault.")
            }
            Self::Route(RouteError::InTrash { name }) => {
                write!(f, "The jump host {name} is in the trash.")
            }
            Self::Route(RouteError::Loop) => {
                f.write_str("The jump hosts of this host lead in a circle.")
            }
            Self::Login { jump_host, reason } => {
                let host = jump_host.as_deref().unwrap_or("this host");
                match reason {
                    NoAccess::NoUser => {
                        let host = jump_host.as_deref().unwrap_or("This host");
                        write!(f, "{host} has no user to log in as.")
                    }
                    NoAccess::KeyInTrash => write!(f, "The key of {host} is in the trash."),
                    NoAccess::IdentityInTrash => {
                        write!(f, "The identity of {host} is in the trash.")
                    }
                }
            }
        }
    }
}

/// The Host and its Jump Hosts as far as they are there, also those in the Trash.
/// Begins with the Host. The error tells why there is no first one.
fn follow<'a>(contents: &'a Contents, host: &'a Host) -> (Vec<&'a Host>, Option<RouteError>) {
    let mut hosts = vec![host];
    let mut next = host.jump_host;
    while let Some(id) = next {
        if hosts.iter().any(|host| host.id == id) {
            return (hosts, Some(RouteError::Loop));
        }
        let Some(host) = contents.hosts.iter().find(|host| host.id == id) else {
            return (hosts, Some(RouteError::Missing));
        };
        hosts.push(host);
        next = host.jump_host;
    }
    (hosts, None)
}

/// The Jump Hosts in the order of the way, and then the Host itself.
pub(crate) fn route<'a>(
    contents: &'a Contents,
    host: &'a Host,
) -> Result<Vec<&'a Host>, RouteError> {
    let (mut hosts, error) = follow(contents, host);
    let mut jump_hosts = hosts[1..].iter();
    if let Some(deleted) = jump_hosts.find(|host| host.deleted_at.is_some()) {
        let name = deleted.name.clone();
        return Err(RouteError::InTrash { name });
    }
    hosts.reverse();
    error.map_or(Ok(hosts), Err)
}

/// Where a way goes along: the address in lower case, the port and the user.
pub(crate) type Leg = (String, u16, String);

/// The Host and its Jump Hosts without their IDs, which joining a sync may replace. `None`
/// if one of them is missing: the rest may lead to another machine.
pub(crate) fn way(contents: &Contents, host: &Host) -> Option<Vec<Leg>> {
    let (hosts, None) = follow(contents, host) else {
        return None;
    };
    let legs = hosts.into_iter().map(|host| {
        let login = contents.login(host);
        let user = login.map(|login| login.user.clone()).unwrap_or_default();
        (host.address.to_lowercase(), host.port, user)
    });
    Some(legs.collect())
}

/// Those over which a way to the Host can lead, or `None` for a new Host.
pub(crate) fn jump_host_choices(contents: &Contents, id: Option<HostId>) -> Vec<&Host> {
    let hosts = contents.hosts.iter();
    let hosts = hosts.filter(|host| host.deleted_at.is_none());
    let choices = hosts.filter(|host| {
        let (way, error) = follow(contents, host);
        error != Some(RouteError::Loop) && !way.iter().any(|host| Some(host.id) == id)
    });
    choices.collect()
}

/// What the user reads where a Jump Host may be.
pub(crate) fn jump_host_name(contents: &Contents, id: HostId) -> String {
    match contents.hosts.iter().find(|host| host.id == id) {
        None => "Missing host".to_owned(),
        Some(host) if host.deleted_at.is_some() => format!("{} (in the trash)", host.name),
        Some(host) => host.name.clone(),
    }
}

/// Names the Jump Hosts in the order of the way, also if nobody can take it. `None`
/// for a direct connection.
pub(crate) fn through(contents: &Contents, host: &Host) -> Option<String> {
    let (hosts, _) = follow(contents, host);
    let jump_hosts = hosts.iter().rev().filter_map(|host| host.jump_host);
    let names: Vec<_> = jump_hosts.map(|id| jump_host_name(contents, id)).collect();
    (!names.is_empty()).then(|| names.join(ARROW))
}

/// The Hosts that have this one as their Jump Host, without those in the Trash.
pub(crate) fn dependents(contents: &Contents, id: HostId) -> Vec<Host> {
    let hosts = contents.hosts.iter();
    let hosts = hosts.filter(|host| host.deleted_at.is_none());
    let dependents = hosts.filter(|host| host.jump_host == Some(id));
    dependents.cloned().collect()
}

/// The Port Forwards that lead over this Host, without those in the Trash.
pub(crate) fn port_forwards_through(contents: &Contents, host: HostId) -> Vec<PortForward> {
    let forwards = contents.port_forwards.iter();
    let forwards = forwards.filter(|forward| forward.deleted_at.is_none());
    forwards
        .filter(|forward| forward.host == host)
        .cloned()
        .collect()
}

/// Tells before a Host moves to the Trash what does not work without it. `None` if
/// nothing depends on it.
pub(crate) fn needed_by(contents: &Contents, host: HostId, name: &str) -> Option<String> {
    let remedy = format!("{name} is restored or you choose another way");
    let hosts = cut_off(&dependents(contents, host), name, &remedy);
    let remedy = format!("{name} is restored or you choose another host");
    let forwards = port_forwards_through(contents, host);
    sentences([hosts, cannot_start(&forwards, "it", &remedy)])
}

pub(crate) fn sentences(sentences: [Option<String>; 2]) -> Option<String> {
    let sentences: Vec<_> = sentences.into_iter().flatten().collect();
    (!sentences.is_empty()).then(|| sentences.join(" "))
}

/// Tells before a Host is deleted which Port Forwards need it. `remedy` is what helps
/// then. `None` if there are none.
pub(crate) fn cannot_start(forwards: &[PortForward], host: &str, remedy: &str) -> Option<String> {
    let names: Vec<_> = forwards.iter().map(|it| it.name.as_str()).collect();
    let names = name_list(&names)?;
    let (forwards, need) = match forwards.len() {
        1 => ("forward", "needs"),
        _ => ("forwards", "need"),
    };
    Some(format!(
        "The port {forwards} {names} {need} {host} and cannot start until {remedy}."
    ))
}

/// Tells before a Host is deleted who cannot connect without it. `remedy` is what
/// helps then. `None` if nobody depends on it.
pub(crate) fn cut_off(dependents: &[Host], jump_host: &str, remedy: &str) -> Option<String> {
    let names: Vec<_> = dependents.iter().map(|host| host.name.as_str()).collect();
    let names = name_list(&names)?;
    let (connect, they) = match dependents.len() {
        1 => ("connects", "It"),
        _ => ("connect", "They"),
    };
    Some(format!(
        "{names} {connect} through {jump_host}. {they} cannot connect until {remedy}."
    ))
}

const NAMED_IN_LIST: usize = 5;

/// The names in a sentence, but not all of many. `None` without any.
pub(crate) fn name_list(names: &[&str]) -> Option<String> {
    let mut named: Vec<_> = names.iter().copied().take(NAMED_IN_LIST).collect();
    let last = match names.len() - named.len() {
        0 => named.pop()?.to_owned(),
        more => format!("{more} more"),
    };
    Some(match named.is_empty() {
        true => last,
        false => format!("{} and {last}", named.join(", ")),
    })
}

/// Between two Hosts on a way.
pub(crate) const ARROW: &str = " → ";
