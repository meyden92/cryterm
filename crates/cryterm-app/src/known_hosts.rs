use cryterm_ssh::{HostKey, UnusableHostKey};
use cryterm_vault::{Contents, HostId, KnownHost, VaultError};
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
}

/// Adds host keys that the user has imported for a direct connection. Confirmed
/// ones stay, and nothing is added beside one that cannot be read.
pub(crate) fn add_known_keys(contents: &mut Contents, address: &str, port: u16, keys: &[HostKey]) {
    let is_same = |known: &KnownHost| is_for(known, address, port, None);
    let stored = contents.known_hosts.iter().filter(|known| is_same(known));
    let stored = stored.flat_map(|known| &known.keys);
    let stored: Result<Vec<_>, _> = stored.map(|key| HostKey::from_openssh(key)).collect();
    let Ok(stored) = stored else {
        return;
    };
    let new = keys.iter().filter(|key| !stored.contains(key));
    let new: Vec<_> = new.map(HostKey::to_openssh).collect();
    if new.is_empty() {
        return;
    }
    match contents.known_hosts.iter_mut().find(|known| is_same(known)) {
        Some(known) => known.keys.extend(new),
        None => contents.known_hosts.push(KnownHost {
            address: address.to_owned(),
            port,
            jump_host: None,
            keys: new,
        }),
    }
}

fn is_for(known: &KnownHost, address: &str, port: u16, jump_host: Option<HostId>) -> bool {
    known.address.eq_ignore_ascii_case(address)
        && known.port == port
        && known.jump_host == jump_host
}
