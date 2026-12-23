//! Taking over what the user has chosen, in a single change of the Vault.

use cryterm_ssh::{HostKey, PrivateKey};
use cryterm_vault::{Host, HostLogin, KeyId, Vault, VaultError};

use crate::{
    known_hosts::{KnownPlace, add_known_keys},
    vault_state::UsedKeys,
};

pub(crate) struct ImportChange {
    pub hosts: Vec<ImportedHost>,
    /// Each file once.
    pub keys: Vec<ImportedKey>,
}

pub(crate) struct ImportedHost {
    /// Still without its key.
    pub host: Host,
    /// The position in [`ImportChange::keys`].
    pub key: Option<usize>,
    pub known_keys: Vec<HostKey>,
}

/// For every Host of a change, what was left out of what the user has chosen.
pub(crate) type LeftOut = Vec<Vec<String>>;

pub(crate) enum ImportedKey {
    /// It was in the Vault when its file was read, maybe in the Trash.
    Known(KeyId),
    Opened {
        name: String,
        key: Box<PrivateKey>,
    },
}

impl ImportChange {
    /// Writes everything or nothing.
    pub fn apply(self, vault: &mut Vault) -> Result<LeftOut, VaultError> {
        let mut keys = UsedKeys::default();
        let ids = self.keys.into_iter().map(|key| match key {
            ImportedKey::Known(id) => {
                keys.add_known(id);
                id
            }
            ImportedKey::Opened { name, key } => keys.add(vault, name, &key),
        });
        let ids: Vec<KeyId> = ids.collect();
        let hosts = self.hosts;
        vault.change(move |contents| {
            keys.put_into(contents);
            let hosts = hosts.into_iter().map(|imported| {
                let mut host = imported.host;
                let place = KnownPlace::of(&host);
                let mut left_out = add_known_keys(contents, &place, &imported.known_keys);
                let id = imported.key.map(|position| ids[position]);
                // The user may have deleted it for good meanwhile.
                let is_there = |id: &KeyId| contents.keys.iter().any(|key| key.id == *id);
                let key = id.filter(is_there);
                if key != id {
                    left_out.push("its key is not in the vault any more".to_owned());
                }
                if let HostLogin::Own(login) = &mut host.login {
                    login.key = key;
                }
                contents.hosts.push(host);
                left_out
            });
            hosts.collect()
        })
    }
}
