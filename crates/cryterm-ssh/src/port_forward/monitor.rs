//! What a port forward is doing right now.

use std::{
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};

use tokio::{
    sync::watch,
    time::{Instant, sleep_until},
};

use super::Endpoint;

/// How long a program may read nothing while that holds up the others.
const PATIENCE: Duration = Duration::from_secs(10);

/// What goes through a port forward, since it was started.
#[derive(Clone, Debug, Default)]
pub struct Activity {
    /// How many programs have a connection right now.
    pub open: usize,
    /// From this device to the Host, in bytes.
    pub sent: u64,
    pub received: u64,
    pub last_failure: Option<Failure>,
}

/// Why a single connection came to nothing. The port forward goes on.
#[derive(Clone, Debug)]
pub struct Failure {
    pub at: SystemTime,
    pub destination: Endpoint,
    pub reason: FailureReason,
    /// Whether another connection has come about since then.
    pub is_over: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureReason {
    UnreachableFromHost,
    ForbiddenByHost,
    UnreachableFromDevice,
    /// A program read nothing any more and held up the others.
    StoppedReading,
    /// More at once than a port forward carries.
    TooManyConnections,
}

/// Counts for an [`Activity`].
#[derive(Default)]
pub(super) struct Monitor {
    open: watch::Sender<usize>,
    sent: AtomicU64,
    received: AtomicU64,
    last_failure: Mutex<Option<Failure>>,
}

impl Monitor {
    pub(super) fn activity(&self) -> Activity {
        Activity {
            open: *self.open.borrow(),
            sent: self.sent.load(Ordering::Relaxed),
            received: self.received.load(Ordering::Relaxed),
            last_failure: self.last_failure().clone(),
        }
    }

    pub(super) fn sent(&self, count: usize) {
        self.sent.fetch_add(count as u64, Ordering::Relaxed);
    }

    pub(super) fn received(&self, count: usize) {
        self.received.fetch_add(count as u64, Ordering::Relaxed);
    }

    pub(super) fn fail(&self, destination: Endpoint, reason: FailureReason) {
        *self.last_failure() = Some(Failure {
            at: SystemTime::now(),
            destination,
            reason,
            is_over: false,
        });
    }

    pub(super) fn succeed(&self) {
        if let Some(failure) = &mut *self.last_failure() {
            failure.is_over = true;
        }
    }

    fn last_failure(&self) -> MutexGuard<'_, Option<Failure>> {
        self.last_failure
            .lock()
            .expect("nothing panics with the lock")
    }
}

/// The connection of one program. It counts as open until this is dropped.
pub(super) struct Open {
    monitor: Arc<Monitor>,
    is_counted: bool,
    others: Others,
}

/// Whether those who want to connect as well show while russh stands still.
#[derive(Clone, Copy)]
pub(super) enum Others {
    /// They come to this device.
    Show,
    /// They come to the Host, and what it says about them is not read.
    AreHidden,
}

impl Open {
    pub(super) fn new(monitor: &Arc<Monitor>, others: Others) -> Self {
        monitor.open.send_modify(|open| *open += 1);
        Self {
            monitor: Arc::clone(monitor),
            is_counted: true,
            others,
        }
    }

    pub(super) fn monitor(&self) -> Arc<Monitor> {
        Arc::clone(&self.monitor)
    }

    /// Resolves once a program that has read nothing since then has to make way for
    /// others, from when on it does not count any more. Of several that all stand still,
    /// the last one may stay, unless there may be others that do not show.
    pub(super) async fn makes_way(&mut self, last_read: Instant) {
        sleep_until(last_read + PATIENCE).await;
        if let Others::AreHidden = self.others {
            return;
        }
        let mut open = self.monitor.open.subscribe();
        while self.is_counted {
            let has_others = open.wait_for(|open| *open > 1).await.is_ok();
            debug_assert!(has_others, "the sender lives as long as this");
            self.is_counted = !self.monitor.open.send_if_modified(|open| {
                let has_others = *open > 1;
                *open -= usize::from(has_others);
                has_others
            });
        }
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        if self.is_counted {
            self.monitor.open.send_modify(|open| *open -= 1);
        }
    }
}
