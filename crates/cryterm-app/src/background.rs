//! Work that blocks and therefore stays away from the user interface.

use std::time::Duration;

use gpui_kit::{App, Global};
use tokio::sync::{mpsc, watch};

/// How long quitting waits for the work it finds. A change of the Master
/// Password takes about a second.
pub(crate) const QUIT_LIMIT: Duration = Duration::from_secs(5);

/// How long it waits for the sync. What the user has changed is saved already.
pub(crate) const SYNC_QUIT_LIMIT: Duration = Duration::from_secs(2);

type Job<S> = Box<dyn FnOnce(&mut S) + Send>;

/// Runs jobs one after the other in the order of the calls. The jobs it has
/// accepted run even if it is dropped, and quitting waits for them.
pub(crate) struct BackgroundQueue<S> {
    jobs: mpsc::UnboundedSender<Job<S>>,
}

impl<S: Send + 'static> BackgroundQueue<S> {
    /// Every job gets the state.
    pub fn new(mut state: S, cx: &App) -> Self {
        let (jobs, mut waiting) = mpsc::unbounded_channel::<Job<S>>();
        cx.background_executor()
            .spawn(async move {
                while let Some(job) = waiting.recv().await {
                    job(&mut state);
                }
            })
            .detach();
        Self { jobs }
    }

    pub fn push(&self, job: impl FnOnce(&mut S) + Send + 'static, cx: &mut App) {
        self.announce(cx).push(job);
    }

    /// For jobs that do not come from the user interface. Once the queue is dropped,
    /// it accepts none any more.
    pub fn handle(&self, cx: &mut App) -> QueueHandle<S> {
        QueueHandle {
            jobs: self.jobs.downgrade(),
            unfinished: unfinished_jobs(cx),
        }
    }

    /// For a job that only another one can push, when that one is finished.
    /// Quitting waits for it from now on.
    pub fn announce(&self, cx: &mut App) -> AnnouncedJob<S> {
        AnnouncedJob {
            jobs: self.jobs.clone(),
            unfinished: Unfinished::new(cx),
        }
    }
}

/// See [`BackgroundQueue::handle`].
pub(crate) struct QueueHandle<S> {
    jobs: mpsc::WeakUnboundedSender<Job<S>>,
    unfinished: watch::Sender<usize>,
}

impl<S> QueueHandle<S> {
    pub fn push(&self, job: impl FnOnce(&mut S) + Send + 'static) {
        if let Some(jobs) = self.jobs.upgrade() {
            let unfinished = Unfinished::counted(self.unfinished.clone());
            AnnouncedJob { jobs, unfinished }.push(job);
        }
    }
}

impl<S> Clone for QueueHandle<S> {
    fn clone(&self) -> Self {
        Self {
            jobs: self.jobs.clone(),
            unfinished: self.unfinished.clone(),
        }
    }
}

/// See [`BackgroundQueue::announce`]. Dropping it calls the job off.
pub(crate) struct AnnouncedJob<S> {
    jobs: mpsc::UnboundedSender<Job<S>>,
    unfinished: Unfinished,
}

impl<S> AnnouncedJob<S> {
    pub fn push(self, job: impl FnOnce(&mut S) + Send + 'static) {
        let unfinished = self.unfinished;
        let job: Job<S> = Box::new(move |state| {
            job(state);
            drop(unfinished);
        });
        // The receiver goes on until there are no more senders.
        let _ = self.jobs.send(job);
    }
}

/// Counts all jobs that are not finished.
#[derive(Default)]
struct UnfinishedJobs(watch::Sender<usize>);

impl Global for UnfinishedJobs {}

fn unfinished_jobs(cx: &mut App) -> watch::Sender<usize> {
    cx.default_global::<UnfinishedJobs>().0.clone()
}

/// Counts as one job until it is dropped.
pub(crate) struct Unfinished(watch::Sender<usize>);

impl Unfinished {
    pub fn new(cx: &mut App) -> Self {
        Self::counted(unfinished_jobs(cx))
    }

    pub fn counted(count: watch::Sender<usize>) -> Self {
        count.send_modify(|count| *count += 1);
        Self(count)
    }
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        self.0.send_modify(|count| *count -= 1);
    }
}

/// Blocks until all accepted jobs are finished, but not forever if one hangs.
/// Only for quitting: GPUI itself waits just for a fraction of a second then.
pub(crate) fn finish_before_quitting(cx: &mut App) {
    finish_within(QUIT_LIMIT, cx);
}

fn finish_within(limit: Duration, cx: &mut App) {
    let mut count = unfinished_jobs(cx).subscribe();
    let finished = async move {
        // The sender is in the App.
        let _ = count.wait_for(|count| *count == 0).await;
    };
    let result = cx
        .foreground_executor()
        .block_with_timeout(limit, finished)
        .map_err(drop);
    if result.is_err() {
        tracing::error!("quitting without the changes that are still being written");
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use gpui_kit::TestAppContext;

    use super::*;

    /// A job that hangs would also hang the only thread that GPUI's tests have,
    /// so this is as far as a test of the whole window gets.
    #[gpui_kit::test]
    fn gives_up_on_a_job_that_hangs(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        cx.executor().set_block_on_ticks(100_000..=100_000);
        let started = Instant::now();
        cx.update(|cx| {
            let _hanging = Unfinished::new(cx);
            finish_within(Duration::from_millis(50), cx);
        });
        assert!(started.elapsed() >= Duration::from_millis(50));
    }
}
