//! Hosts to work on the app with. Release builds do not contain them.

use std::path::Path;

use cryterm_ssh::{KeyError, PrivateKey, load_private_key};
use cryterm_vault::{Host, HostLogin, Login, Vault, VaultError};
use gpui_kit::Global;

use crate::{hosts::blank_host, vault_state::add_key};

/// Name, Group, address, port, user, Tags and note. The ones on this machine are
/// the test host from compose.yaml, the others do not exist.
type Example = (
    &'static str,
    Option<&'static str>,
    &'static str,
    u16,
    &'static str,
    &'static [&'static str],
    &'static str,
);

const EXAMPLES: [Example; 10] = [
    (
        "atlas",
        Some("Homelab"),
        "127.0.0.1",
        52222,
        "dev",
        &["prod", "web"],
        "Serves the photo library.\n\nRestart: sudo systemctl restart library\nBackup every night at 3.",
    ),
    (
        "harbor",
        Some("Homelab"),
        "127.0.0.1",
        52222,
        "dev",
        &["prod", "docker"],
        "",
    ),
    (
        "juniper",
        Some("Homelab"),
        "192.0.2.12",
        22,
        "root",
        &["database"],
        "Ask Alice before an update.",
    ),
    ("birch", Some("Homelab"), "192.0.2.13", 22, "root", &[], ""),
    (
        "ember",
        Some("Homelab"),
        "192.0.2.18",
        2222,
        "media",
        &["backup", "docker", "slow disk", "wake on lan"],
        "",
    ),
    (
        "mosel",
        Some("Studio"),
        "192.0.2.14",
        22,
        "deploy",
        &["staging", "web"],
        "",
    ),
    (
        "quarry",
        Some("Studio"),
        "127.0.0.1",
        52222,
        "dev",
        &["prod", "database"],
        "",
    ),
    (
        "lantern",
        Some("Studio"),
        "192.0.2.16",
        22,
        "deploy",
        &["prod", "web"],
        "",
    ),
    (
        "ferry",
        Some("Studio"),
        "192.0.2.17",
        22,
        "render",
        &[],
        "Only runs during the day.",
    ),
    ("willow", None, "192.0.2.19", 22, "alice", &[], ""),
];

/// Makes every new Vault start with the example Hosts, which log in with this
/// key. After that they are Hosts like all others.
#[derive(Clone)]
pub struct ExampleHosts {
    key: PrivateKey,
}

impl Global for ExampleHosts {}

impl ExampleHosts {
    pub fn load(key_file: &Path) -> Result<Self, KeyError> {
        let key = load_private_key(key_file)?;
        Ok(Self { key })
    }

    pub(crate) fn add_to(&self, vault: &mut Vault) -> Result<(), VaultError> {
        let key = add_key(vault, "test host".to_owned(), &self.key)?;
        let hosts = EXAMPLES.map(|(name, group, address, port, user, tags, notes)| Host {
            name: name.to_owned(),
            group: group.map(str::to_owned),
            address: address.to_owned(),
            port,
            tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
            notes: notes.to_owned(),
            login: HostLogin::Own(Login {
                user: user.to_owned(),
                key: Some(key),
                password: None,
            }),
            ..blank_host()
        });
        vault.change(|contents| contents.hosts.extend(hosts))
    }
}
