//! Hosts to work on the app with as long as there is no vault. Release builds
//! do not contain them.

use std::path::Path;

use cryterm_ssh::{SessionTimings, load_private_key};

use crate::{Host, LaunchError, LaunchTarget};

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

/// All of them log in with the key in the file.
pub fn load(key_file: &Path) -> Result<Vec<Host>, LaunchError> {
    let key = load_private_key(key_file).map_err(|reason| LaunchError::Key {
        path: key_file.to_owned(),
        reason,
    })?;
    let hosts = EXAMPLES.map(|(name, group, address, port, user)| {
        let target = LaunchTarget {
            host: address.to_owned(),
            port,
            user: user.to_owned(),
            key: key.clone(),
            timings: SessionTimings::default(),
        };
        Host {
            name: name.to_owned(),
            group: group.map(str::to_owned),
            ..target.into()
        }
    });
    Ok(hosts.into())
}
