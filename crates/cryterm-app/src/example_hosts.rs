//! Hosts to work on the app with. Release builds do not contain them.

use std::path::Path;

use cryterm_ssh::{KeyError, PrivateKey, load_private_key};
use cryterm_vault::{
    Endpoint, FontSize, ForwardRule, Host, HostLogin, Login, OwnTerminalSettings, PortForward,
    PortForwardId, Theme, Vault, VaultError,
};
use gpui_kit::Global;

use crate::{hosts::blank_host, vault_state::add_key};

/// Name, Group, address, port, user, Tags and note. The ones on this machine are
/// the test host from compose.yaml, `hidden-host` is there as well, and the others do
/// not exist.
type Example = (
    &'static str,
    Option<&'static str>,
    &'static str,
    u16,
    &'static str,
    &'static [&'static str],
    &'static str,
);

const EXAMPLES: [Example; 12] = [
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
    (
        "cellar",
        Some("Homelab"),
        "hidden-host",
        22,
        "dev",
        &["backup"],
        "",
    ),
    (
        "attic",
        Some("Homelab"),
        "hidden-host",
        22,
        "dev",
        &["backup"],
        "",
    ),
    ("willow", None, "192.0.2.19", 22, "alice", &[], ""),
];

/// The names of Hosts, each with that of its Jump Host.
const JUMP_HOSTS: [(&str, &str); 2] = [("cellar", "atlas"), ("attic", "cellar")];

/// The name of the Host whose terminals look different from the others.
const WITH_OWN_TERMINAL: &str = "harbor";

/// Names and rules of Port Forwards over the first Host. The first one leads to the
/// database from compose.yaml, which answers there.
fn example_forwards() -> [(&'static str, ForwardRule); 3] {
    let endpoint = |address: &str, port| Endpoint {
        address: address.to_owned(),
        port,
    };
    [
        (
            "postgres",
            ForwardRule::Local {
                bind: endpoint("127.0.0.1", 15432),
                destination: endpoint("postgres", 5432),
            },
        ),
        (
            "preview",
            ForwardRule::Remote {
                bind: endpoint("127.0.0.1", 8080),
                destination: endpoint("127.0.0.1", 3000),
            },
        ),
        (
            "browser",
            ForwardRule::Dynamic {
                bind: endpoint("127.0.0.1", 1080),
            },
        ),
    ]
}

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
        let mut hosts = EXAMPLES.map(|(name, group, address, port, user, tags, notes)| Host {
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
        for (name, jump_host) in JUMP_HOSTS {
            let id = hosts
                .iter()
                .find(|host| host.name == jump_host)
                .map(|host| host.id);
            let mut hosts = hosts.iter_mut();
            hosts
                .find(|host| host.name == name)
                .expect("an example")
                .jump_host = id;
        }
        let mut with_own = hosts.iter_mut();
        with_own
            .find(|host| host.name == WITH_OWN_TERMINAL)
            .expect("an example")
            .terminal = OwnTerminalSettings {
            theme: Some(Theme::Dracula),
            font_size: FontSize::new(16),
            ..Default::default()
        };
        let atlas = hosts[0].id;
        let forwards = example_forwards().map(|(name, rule)| PortForward {
            id: PortForwardId::random(),
            name: name.to_owned(),
            host: atlas,
            rule,
            reconnects: true,
            deleted_at: None,
        });
        vault.change(|contents| {
            contents.hosts.extend(hosts);
            contents.port_forwards.extend(forwards);
        })
    }
}
