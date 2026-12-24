use std::{io, path::Path};

use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;
use ssh_key::known_hosts::{Entry, HostPatterns, KnownHosts, Marker};
use ssh2_config::HostClause;

use crate::{
    HostKey,
    file::{self, MAX_CONFIG_SIZE},
    key::is_supported,
};

const STANDARD_PORT: u16 = 22;

/// The host keys from a `known_hosts` file.
pub struct KnownHostsFile {
    trusted: Vec<Line>,
    revoked: Vec<Line>,
    entries: Vec<KnownHostsEntry>,
    skipped: Vec<SkippedLine>,
}

struct Line {
    number: usize,
    hosts: HostPatterns,
    key: HostKey,
}

/// The key of a line without a marker, for one address.
#[derive(Clone, PartialEq, Eq)]
pub struct KnownHostsEntry {
    /// Counts from 1.
    pub line: usize,
    pub address: String,
    pub port: u16,
    pub key: HostKey,
    /// Another line revokes the key for this address, so nobody may trust it.
    pub is_revoked: bool,
}

/// A line that names no address, or has a marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SkippedLine {
    /// Counts from 1.
    pub line: usize,
    pub reason: SkipReason,
}

/// For `Hashed` and `Pattern`, [`KnownHostsFile::entries_for`] still tells whether the
/// line is for an address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipReason {
    Hashed,
    Pattern,
    Revoked,
    CertAuthority,
    /// Also a key of a type that CryTerm does not use.
    Unreadable,
}

/// Reads a `known_hosts` file. What is wrong with one line does not concern the others.
pub fn read_known_hosts(path: &Path) -> io::Result<KnownHostsFile> {
    let content = file::read(path, MAX_CONFIG_SIZE)?;
    let mut known_hosts = KnownHostsFile {
        trusted: Vec::new(),
        revoked: Vec::new(),
        entries: Vec::new(),
        skipped: Vec::new(),
    };
    // Only comments are ever anything else than ASCII.
    for (index, text) in String::from_utf8_lossy(&content).lines().enumerate() {
        // Empty lines and comments have none.
        if let Some(entry) = KnownHosts::new(text).next() {
            known_hosts.add(index + 1, entry);
        }
    }
    known_hosts.collect_entries();
    Ok(known_hosts)
}

impl KnownHostsFile {
    fn add(&mut self, number: usize, entry: ssh_key::Result<Entry>) {
        let entry = entry.ok();
        let entry = entry.filter(|entry| is_supported(&entry.public_key().algorithm()));
        let marker = entry.as_ref().map(|entry| entry.marker().copied());
        let line = entry.map(|entry| Line {
            number,
            key: HostKey::new(entry.public_key().clone()),
            hosts: entry.into(),
        });
        let reason = match marker {
            Some(None) => return self.trusted.extend(line),
            Some(Some(Marker::Revoked)) => {
                self.revoked.extend(line);
                SkipReason::Revoked
            }
            Some(Some(Marker::CertAuthority)) => SkipReason::CertAuthority,
            None => SkipReason::Unreadable,
        };
        let line = number;
        self.skipped.push(SkippedLine { line, reason });
    }

    /// Only once the whole file is read, because a key can be revoked further down.
    fn collect_entries(&mut self) {
        for line in &self.trusted {
            match line.addresses() {
                Err(reason) => self.skipped.push(SkippedLine {
                    line: line.number,
                    reason,
                }),
                Ok(addresses) => {
                    let entries = addresses.into_iter();
                    let entries = entries.map(|(address, port)| self.entry(line, address, port));
                    self.entries.extend(entries.collect::<Vec<_>>());
                }
            }
        }
        self.skipped.sort_by_key(|skipped| skipped.line);
    }

    fn entry(&self, line: &Line, address: String, port: u16) -> KnownHostsEntry {
        KnownHostsEntry {
            line: line.number,
            is_revoked: self.is_revoked(&line.key, &name(&address, port)),
            address,
            port,
            key: line.key.clone(),
        }
    }

    /// Every address that a line names.
    pub fn entries(&self) -> &[KnownHostsEntry] {
        &self.entries
    }

    /// The other lines, but for comments, in their order.
    pub fn skipped(&self) -> &[SkippedLine] {
        &self.skipped
    }

    /// The lines without a marker for an address, also hashed ones and patterns. A
    /// line without a port counts for the standard port only, while OpenSSH falls back
    /// to it for any other port.
    pub fn entries_for(&self, address: &str, port: u16) -> Vec<KnownHostsEntry> {
        let name = name(address, port);
        let lines = self.trusted.iter();
        let lines = lines.filter(|line| matches(&line.hosts, &name));
        lines
            .map(|line| self.entry(line, address.to_owned(), port))
            .collect()
    }

    /// The keys of [`Self::entries_for`] that are not revoked, each once.
    pub fn keys(&self, address: &str, port: u16) -> Vec<HostKey> {
        let mut keys = Vec::new();
        for entry in self.entries_for(address, port) {
            if !entry.is_revoked && !keys.contains(&entry.key) {
                keys.push(entry.key);
            }
        }
        keys
    }

    fn is_revoked(&self, key: &HostKey, name: &str) -> bool {
        let mut revoked = self.revoked.iter();
        revoked.any(|line| line.key == *key && matches(&line.hosts, name))
    }
}

impl Line {
    /// The addresses with their ports, or why the line does not tell them.
    fn addresses(&self) -> Result<Vec<(String, u16)>, SkipReason> {
        let HostPatterns::Patterns(names) = &self.hosts else {
            return Err(SkipReason::Hashed);
        };
        if names.iter().any(|name| name.contains(['*', '?', '!'])) {
            return Err(SkipReason::Pattern);
        }
        let addresses = names.iter().map(|name| address_and_port(name));
        let addresses: Option<_> = addresses.collect();
        addresses.ok_or(SkipReason::Unreadable)
    }
}

/// How the file names an address, in lower case.
fn name(address: &str, port: u16) -> String {
    let address = address.to_ascii_lowercase();
    match port {
        STANDARD_PORT => address,
        port => format!("[{address}]:{port}"),
    }
}

/// The other way around, for a name without a pattern. `None` for one that OpenSSH
/// never looks for, such as `[atlas]:22`.
fn address_and_port(text: &str) -> Option<(String, u16)> {
    let (address, port) = match text.strip_prefix('[') {
        Some(name) => {
            let (address, port) = name.split_once("]:")?;
            (address, port.parse().ok().filter(|port| *port != 0)?)
        }
        None => (text, STANDARD_PORT),
    };
    let is_looked_for = !address.is_empty() && name(address, port).eq_ignore_ascii_case(text);
    is_looked_for.then(|| (address.to_owned(), port))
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
