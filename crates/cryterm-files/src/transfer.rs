//! Copying files and folders, from any side to any other.

mod exists;
mod file;
mod job;
mod measure;

use cryterm_ssh::{RemoteFiles, RemotePath};
use tokio::{
    runtime,
    sync::{mpsc, watch},
};

pub use exists::{ExistsAnswer, ExistsPrompt};
pub use measure::Progress;

use crate::{Entry, FileError, FilePath, Files, Problem, WorkingCopy, details::Details};
pub(crate) use file::Track;
use file::{Copy, Places};
use job::Job;
use measure::Measure;

/// What to copy to where.
pub struct Order {
    pub from: Files,
    pub sources: Vec<FilePath>,
    /// If it is the same Host as `from`, it must be a clone of that, or a file could be
    /// copied onto itself unnoticed.
    pub to: Files,
    pub folder: FilePath,
}

pub enum TransferEvent {
    /// The transfer goes on with other files meanwhile.
    Exists(ExistsPrompt),
    /// Always one of these two is the last event, unless the transfer was cancelled.
    Finished {
        problems: Vec<Problem>,
        rest: Rest,
    },
    Stopped {
        error: FileError,
        rest: Rest,
    },
}

/// What a transfer has not done yet, and what it must know to go on.
///
/// It may have files that are half done. Someone who does not want to go on calls
/// [`Rest::remove`].
pub struct Rest(Job);

impl Rest {
    /// Removes what is half done. `to` is where the transfer went.
    pub async fn remove(self, to: &Files) {
        self.0.remove_parts(to).await;
    }
}

/// Copies, and is cancelled when the handle is dropped.
pub fn start(order: Order, runtime: &runtime::Handle) -> (TransferHandle, TransferEvents) {
    let job = Job::new(order.sources, order.folder);
    spawn(job, order.from, order.to, runtime)
}

/// Goes on where it stopped, or tries what had problems. A file whose source has changed
/// begins anew.
pub fn resume(
    rest: Rest,
    from: Files,
    to: Files,
    runtime: &runtime::Handle,
) -> (TransferHandle, TransferEvents) {
    let mut job = rest.0;
    job.try_again();
    spawn(job, from, to, runtime)
}

fn spawn(
    mut job: Job,
    from: Files,
    to: Files,
    runtime: &runtime::Handle,
) -> (TransferHandle, TransferEvents) {
    let (events, receiver) = mpsc::unbounded_channel();
    let (cancel, mut cancelled) = watch::channel(false);
    let (running, ended) = watch::channel(());
    let handle = TransferHandle {
        measure: job.measure(),
        cancel,
        ended,
    };
    runtime.spawn(async move {
        let _running = running;
        let ended = tokio::select! {
            biased;
            // Also when the handle is gone.
            _ = cancelled.wait_for(|&is_cancelled| is_cancelled) => None,
            ended = job.run(&from, &to, &events) => Some(ended),
        };
        job.measure().end();
        let event = match ended {
            None => return job.remove_parts(&to).await,
            Some(Ok(())) => TransferEvent::Finished {
                problems: job.problems(),
                rest: Rest(job),
            },
            Some(Err(error)) => TransferEvent::Stopped {
                error,
                rest: Rest(job),
            },
        };
        // Fails if nobody wants to know.
        let _ = events.send(event);
    });
    (handle, TransferEvents(receiver))
}

pub struct TransferHandle {
    measure: std::sync::Arc<Measure>,
    cancel: watch::Sender<bool>,
    ended: watch::Receiver<()>,
}

impl TransferHandle {
    pub fn progress(&self) -> Progress {
        self.measure.progress()
    }

    /// Also removes what is half done. There are no more events then.
    pub fn cancel(&self) {
        self.cancel.send_replace(true);
    }

    /// Waits until nothing is copied or removed any more.
    pub fn ended(&self) -> impl Future<Output = ()> + Send + use<> {
        let mut ended = self.ended.clone();
        async move { while ended.changed().await.is_ok() {} }
    }
}

pub struct TransferEvents(mpsc::UnboundedReceiver<TransferEvent>);

impl TransferEvents {
    pub async fn next(&mut self) -> Option<TransferEvent> {
        self.0.recv().await
    }
}

/// Puts a Working Copy in the place of a file, which keeps its rights and its owner. If there
/// is none, it creates one with the rights in `mode`. Returns what is there now.
pub async fn replace_file(
    source: &WorkingCopy,
    to: &RemoteFiles,
    path: &RemotePath,
    mode: Option<u32>,
) -> Result<Entry, FileError> {
    let target = FilePath::Host(path.clone());
    put_file(source, to, mode, async |copy| {
        copy.replace(&target).await?;
        Ok(target)
    })
    .await
}

/// Puts a Working Copy beside a file, whose rights are in `mode`. It gets the same name with
/// a number. Returns what is there now.
pub async fn put_file_beside(
    source: &WorkingCopy,
    to: &RemoteFiles,
    path: &RemotePath,
    mode: Option<u32>,
) -> Result<Entry, FileError> {
    let folder = FilePath::Host(path.parent().ok_or(FileError::Unsupported)?);
    put_file(source, to, mode, async |copy| {
        copy.create_numbered(&folder, path.name()).await
    })
    .await
}

async fn put_file(
    source: &WorkingCopy,
    to: &RemoteFiles,
    mode: Option<u32>,
    put: impl AsyncFnOnce(&Copy) -> Result<FilePath, FileError>,
) -> Result<Entry, FileError> {
    let track = &source.upload;
    let source = FilePath::Device(source.path().to_owned());
    let to = Files::Host(to.clone());
    let details = Files::Device.stat_behind(&source).await?;
    track.again(Details { mode, ..details });
    let copy = Copy {
        from: &Files::Device,
        source: &source,
        to: &to,
        track,
        places: &Places::default(),
        measure: &Measure::default(),
    };
    match put(&copy).await {
        Ok(target) => to.details_behind(&target).await,
        Err(error) => {
            // What matters is why it did not work. If the connection is lost, the next try
            // removes what is half done, or completes it.
            let _ = copy.discard().await;
            Err(error)
        }
    }
}

/// Whether nothing more can be copied after this error. All others belong to one file.
pub(crate) fn is_the_end(error: &FileError) -> bool {
    matches!(
        error,
        FileError::ConnectionLost | FileError::TimedOut | FileError::NoSpace
    )
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::*;

    #[test]
    fn stops_only_when_nothing_else_would_work_either() {
        for error in [
            io::ErrorKind::StorageFull.into(),
            io::Error::from(cryterm_ssh::RemoteFileError::ConnectionLost),
            io::Error::from(cryterm_ssh::RemoteFileError::TimedOut),
        ] {
            assert!(is_the_end(&error.into()));
        }
        for error in [
            FileError::NotFound,
            FileError::NotAllowed,
            FileError::AlreadyExists,
            FileError::InvalidName,
            FileError::Unsupported,
            FileError::Refused("Failure".into()),
        ] {
            assert!(!is_the_end(&error), "{error:?}");
        }
    }
}
