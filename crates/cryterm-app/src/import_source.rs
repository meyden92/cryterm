//! What an SSH config and the files around it offer to an import. Reads them and
//! changes nothing.

use std::{
    io,
    path::{Path, PathBuf},
};

use cryterm_ssh::{
    ConfiguredHost, HostKey, Note, SshConfigError, read_known_hosts, read_ssh_config,
};

pub(crate) struct ImportSource {
    pub hosts: Vec<FoundHost>,
    /// What could not be read, in words for the user.
    pub problems: Vec<String>,
}

pub(crate) struct FoundHost {
    pub host: ConfiguredHost,
    pub key_file: KeyFile,
    /// None for a Host that is reached through a proxy, because the key belongs to the
    /// way there, which CryTerm does not know. Neither for one with a
    /// `HostKeyAlias`, whose key belongs to another name, or with a
    /// `UserKnownHostsFile`, which has the key instead.
    pub known_keys: Vec<HostKey>,
}

/// The private key that the config names for a Host.
pub(crate) enum KeyFile {
    NotNamed,
    /// None of the named files exists. This is the first one.
    Missing(PathBuf),
    Found {
        /// As the config names it.
        path: PathBuf,
        /// The same for all names of one file.
        canonical: PathBuf,
    },
}

/// Not for the UI thread, because the files may be long. `known_hosts` is looked
/// for beside the config.
pub(crate) fn read_source(config: &Path) -> Result<ImportSource, SshConfigError> {
    let found = read_ssh_config(config)?;
    let mut problems: Vec<_> = found
        .problems
        .into_iter()
        .map(|problem| {
            let file = problem.file.display();
            format!("{file}, line {}: {}.", problem.line, problem.kind)
        })
        .collect();
    let path = config.with_file_name("known_hosts");
    let known_hosts = match read_known_hosts(&path) {
        Ok(known_hosts) => Some(known_hosts),
        Err(error) => {
            if error.kind() != io::ErrorKind::NotFound {
                problems.push(format!("{}: the file cannot be read.", path.display()));
            }
            None
        }
    };
    let hosts = found.hosts.into_iter().map(|host| {
        let has_other_key = host.notes.iter().any(|note| match note {
            Note::ProxyJump
            | Note::ProxyCommand
            | Note::HostKeyAlias
            | Note::UserKnownHostsFile => true,
            Note::PortForwards | Note::Match => false,
        });
        let known_hosts = known_hosts.as_ref().filter(|_| !has_other_key);
        FoundHost {
            key_file: KeyFile::first_of(&host.identity_files),
            known_keys: known_hosts
                .map(|known_hosts| known_hosts.keys(&host.address, host.port))
                .unwrap_or_default(),
            host,
        }
    });
    Ok(ImportSource {
        hosts: hosts.collect(),
        problems,
    })
}

impl KeyFile {
    /// The first one that exists.
    fn first_of(paths: &[PathBuf]) -> Self {
        let found = paths.iter().find_map(|path| {
            Some(Self::Found {
                path: path.clone(),
                canonical: path.canonicalize().ok()?,
            })
        });
        match (found, paths.first()) {
            (Some(found), _) => found,
            (None, Some(path)) => Self::Missing(path.clone()),
            (None, None) => Self::NotNamed,
        }
    }
}
