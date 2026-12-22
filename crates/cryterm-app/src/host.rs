use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::SystemTime,
};

use gpui_kit::{Context, ElementId};

use crate::LaunchTarget;

/// Tells Hosts apart, because several may have the same address. It is only
/// valid until the app ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HostId(u64);

impl HostId {
    /// An ID that no other Host has.
    #[expect(clippy::new_without_default, reason = "every ID is different")]
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

impl From<HostId> for ElementId {
    fn from(id: HostId) -> Self {
        ("host", id.0).into()
    }
}

/// A remote machine and what is needed to connect to it.
#[derive(Clone)]
pub struct Host {
    pub id: HostId,
    pub name: String,
    pub group: Option<String>,
    pub key_name: String,
    pub last_used: Option<SystemTime>,
    pub target: LaunchTarget,
}

impl From<LaunchTarget> for Host {
    /// The Host is named after its address, and its key after the comment in
    /// the key file or else after its type.
    fn from(target: LaunchTarget) -> Self {
        let key_name = match target.key.comment().as_str_lossy() {
            "" => target.key.algorithm().to_string(),
            comment => comment.to_owned(),
        };
        Self {
            id: HostId::new(),
            name: target.host.clone(),
            group: None,
            key_name,
            last_used: None,
            target,
        }
    }
}

/// All Hosts the user can choose from.
pub struct Hosts(Vec<Host>);

impl Hosts {
    pub fn new(hosts: Vec<Host>) -> Self {
        Self(hosts)
    }

    pub fn list(&self) -> &[Host] {
        &self.0
    }

    pub fn get(&self, id: HostId) -> Option<&Host> {
        self.0.iter().find(|host| host.id == id)
    }

    /// Notes that the user connects to the Host now. The target of the start
    /// arguments is not one of the Hosts and changes nothing.
    pub fn mark_used(&mut self, id: HostId, cx: &mut Context<Self>) {
        if let Some(host) = self.0.iter_mut().find(|host| host.id == id) {
            host.last_used = Some(SystemTime::now());
            cx.notify();
        }
    }
}
