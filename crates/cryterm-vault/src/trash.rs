//! The Trash: every Host, Identity and SSH key with a `deleted_at`.

use std::time::{Duration, SystemTime};

use crate::contents::{Contents, HostId, HostLogin, IdentityId, KeyId, Login, logins_mut};

const TIME_IN_TRASH: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Restoring takes one thing out of the Trash as it was, but not the Identity
/// and keys it uses. Purging deletes one for good, whether it is in the Trash
/// or not. An ID that does not exist changes nothing.
impl Contents {
    pub fn restore_host(&mut self, id: HostId) {
        for host in self.hosts.iter_mut().filter(|host| host.id == id) {
            host.deleted_at = None;
        }
    }

    pub fn restore_identity(&mut self, id: IdentityId) {
        for identity in self.identities.iter_mut().filter(|i| i.id == id) {
            identity.deleted_at = None;
        }
    }

    pub fn restore_key(&mut self, id: KeyId) {
        for key in self.keys.iter_mut().filter(|key| key.id == id) {
            key.deleted_at = None;
        }
    }

    /// Hosts reached through this one keep it as their Jump Host. Without it
    /// they would be connected to directly.
    pub fn purge_host(&mut self, id: HostId) {
        self.hosts.retain(|host| host.id != id);
    }

    /// The Hosts that use it get a login of their own with its user, but
    /// without a key and a password.
    pub fn purge_identity(&mut self, id: IdentityId) {
        for identity in self.identities.extract_if(.., |i| i.id == id) {
            for host in &mut self.hosts {
                if host.login == HostLogin::Identity(id) {
                    host.login = HostLogin::Own(Login {
                        user: identity.login.user.clone(),
                        key: None,
                        password: None,
                    });
                }
            }
        }
    }

    /// Hosts and Identities that use it are left without a key, and it is no
    /// longer forwarded to any Host.
    pub fn purge_key(&mut self, id: KeyId) {
        self.keys.retain(|key| key.id != id);
        for host in &mut self.hosts {
            host.forwarded_keys.retain(|key| *key != id);
        }
        for login in logins_mut(&mut self.hosts, &mut self.identities) {
            login.key.take_if(|key| *key == id);
        }
    }

    /// Purges what has been in the Trash for more than 30 days. A deletion
    /// after `now` comes from a clock that was set back since, and is moved to
    /// `now`.
    pub fn purge_expired(&mut self, now: SystemTime) {
        let hosts = self.hosts.iter_mut().map(|host| &mut host.deleted_at);
        let identities = self.identities.iter_mut().map(|i| &mut i.deleted_at);
        let keys = self.keys.iter_mut().map(|key| &mut key.deleted_at);
        for deleted_at in hosts.chain(identities).chain(keys).flatten() {
            *deleted_at = now.min(*deleted_at);
        }

        let expired = |deleted_at: Option<SystemTime>| {
            deleted_at
                .and_then(|time| now.duration_since(time).ok())
                .is_some_and(|time| time > TIME_IN_TRASH)
        };
        let hosts = self.hosts.iter().filter(|host| expired(host.deleted_at));
        for id in hosts.map(|host| host.id).collect::<Vec<_>>() {
            self.purge_host(id);
        }
        let identities = self.identities.iter().filter(|i| expired(i.deleted_at));
        for id in identities.map(|i| i.id).collect::<Vec<_>>() {
            self.purge_identity(id);
        }
        let keys = self.keys.iter().filter(|key| expired(key.deleted_at));
        for id in keys.map(|key| key.id).collect::<Vec<_>>() {
            self.purge_key(id);
        }
    }
}
