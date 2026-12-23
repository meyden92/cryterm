//! Taking over what the user has chosen, in a single change of the Vault.

use cryterm_ssh::{HostKey, PrivateKey};
use cryterm_vault::{Host, HostLogin, KeyId, SshKey, Vault, VaultError};

use crate::{
    known_hosts::add_known_keys,
    vault_state::{fingerprint, sealed_key},
};

pub(crate) struct ImportChange {
    pub hosts: Vec<ImportedHost>,
    /// Each file once, with its name.
    pub keys: Vec<(String, PrivateKey)>,
}

pub(crate) struct ImportedHost {
    /// Still without its key.
    pub host: Host,
    /// The position in [`ImportChange::keys`].
    pub key: Option<usize>,
    pub known_keys: Vec<HostKey>,
}

impl ImportChange {
    /// Writes everything or nothing. A key with a known fingerprint is not added,
    /// but taken out of the Trash if it is there.
    pub fn apply(self, vault: &mut Vault) -> Result<(), VaultError> {
        let mut added: Vec<SshKey> = Vec::new();
        let mut ids: Vec<KeyId> = Vec::new();
        for (name, key) in self.keys {
            let fingerprint = fingerprint(&key);
            let mut known = vault.contents().keys.iter().chain(&added);
            let id = match known.find(|known| known.fingerprint == fingerprint) {
                Some(known) => known.id,
                None => {
                    let key = sealed_key(vault, name, &key);
                    let id = key.id;
                    added.push(key);
                    id
                }
            };
            ids.push(id);
        }
        let hosts = self.hosts;
        vault.change(move |contents| {
            contents.keys.extend(added);
            for id in &ids {
                contents.restore_key(*id);
            }
            for ImportedHost {
                mut host,
                key,
                known_keys,
            } in hosts
            {
                if let HostLogin::Own(login) = &mut host.login {
                    login.key = key.map(|position| ids[position]);
                }
                add_known_keys(contents, &host.address, host.port, &known_keys);
                contents.hosts.push(host);
            }
        })
    }
}
