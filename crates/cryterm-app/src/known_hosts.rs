use cryterm_ssh::{HostKey, UnusableHostKey};
use cryterm_vault::{Contents, Host, HostId, KnownHost, VaultError};
use gpui_kit::{App, Entity, Task};

use crate::VaultState;

/// The host keys that the user has confirmed, in the open Vault. They belong to an
/// address, a port and the Jump Host on the way there, or `None` for a direct
/// connection. The window tells if a change cannot be written.
#[derive(Clone)]
pub struct KnownHosts {
    vault: Entity<VaultState>,
}

impl KnownHosts {
    pub(crate) fn new(vault: Entity<VaultState>) -> Self {
        Self { vault }
    }

    /// Without any, the user has to be asked. That is not the same as a key that
    /// cannot be read: one such key makes the result an error, so that nobody
    /// takes the Host for a new one. While the Vault is locked there are none, but
    /// neither can one be added.
    pub fn keys(
        &self,
        address: &str,
        port: u16,
        jump_host: Option<HostId>,
        cx: &App,
    ) -> Result<Vec<HostKey>, UnusableHostKey> {
        let contents = self.vault.read(cx).contents().into_iter();
        contents
            .flat_map(|contents| &contents.known_hosts)
            .filter(|known| is_for(known, address, port, jump_host))
            .flat_map(|known| &known.keys)
            .map(|key| HostKey::from_openssh(key))
            .collect()
    }

    /// Stores the answer of the user to the question about a new Host. Changes
    /// nothing if a key is known by then, because the question said that there is
    /// none.
    pub fn trust(
        &self,
        address: &str,
        port: u16,
        jump_host: Option<HostId>,
        key: HostKey,
        cx: &mut App,
    ) -> Task<Result<(), VaultError>> {
        let confirmed = KnownHost {
            address: address.to_owned(),
            port,
            jump_host,
            keys: vec![key.to_openssh()],
        };
        let change = move |contents: &mut Contents| {
            let is_same = |known: &KnownHost| is_for(known, &confirmed.address, port, jump_host);
            let known_hosts = &mut contents.known_hosts;
            if !known_hosts
                .iter()
                .any(|known| is_same(known) && !known.keys.is_empty())
            {
                known_hosts.retain(|known| !is_same(known));
                known_hosts.push(confirmed);
            }
        };
        self.vault.update(cx, |vault, cx| vault.change(change, cx))
    }

    /// Makes the next connection ask again, also if a key cannot be read.
    pub fn forget(
        &self,
        address: &str,
        port: u16,
        jump_host: Option<HostId>,
        cx: &mut App,
    ) -> Task<Result<(), VaultError>> {
        let address = address.to_owned();
        let is_other = move |known: &KnownHost| !is_for(known, &address, port, jump_host);
        let change = |contents: &mut Contents| contents.known_hosts.retain(is_other);
        self.vault.update(cx, |vault, cx| vault.change(change, cx))
    }

    /// Takes away only this key, which is given as it is in the Vault. If it was the
    /// last one, the next connection asks again.
    pub fn forget_key(
        &self,
        address: &str,
        port: u16,
        jump_host: Option<HostId>,
        key: &str,
        cx: &mut App,
    ) -> Task<Result<(), VaultError>> {
        let (address, key) = (address.to_owned(), key.to_owned());
        let change = move |contents: &mut Contents| {
            contents.known_hosts.retain_mut(|known| {
                if !is_for(known, &address, port, jump_host) {
                    return true;
                }
                known.keys.retain(|other| *other != key);
                !known.keys.is_empty()
            });
        };
        self.vault.update(cx, |vault, cx| vault.change(change, cx))
    }
}

/// What a host key counts for.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct KnownPlace {
    pub address: String,
    pub port: u16,
    pub jump_host: Option<HostId>,
}

impl KnownPlace {
    pub fn of(host: &Host) -> Self {
        Self {
            address: host.address.clone(),
            port: host.port,
            jump_host: host.jump_host,
        }
    }
}

/// How a host key from a file relates to the confirmed ones of the same place, which
/// an outdated line must not weaken.
pub(crate) enum Comparison {
    /// The place has no key of this kind.
    New,
    Known,
    /// The place has another key of this kind.
    Differs,
    /// The place has a key that cannot be read.
    Unreadable,
}

pub(crate) fn compare_known_key(
    known_hosts: &[KnownHost],
    place: &KnownPlace,
    key: &HostKey,
) -> Comparison {
    let KnownPlace {
        address,
        port,
        jump_host,
    } = place;
    let stored = known_hosts.iter();
    let stored = stored.filter(|known| is_for(known, address, *port, *jump_host));
    let stored = stored.flat_map(|known| &known.keys);
    let stored: Result<Vec<_>, _> = stored.map(|key| HostKey::from_openssh(key)).collect();
    match stored {
        Err(_) => Comparison::Unreadable,
        Ok(stored) if stored.contains(key) => Comparison::Known,
        Ok(stored) if stored.iter().any(|k| k.key_type() == key.key_type()) => Comparison::Differs,
        Ok(_) => Comparison::New,
    }
}

/// The host keys that an import offers for one place.
pub(crate) struct OfferedKeys<'a> {
    pub new: Vec<&'a HostKey>,
    /// Why the others are not taken over, except for those that are there already.
    pub left_out: Vec<String>,
}

pub(crate) fn compare_known_keys<'a>(
    contents: &Contents,
    place: &KnownPlace,
    offered: &'a [HostKey],
) -> OfferedKeys<'a> {
    let mut keys = OfferedKeys {
        new: Vec::new(),
        left_out: Vec::new(),
    };
    for key in offered {
        let reason = match compare_known_key(&contents.known_hosts, place, key) {
            Comparison::Known => continue,
            Comparison::New => {
                keys.new.push(key);
                continue;
            }
            Comparison::Differs => {
                let kind = key.key_type();
                format!("{kind} host key left out: it differs from the confirmed one")
            }
            Comparison::Unreadable => {
                "host keys left out: the confirmed one cannot be read".to_owned()
            }
        };
        if !keys.left_out.contains(&reason) {
            keys.left_out.push(reason);
        }
    }
    keys
}

/// Adds those that are new and tells why others are left out.
pub(crate) fn add_known_keys(
    contents: &mut Contents,
    place: &KnownPlace,
    offered: &[HostKey],
) -> Vec<String> {
    let OfferedKeys { new, left_out } = compare_known_keys(contents, place, offered);
    let new: Vec<_> = new.into_iter().map(HostKey::to_openssh).collect();
    let KnownPlace {
        address,
        port,
        jump_host,
    } = place;
    let mut known_hosts = contents.known_hosts.iter_mut();
    match known_hosts.find(|known| is_for(known, address, *port, *jump_host)) {
        Some(known) => known.keys.extend(new),
        None if new.is_empty() => {}
        None => contents.known_hosts.push(KnownHost {
            address: address.clone(),
            port: *port,
            jump_host: *jump_host,
            keys: new,
        }),
    }
    left_out
}

fn is_for(known: &KnownHost, address: &str, port: u16, jump_host: Option<HostId>) -> bool {
    known.address.eq_ignore_ascii_case(address)
        && known.port == port
        && known.jump_host == jump_host
}
