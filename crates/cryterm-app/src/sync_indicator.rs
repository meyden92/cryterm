use std::time::{Duration, SystemTime};

use cryterm_sync::{Stopped, SyncStatus};
use gpui_kit::{Context, Entity, Subscription, Task, assets::IconName};

use crate::{SyncState, running_time::running_time};

/// How long something else has to be the case before it is shown, so that nothing
/// flickers whenever the connection is made anew.
const PATIENCE: Duration = Duration::from_secs(5);

/// What the sidebar shows about the sync.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shown {
    Syncing,
    UpToDate,
    Offline { since: SystemTime },
    NotSaved,
    NeedsUser,
}

impl Shown {
    fn new(status: &SyncStatus, stopped: Option<Stopped>) -> Self {
        match status {
            _ if stopped.is_some() => Self::NeedsUser,
            SyncStatus::Syncing => Self::Syncing,
            SyncStatus::UpToDate { .. } => Self::UpToDate,
            SyncStatus::Offline { since, .. } => Self::Offline { since: *since },
            SyncStatus::NotSaved(_) => Self::NotSaved,
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::Syncing => IconName::RefreshCw,
            Self::UpToDate => IconName::CloudCheck,
            Self::Offline { .. } => IconName::CloudOff,
            Self::NotSaved | Self::NeedsUser => IconName::CloudAlert,
        }
    }

    pub fn text(self) -> String {
        match self {
            Self::Syncing => "Syncing…".to_owned(),
            Self::UpToDate => "Up to date".to_owned(),
            Self::Offline { since } => {
                // It lies in the future when the clock has been set back since then.
                let elapsed = since.elapsed().unwrap_or_default();
                format!("Offline for {}", running_time(elapsed))
            }
            Self::NotSaved => "Not saved".to_owned(),
            Self::NeedsUser => "Sync needs you".to_owned(),
        }
    }

    pub fn is_problem(self) -> bool {
        matches!(self, Self::NotSaved | Self::NeedsUser)
    }
}

/// Follows the sync, but only what lasts.
pub(crate) struct SyncIndicator {
    sync: Entity<SyncState>,
    shown: Option<Shown>,
    /// While something else is the case.
    changing: Option<Task<()>>,
    _changes: Subscription,
}

impl SyncIndicator {
    pub fn new(sync: Entity<SyncState>, cx: &mut Context<Self>) -> Self {
        Self {
            _changes: cx.observe(&sync, |indicator, _, cx| indicator.follow(cx)),
            sync,
            shown: None,
            changing: None,
        }
    }

    /// `None` unless a synced Vault is open.
    pub fn shown(&self) -> Option<Shown> {
        self.shown
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        // Also if it is the same, because time has passed.
        cx.notify();
        let current = self.current(cx);
        if current == self.shown {
            self.changing = None;
        } else if current.is_none() || self.shown.is_none() {
            self.shown = current;
            self.changing = None;
        } else if self.changing.is_none() {
            self.changing = Some(cx.spawn(async move |indicator, cx| {
                cx.background_executor().timer(PATIENCE).await;
                // Fails when the window is gone.
                let _ = indicator.update(cx, |indicator, cx| {
                    indicator.changing = None;
                    indicator.shown = indicator.current(cx);
                    cx.notify();
                });
            }));
        }
    }

    fn current(&self, cx: &Context<Self>) -> Option<Shown> {
        let sync = self.sync.read(cx);
        let status = sync.status()?;
        Some(Shown::new(status, sync.stopped()))
    }
}
