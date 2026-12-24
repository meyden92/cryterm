//! The Trash: every entry with a `deleted_at`.

use std::time::{Duration, SystemTime};

use crate::{
    contents::{
        Contents, HostId, HostLogin, IdentityId, KeyId, Login, PortForwardId, SnippetId,
        WorkspaceId, logins_mut,
    },
    history::EntryId,
};

/// How long the Trash keeps what is in it.
pub const DAYS_IN_TRASH: u64 = 30;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const TIME_IN_TRASH: Duration = Duration::from_secs(DAYS_IN_TRASH * DAY.as_secs());

/// How many days are left until [`Contents::purge_expired`], a day that has begun
/// included. A deletion after `now` counts as a new one.
pub fn days_left_in_trash(deleted_at: SystemTime, now: SystemTime) -> u64 {
    let passed = now.duration_since(deleted_at).unwrap_or_default();
    let left = TIME_IN_TRASH.saturating_sub(passed);
    left.as_nanos().div_ceil(DAY.as_nanos()) as u64
}

/// Restoring takes one thing out of the Trash as it was, but not the Hosts, the Identity
/// and the keys it uses. Purging deletes one for good, with its History and
/// Conflicts, whether it is in the Trash or not. An ID that does not exist
/// changes nothing.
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

    pub fn restore_workspace(&mut self, id: WorkspaceId) {
        for workspace in self.workspaces.iter_mut().filter(|w| w.id == id) {
            workspace.deleted_at = None;
        }
    }

    pub fn restore_port_forward(&mut self, id: PortForwardId) {
        for port_forward in self.port_forwards.iter_mut().filter(|p| p.id == id) {
            port_forward.deleted_at = None;
        }
    }

    pub fn restore_snippet(&mut self, id: SnippetId) {
        for snippet in self.snippets.iter_mut().filter(|s| s.id == id) {
            snippet.deleted_at = None;
        }
    }

    /// Hosts reached through this one keep it as their Jump Host. Without it
    /// they would be connected to directly. The host keys of that way go with it.
    /// Its Port Forwards keep it as well, until the user chooses another one.
    ///
    /// Workspaces lose its terminals, and one without any other is purged as well.
    pub fn purge_host(&mut self, id: HostId) {
        self.hosts.retain(|host| host.id != id);
        self.drop_missing_hosts();
        self.known_hosts.retain(|known| known.jump_host != Some(id));
        self.forget(EntryId::Host(id));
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
        self.forget(EntryId::Identity(id));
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
        self.forget(EntryId::Key(id));
    }

    pub fn purge_workspace(&mut self, id: WorkspaceId) {
        self.workspaces.retain(|workspace| workspace.id != id);
        self.forget(EntryId::Workspace(id));
    }

    pub fn purge_port_forward(&mut self, id: PortForwardId) {
        self.port_forwards
            .retain(|port_forward| port_forward.id != id);
        self.forget(EntryId::PortForward(id));
    }

    pub fn purge_snippet(&mut self, id: SnippetId) {
        self.snippets.retain(|snippet| snippet.id != id);
        self.forget(EntryId::Snippet(id));
    }

    /// Purges what has been in the Trash for more than 30 days. A deletion
    /// after `now` counts as a new one, but keeps its time: if the clock is
    /// wrong only now, that time is the right one.
    pub fn purge_expired(&mut self, now: SystemTime) {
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
        let workspaces = self.workspaces.iter().filter(|w| expired(w.deleted_at));
        for id in workspaces.map(|w| w.id).collect::<Vec<_>>() {
            self.purge_workspace(id);
        }
        let port_forwards = self.port_forwards.iter().filter(|p| expired(p.deleted_at));
        for id in port_forwards.map(|p| p.id).collect::<Vec<_>>() {
            self.purge_port_forward(id);
        }
        let snippets = self.snippets.iter().filter(|s| expired(s.deleted_at));
        for id in snippets.map(|s| s.id).collect::<Vec<_>>() {
            self.purge_snippet(id);
        }
    }
}
