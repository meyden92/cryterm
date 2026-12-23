use std::{io, path::Path};

use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;
use ssh_key::known_hosts::{HostPatterns, KnownHosts, Marker};
use ssh2_config::HostClause;

use crate::{
    HostKey,
    file::{self, MAX_CONFIG_SIZE},
    key::is_supported,
};

const STANDARD_PORT: u16 = 22;

/// The host keys from a `known_hosts` file.
pub struct KnownHostsFile {
    trusted: Vec<Entry>,
    revoked: Vec<Entry>,
}

struct Entry {
    hosts: HostPatterns,
    key: HostKey,
}

/// Reads a `known_hosts` file. Lines that cannot be read are left out, and so
/// are certificate authorities.
pub fn read_known_hosts(path: &Path) -> io::Result<KnownHostsFile> {
    let content = file::read(path, MAX_CONFIG_SIZE)?;
    let mut known_hosts = KnownHostsFile {
        trusted: Vec::new(),
        revoked: Vec::new(),
    };
    // Only comments are ever anything else than ASCII.
    for entry in KnownHosts::new(&String::from_utf8_lossy(&content)).flatten() {
        let entries = match entry.marker() {
            None => &mut known_hosts.trusted,
            Some(Marker::Revoked) => &mut known_hosts.revoked,
            Some(Marker::CertAuthority) => continue,
        };
        let key = entry.public_key().clone();
        if is_supported(&key.algorithm()) {
            entries.push(Entry {
                hosts: entry.into(),
                key: HostKey::new(key),
            });
        }
    }
    Ok(known_hosts)
}

impl KnownHostsFile {
    /// The keys that are trusted for an address, without revoked ones. An entry
    /// without a port counts for the standard port only, while OpenSSH falls
    /// back to it for any other port.
    pub fn keys(&self, address: &str, port: u16) -> Vec<HostKey> {
        let address = address.to_ascii_lowercase();
        let name = if port == STANDARD_PORT {
            address
        } else {
            format!("[{address}]:{port}")
        };
        let mut keys = Vec::new();
        for Entry { hosts, key } in &self.trusted {
            let revoked = |entry: &Entry| entry.key == *key && matches(&entry.hosts, &name);
            if matches(hosts, &name) && !keys.contains(key) && !self.revoked.iter().any(revoked) {
                keys.push(key.clone());
            }
        }
        keys
    }
}

/// Whether an entry is for `name`, which is in lower case.
fn matches(hosts: &HostPatterns, name: &str) -> bool {
    match hosts {
        HostPatterns::Patterns(patterns) => {
            let mut found = false;
            for pattern in patterns {
                let pattern = pattern.to_ascii_lowercase();
                let (pattern, negated) = match pattern.strip_prefix('!') {
                    Some(pattern) => (pattern.to_owned(), true),
                    None => (pattern, false),
                };
                if HostClause::new(pattern, negated).intersects(name) {
                    if negated {
                        return false;
                    }
                    found = true;
                }
            }
            found
        }
        HostPatterns::HashedName { salt, hash } => {
            let mut mac = Hmac::<Sha1>::new_from_slice(salt).expect("HMAC takes any key");
            mac.update(name.as_bytes());
            mac.verify_slice(hash).is_ok()
        }
    }
}
