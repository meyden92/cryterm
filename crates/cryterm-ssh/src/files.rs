//! A connection for the files of a Host. It logs in as a session does and then speaks SFTP
//! instead of starting a shell.

use std::{pin::pin, sync::Arc, time::Duration};

use futures_util::{StreamExt as _, stream::FuturesUnordered};
use russh::client::Handle;
use tokio::{
    runtime, select,
    sync::{mpsc, oneshot, watch},
    time::timeout,
};

use crate::{
    EndReason, Hop, HostKeyPrompt, LoginPrompt, RemoteFileError, RemoteFiles, RemotePath,
    SessionTimings, Stop,
    client::Client,
    connection::{Connection, Limits, broken, leave, log_in_along},
    owner::Question,
    remote_files::ANSWER_TIMEOUT,
    session::is_granted,
};

/// Events that wait for the owner.
const EVENT_BUFFER: usize = 1;

/// Channels that wait to be opened.
const REQUEST_BUFFER: usize = 16;

/// How much the Host may send on one channel before it hears from this side. Limits how
/// fast a file comes over a long way: at 30 ms, this is about 65 MiB per second.
const RECEIVE_WINDOW: u32 = 2 * 1024 * 1024;

/// Has room for the windows of five channels, which is as many as the app uses for a Host.
/// OpenSSH allows ten.
const READ_AHEAD: usize = 12 * 1024 * 1024;

/// When to renew the keys, if the Host does not do so before. With several busy channels
/// that has to be left to the Host: russh hangs up when more than twice the receive window
/// arrives after it has asked for new keys. OpenSSH renews them after 1 GiB or 64 GiB,
/// depending on the cipher, and never because of the time.
///
/// Every packet needs a number that was not used with the same key, and there are 2^32.
/// Reading and writing files takes far more than eight bytes for each. For those of the Host
/// it takes care itself.
const KEY_LIMITS: russh::Limits = russh::Limits {
    rekey_write_limit: 1 << 35,
    rekey_read_limit: usize::MAX,
    rekey_time_limit: Duration::MAX,
};

pub struct FilesOptions {
    /// The way to the target, in this order.
    pub jump_hosts: Vec<Hop>,
    pub target: Hop,
    pub timings: SessionTimings,
}

#[derive(Debug)]
pub enum FilesEvent {
    /// Nothing goes on until the prompt is answered.
    HostKey { stop: Stop, prompt: HostKeyPrompt },
    /// The same. Comes after the host key is confirmed, and as often as the Host wants to
    /// know something.
    LoginQuestion { stop: Stop, prompt: LoginPrompt },
    /// The Host shows its files, and this folder first.
    Connected { home: RemotePath },
    /// Always the last event.
    Ended(FilesEnd),
}

impl From<(Stop, Question)> for FilesEvent {
    fn from((stop, question): (Stop, Question)) -> Self {
        match question {
            Question::HostKey(prompt) => Self::HostKey { stop, prompt },
            Question::Login(prompt) => Self::LoginQuestion { stop, prompt },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilesEnd {
    /// `stop` tells where the reason lies.
    Connection { stop: Stop, reason: EndReason },
    /// The Host accepts the login, but does not speak SFTP.
    NotOffered,
}

/// Controls the connection, which closes when the last clone is dropped.
#[derive(Clone)]
pub struct FilesHandle {
    closed: watch::Sender<bool>,
    channels: mpsc::Sender<Request>,
}

/// Where the new channel goes.
type Request = oneshot::Sender<Result<RemoteFiles, RemoteFileError>>;

impl FilesHandle {
    pub fn close(&self) {
        self.closed.send_replace(true);
    }

    /// Whether the connection is over and the Host has been told.
    pub fn is_ended(&self) -> bool {
        self.channels.is_closed()
    }

    /// Resolves once the connection is over and the Host has been told.
    pub fn ended(&self) -> impl Future<Output = ()> + Send + use<> {
        let channels = self.channels.clone();
        async move { channels.closed().await }
    }

    /// Opens a further channel once the connection is made. What takes long on one does not
    /// hold up the others.
    pub async fn channel(&self) -> Result<RemoteFiles, RemoteFileError> {
        let (request, channel) = oneshot::channel();
        // Fails when the connection is over, as the answer does.
        let _ = self.channels.send(request).await;
        channel
            .await
            .unwrap_or(Err(RemoteFileError::ConnectionLost))
    }
}

/// `None` after the last event.
pub struct FilesEvents(Option<mpsc::Receiver<FilesEvent>>);

impl FilesEvents {
    /// The next event, or `None` after the last one.
    pub async fn next(&mut self) -> Option<FilesEvent> {
        let event = self.0.as_mut()?.recv().await;
        if let Some(FilesEvent::Ended(_)) = event {
            // russh may still be about to ask for the host key.
            self.0 = None;
        }
        event
    }
}

/// Connects for the files of a Host, which runs on `runtime`, and returns at once.
pub fn open_files(options: FilesOptions, runtime: &runtime::Handle) -> (FilesHandle, FilesEvents) {
    let (closed, closing) = watch::channel(false);
    let (channels, requests) = mpsc::channel(REQUEST_BUFFER);
    let (events, receiver) = mpsc::channel(EVENT_BUFFER);
    runtime.spawn(async move {
        let end = run(options, requests, closing, &events).await;
        tracing::info!(?end, "connection for files ended");
        // Fails when the owner is gone.
        let _ = events.send(FilesEvent::Ended(end)).await;
    });
    (
        FilesHandle { closed, channels },
        FilesEvents(Some(receiver)),
    )
}

async fn run(
    options: FilesOptions,
    // Lives as long as this function, which `FilesHandle::ended` relies on.
    mut requests: mpsc::Receiver<Request>,
    mut closing: watch::Receiver<bool>,
    events: &mpsc::Sender<FilesEvent>,
) -> FilesEnd {
    let mut closed = pin!(async move {
        // An error means that all handles were dropped.
        let _ = closing.wait_for(|&is_closed| is_closed).await;
    });

    let limits = Limits {
        receive_window: RECEIVE_WINDOW,
        read_ahead: READ_AHEAD,
        key_limits: KEY_LIMITS,
        timings: options.timings,
    };
    let mut path = Vec::new();
    let connecting = log_in_along(
        options.jump_hosts,
        options.target,
        &mut path,
        limits,
        Arc::new(events.clone()),
        None,
        first_channel,
    );
    let connected = select! {
        biased;
        () = &mut closed => Err((Stop::Target, EndReason::ClosedByUser)),
        connected = connecting => connected,
    };
    let (first, home) = match connected {
        Ok(Some(connected)) => connected,
        Ok(None) => {
            leave(path).await;
            return FilesEnd::NotOffered;
        }
        Err((stop, reason)) => {
            let broken = match reason {
                // That is also how it looks when a Jump Host before it is gone.
                EndReason::Unreachable | EndReason::ConnectionLost => broken(&path),
                _ => None,
            };
            leave(path).await;
            return match broken {
                Some(stop) => FilesEnd::Connection {
                    stop,
                    reason: EndReason::ConnectionLost,
                },
                None => FilesEnd::Connection { stop, reason },
            };
        }
    };

    let is_closed = select! {
        biased;
        () = &mut closed => true,
        () = serve(first, home, &mut requests, &mut path, events) => false,
    };
    let broken = broken(&path);
    let said_goodbye = leave(path).await;
    let (stop, reason) = if is_closed {
        (Stop::Target, EndReason::ClosedByUser)
    } else if said_goodbye {
        (Stop::Target, EndReason::ClosedByHost { exit_status: None })
    } else {
        (broken.unwrap_or(Stop::Target), EndReason::ConnectionLost)
    };
    FilesEnd::Connection { stop, reason }
}

/// Opens channels until the connection is gone.
async fn serve(
    first: RemoteFiles,
    home: RemotePath,
    requests: &mut mpsc::Receiver<Request>,
    path: &mut [Connection],
    events: &mpsc::Sender<FilesEvent>,
) {
    let target = path.last_mut().expect("it is connected");
    let handle = Arc::clone(&target.handle);
    let mut lost = pin!(target.lost());
    // Fails when the owner is gone, who then drops the handle as well.
    let _ = events.send(FilesEvent::Connected { home }).await;
    let mut unused = Some(first);
    let mut opening = FuturesUnordered::new();
    loop {
        select! {
            () = &mut lost => return,
            Some(request) = requests.recv() => {
                let unused = unused.take();
                let handle = &handle;
                opening.push(async move {
                    let channel = match unused {
                        Some(channel) => Ok(channel),
                        None => open_channel(handle).await,
                    };
                    // Fails when nobody waits for it any more.
                    let _ = request.send(channel);
                });
            }
            Some(()) = opening.next() => {}
        }
    }
}

/// With the folder in which the login begins, or `None` if the Host does not speak SFTP.
async fn first_channel(
    target: &Handle<Client>,
) -> Result<Option<(RemoteFiles, RemotePath)>, EndReason> {
    let opened = async {
        let files = open_channel(target).await?;
        let home = files.resolve(&".".into()).await?;
        Ok::<_, RemoteFileError>((files, home))
    };
    match opened.await {
        Ok(opened) => Ok(Some(opened)),
        Err(error) if target.is_closed() => {
            tracing::warn!(
                ?error,
                "the connection broke before the host showed its files"
            );
            Err(EndReason::ConnectionLost)
        }
        // Some Hosts accept the request without having a program for it, and close the
        // channel.
        Err(error) => {
            tracing::warn!(?error, "the host does not offer SFTP");
            Ok(None)
        }
    }
}

async fn open_channel(target: &Handle<Client>) -> Result<RemoteFiles, RemoteFileError> {
    let opened = async {
        let mut channel = target.channel_open_session().await?;
        channel.request_subsystem(true, "sftp").await?;
        match is_granted(&mut channel).await? {
            true => Ok(channel),
            false => Err(russh::Error::RequestDenied),
        }
    };
    // Also a request without an answer uses up one of the few channels.
    let opened = timeout(ANSWER_TIMEOUT, opened)
        .await
        .map_err(|_| RemoteFileError::TimedOut)?;
    let channel = opened.map_err(|error| match error {
        russh::Error::ChannelOpenFailure(_) | russh::Error::RequestDenied => {
            RemoteFileError::Unsupported
        }
        _ => RemoteFileError::ConnectionLost,
    })?;
    RemoteFiles::over(channel.into_stream()).await
}
