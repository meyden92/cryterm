//! What a Port Forward does once the user has started it.

use std::{rc::Rc, time::Instant};

use cryterm_ssh::{Activity, EndReason, ForwardEnd, ForwardHandle};
use cryterm_sync::Backoff;
use cryterm_vault::{Endpoint, ForwardRule, Host, PortForward};
use gpui_kit::{App, Entity, Subscription, Task};

use crate::{login_way::LoginWay, port_forwards::is_loopback, running_time::live_since};

/// A reason may name an address, so this has no `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub enum ForwardState {
    Stopped,
    Connecting,
    /// A dialog asks the user what the Host wants to know.
    AwaitingAnswer,
    Running {
        since: Instant,
    },
    /// The connection was lost, and another one follows by itself.
    Reconnecting {
        reason: String,
    },
    Ended {
        reason: String,
        /// Whether it ended by itself after it had been running.
        was_running: bool,
    },
}

impl ForwardState {
    /// Whether the user has to stop it before they can start it again.
    pub(crate) fn goes_on(&self) -> bool {
        match self {
            Self::Connecting
            | Self::AwaitingAnswer
            | Self::Running { .. }
            | Self::Reconnecting { .. } => true,
            Self::Stopped | Self::Ended { .. } => false,
        }
    }

    /// In a few words. Whoever shows how long it has been running has to draw anew.
    pub(crate) fn text(&self, cx: &App) -> String {
        match self {
            Self::Stopped => "Stopped".to_owned(),
            Self::Connecting => "Connecting…".to_owned(),
            Self::AwaitingAnswer => "Waiting for your answer".to_owned(),
            Self::Running { since } => live_since(*since, cx),
            Self::Reconnecting { .. } => "Reconnecting…".to_owned(),
            Self::Ended { reason, .. } => reason.clone(),
        }
    }

    /// Whether programs use it or will again.
    pub(crate) fn is_active(&self) -> bool {
        matches!(self, Self::Running { .. } | Self::Reconnecting { .. })
    }
}

/// A Port Forward from when the user has started it on, also when it is over.
pub(crate) struct Started {
    /// As it was when its last connection began. The Vault may have changed it since.
    pub forward: PortForward,
    pub state: ForwardState,
    pub way: Entity<LoginWay>,
    /// `None` until the private keys and the passwords are there.
    pub handle: Option<Rc<ForwardHandle>>,
    /// The connection before, which may still be about to close its port.
    pub former: Option<Rc<ForwardHandle>>,
    /// Follows the connection, or waits for the next one.
    pub work: Task<()>,
    pub backoff: Backoff,
    /// Whether the next connection has to wait until the Vault is unlocked.
    pub rests: bool,
    /// The Host whose confirmed keys are the reason for the end.
    pub distrusted: Option<Host>,
    /// What went through the connections before this one.
    pub before: Activity,
    pub _subscriptions: [Subscription; 2],
}

impl Started {
    /// Since the user has started it.
    pub fn activity(&self) -> Activity {
        let Some(handle) = &self.handle else {
            return self.before.clone();
        };
        let now = handle.activity();
        let last_failure = now.last_failure.or_else(|| {
            let mut failure = self.before.last_failure.clone()?;
            failure.is_over |= now.open > 0 || now.sent + now.received > 0;
            Some(failure)
        });
        Activity {
            open: now.open,
            sent: self.before.sent + now.sent,
            received: self.before.received + now.received,
            last_failure,
        }
    }

    /// Lets go of the connection, which has ended or is about to.
    pub fn close(&mut self) {
        self.before = Activity {
            open: 0,
            ..self.activity()
        };
        if let Some(handle) = self.handle.take() {
            handle.stop();
            self.former = Some(handle);
        }
        self.work = Task::ready(());
    }
}

/// Whether another attempt can help.
pub(crate) fn may_come_back(end: ForwardEnd) -> bool {
    match end {
        ForwardEnd::Connection { reason, .. } => matches!(
            reason,
            EndReason::Unreachable
                | EndReason::UnreachableFromJumpHost
                | EndReason::TimedOut
                | EndReason::ConnectionLost
        ),
        // The Host may still keep the port open for the lost connection.
        ForwardEnd::RefusedByHost => true,
        ForwardEnd::Stopped
        | ForwardEnd::PortInUse
        | ForwardEnd::PortNotAllowed
        | ForwardEnd::AddressNotAvailable => false,
    }
}

pub(crate) fn bind(rule: &ForwardRule) -> &Endpoint {
    match rule {
        ForwardRule::Local { bind, .. }
        | ForwardRule::Remote { bind, .. }
        | ForwardRule::Dynamic { bind } => bind,
    }
}

/// The port that this opens on this device.
pub(crate) fn own_port(rule: &ForwardRule) -> Option<&Endpoint> {
    match rule {
        ForwardRule::Local { bind, .. } | ForwardRule::Dynamic { bind } => Some(bind),
        ForwardRule::Remote { .. } => None,
    }
}

/// Whether only one of the two can be open at a time.
pub(crate) fn meet(one: &Endpoint, other: &Endpoint) -> bool {
    let is_everywhere = |bind: &Endpoint| ["0.0.0.0", "::"].contains(&bind.address.as_str());
    one.port == other.port
        && (one.address == other.address
            || is_everywhere(one)
            || is_everywhere(other)
            || is_loopback(&one.address) && is_loopback(&other.address))
}

/// The rule in the words of `cryterm-ssh`.
pub(crate) fn rule_to_open(rule: &ForwardRule) -> cryterm_ssh::ForwardRule {
    let endpoint = |Endpoint { address, port }: &Endpoint| cryterm_ssh::Endpoint {
        address: address.clone(),
        port: *port,
    };
    match rule {
        ForwardRule::Local { bind, destination } => cryterm_ssh::ForwardRule::Local {
            bind: endpoint(bind),
            destination: endpoint(destination),
        },
        ForwardRule::Remote { bind, destination } => cryterm_ssh::ForwardRule::Remote {
            bind: endpoint(bind),
            destination: endpoint(destination),
        },
        ForwardRule::Dynamic { bind } => cryterm_ssh::ForwardRule::Dynamic {
            bind: endpoint(bind),
        },
    }
}
