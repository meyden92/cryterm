//! Hosts to work on the app with. Release builds do not contain them.

use std::path::Path;

use cryterm_ssh::{KeyError, PrivateKey, load_private_key};
use cryterm_vault::{Host, HostLogin, Login, Vault, VaultError};
use gpui_kit::Global;

use crate::{hosts::blank_host, vault_state::add_key};

/// Name, Group, address, port and user. The ones on this machine are the test
/// host from compose.yaml, the others do not exist.
const EXAMPLES: [(&str, Option<&str>, &str, u16, &str); 10] = [
    ("atlas", Some("Homelab"), "127.0.0.1", 52222, "dev"),
    ("harbor", Some("Homelab"), "127.0.0.1", 52222, "dev"),
    ("juniper", Some("Homelab"), "192.0.2.12", 22, "root"),
    ("birch", Some("Homelab"), "192.0.2.13", 22, "root"),
    ("ember", Some("Homelab"), "192.0.2.18", 2222, "media"),
    ("mosel", Some("Studio"), "192.0.2.14", 22, "deploy"),
    ("quarry", Some("Studio"), "127.0.0.1", 52222, "dev"),
    ("lantern", Some("Studio"), "192.0.2.16", 22, "deploy"),
    ("ferry", Some("Studio"), "192.0.2.17", 22, "render"),
    ("willow", None, "192.0.2.19", 22, "alice"),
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
        let hosts = EXAMPLES.map(|(name, group, address, port, user)| Host {
            name: name.to_owned(),
            group: group.map(str::to_owned),
            address: address.to_owned(),
            port,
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
