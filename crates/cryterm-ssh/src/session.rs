use std::{future::pending, mem, pin::pin, sync::Arc, time::Duration};

use russh::{
    Channel, ChannelMsg, ChannelReadHalf, ChannelWriteHalf, Disconnect, Pty,
    client::{self, Handle, Msg},
    keys::PublicKey,
};
use tokio::{
    net::TcpStream,
    runtime, select,
    sync::{mpsc, watch},
    time::{Instant, sleep, timeout},
};

use crate::{
    HostKey, HostKeyPrompt, Login, LoginPrompt, SignaturePrompt,
    agent::Agent,
    client::{Client, ClientError, config},
    login::log_in,
    owner::Owner,
    transport::{Lease, Transport},
};

/// Output that waits for the owner, in chunks of up to 32 KiB. When it is
/// full, the session stops reading, which slows down the Host.
const EVENT_BUFFER: usize = 1;

/// Inputs that wait for the Host. A paste is a single one.
const INPUT_BUFFER: usize = 4096;

/// Replies that wait for the Host. A program may ask for every color of the
/// palette at once.
const REPLY_BUFFER: usize = 1024;

/// How long to wait at the end until the Host has been told.
const GOODBYE_TIMEOUT: Duration = Duration::from_secs(1);

pub struct SessionOptions {
    pub host: String,
    pub port: u16,
    /// Dropped as soon as the login is over.
    pub login: Login,
    /// The keys of which the Host has to show one. Without any, the session asks.
    pub known_host_keys: Vec<HostKey>,
    /// The keys that the Host may use through agent forwarding, which is off
    /// without any.
    pub forwarded_keys: Vec<PublicKey>,
    pub size: WindowSize,
    pub timings: SessionTimings,
}

/// How many cells the terminal has and how many pixels they cover.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowSize {
    pub columns: u16,
    pub rows: u16,
    pub pixel_width: u16,
    pub pixel_height: u16,
}

#[derive(Clone, Copy, Debug)]
pub struct SessionTimings {
    /// For everything until the shell runs, without the time in which the
    /// owner decides about the host key or answers for the login, and in which
    /// the Host checks such an answer.
    pub connect_timeout: Duration,
    /// How long the Host may be silent before it is asked for a sign of life.
    pub keepalive_interval: Duration,
    /// After how many unanswered requests the connection counts as lost.
    pub keepalive_max: usize,
}

impl Default for SessionTimings {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(10),
            keepalive_interval: Duration::from_secs(30),
            keepalive_max: 3,
        }
    }
}

#[derive(Debug)]
pub enum SessionEvent {
    /// The session waits until the prompt is answered.
    HostKey(HostKeyPrompt),
    /// The session waits until the prompt is answered. Comes after the host key
    /// is confirmed, and as often as the Host wants to know something.
    LoginQuestion(LoginPrompt),
    /// The shell runs.
    Connected,
    /// The Host does not allow agent forwarding.
    ForwardingRefused,
    /// The Host wants a signature from a forwarded key. There is one request at a
    /// time for each key, and the session goes on meanwhile. May come before
    /// `Connected`, because the Host can ask as soon as it has accepted the login.
    SignatureRequest(SignaturePrompt),
    Output(Vec<u8>),
    /// Always the last event.
    Ended(EndReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndReason {
    ClosedByUser,
    ClosedByHost {
        exit_status: Option<u32>,
    },
    /// Nothing answers at the address, or nothing that CryTerm can talk to.
    Unreachable,
    TimedOut,
    /// The Host speaks SSH, but there is no secure way to talk to it.
    NegotiationFailed,
    HostKeyRejected,
    /// The Host has none of the known keys.
    HostKeyChanged,
    AuthenticationRejected,
    /// The Host accepts the login, but opens no shell in a terminal.
    ShellRefused,
    ConnectionLost,
}

/// What the owner wants, of which only the latest state counts.
#[derive(Clone, Copy)]
pub(crate) struct Wishes {
    size: WindowSize,
    pub(crate) closed: bool,
    /// Whether agent forwarding rests.
    pub(crate) paused: bool,
    /// How often that has begun, so that nobody misses a short pause.
    pub(crate) pauses: u64,
}

/// Controls a session. Dropping it closes the session.
pub struct SessionHandle {
    input: mpsc::Sender<Vec<u8>>,
    replies: mpsc::Sender<Vec<u8>>,
    wishes: watch::Sender<Wishes>,
}

impl SessionHandle {
    /// Sends input to the shell. It is discarded when the session is over, or
    /// when the Host has not taken in thousands of earlier ones.
    pub fn send(&self, bytes: Vec<u8>) {
        if let Err(mpsc::error::TrySendError::Full(_)) = self.input.try_send(bytes) {
            tracing::warn!("discarded input, because the host does not read it");
        }
    }

    /// Sends what the terminal answers to a program. Input goes first, and
    /// replies are discarded when more than a thousand are waiting. That is not
    /// logged, because the Host could fill the log with it.
    pub fn reply(&self, bytes: Vec<u8>) {
        let _ = self.replies.try_send(bytes);
    }

    pub fn resize(&self, size: WindowSize) {
        self.wishes.send_modify(|wishes| wishes.size = size);
    }

    pub fn close(&self) {
        self.wishes.send_modify(|wishes| wishes.closed = true);
    }

    /// While this is on, the Host cannot use any key, nor see which there are, and
    /// open requests are refused.
    pub fn pause_forwarding(&self, paused: bool) {
        self.wishes.send_modify(|wishes| {
            wishes.pauses += u64::from(paused);
            wishes.paused = paused;
        });
    }

    /// Whether the session is over and the Host has been told.
    pub fn is_ended(&self) -> bool {
        self.input.is_closed()
    }

    /// Resolves once the session is over and the Host has been told.
    pub fn ended(&self) -> impl Future<Output = ()> + use<> {
        let input = self.input.clone();
        async move { input.closed().await }
    }
}

/// `None` after the last event.
pub struct SessionEvents(Option<mpsc::Receiver<SessionEvent>>);

impl SessionEvents {
    /// The next event, or `None` after the last one.
    pub async fn next(&mut self) -> Option<SessionEvent> {
        let event = self.0.as_mut()?.recv().await;
        if let Some(SessionEvent::Ended(_)) = event {
            // russh may still be about to ask for the host key.
            self.0 = None;
        }
        event
    }
}

/// Opens a session, which runs on `runtime`, and returns at once.
pub fn open(options: SessionOptions, runtime: &runtime::Handle) -> (SessionHandle, SessionEvents) {
    let (input, input_receiver) = mpsc::channel(INPUT_BUFFER);
    let (replies, reply_receiver) = mpsc::channel(REPLY_BUFFER);
    let (wishes, wishes_receiver) = watch::channel(Wishes {
        size: options.size,
        closed: false,
        paused: false,
        pauses: 0,
    });
    let (events, event_receiver) = mpsc::channel(EVENT_BUFFER);
    runtime.spawn(async move {
        let reason = run(
            options,
            input_receiver,
            reply_receiver,
            wishes_receiver,
            &events,
        )
        .await;
        tracing::info!(?reason, "session ended");
        // Fails when the owner is gone.
        let _ = events.send(SessionEvent::Ended(reason)).await;
    });
    let handle = SessionHandle {
        input,
        replies,
        wishes,
    };
    (handle, SessionEvents(Some(event_receiver)))
}

async fn run(
    options: SessionOptions,
    // Lives as long as this function, which `SessionHandle::ended` relies on.
    mut input: mpsc::Receiver<Vec<u8>>,
    mut replies: mpsc::Receiver<Vec<u8>>,
    wishes: watch::Receiver<Wishes>,
    events: &mpsc::Sender<SessionEvent>,
) -> EndReason {
    let mut closing = wishes.clone();
    let mut closed = pin!(async move {
        // An error means that the handle was dropped.
        let _ = closing.wait_for(|wishes| wishes.closed).await;
    });

    let connected = select! {
        biased;
        () = &mut closed => Err(EndReason::ClosedByUser),
        result = connect(options, &wishes, events) => result,
    };
    let shell = match connected {
        Ok(shell) => shell,
        Err(reason) => return reason,
    };

    let (mut output, channel) = shell.channel.split();
    let end = select! {
        biased;
        () = &mut closed => End::Closed(EndReason::ClosedByUser),
        end = forward_output(&mut output, shell.forwarding_refused, events) => end,
        () = forward_input(&channel, &mut input, &mut replies) => unreachable!("runs until it is dropped"),
        () = forward_size(&channel, shell.size, wishes) => unreachable!("runs until it is dropped"),
    };
    // russh waits for room in the channel. Without a reader it goes on.
    drop(output);

    let goodbye = async {
        let _ = shell
            .connection
            .disconnect(Disconnect::ByApplication, "", "")
            .await;
        shell.connection.await
    };
    let connection_result = timeout(GOODBYE_TIMEOUT, goodbye).await;
    match (end, connection_result) {
        (End::Closed(reason), _) => reason,
        // russh only ends without an error when the Host has said goodbye.
        (End::Vanished { exit_status }, Ok(Ok(()))) => EndReason::ClosedByHost { exit_status },
        (End::Vanished { .. }, _) => EndReason::ConnectionLost,
    }
}

/// A shell that runs on a Host.
struct Shell {
    connection: Handle<Client>,
    channel: Channel<Msg>,
    /// The size the Host knows.
    size: WindowSize,
    forwarding_refused: bool,
    _lease: Lease,
}

async fn connect(
    options: SessionOptions,
    wishes: &watch::Receiver<Wishes>,
    events: &mpsc::Sender<SessionEvent>,
) -> Result<Shell, EndReason> {
    let timings = options.timings;
    let (asking, asked) = watch::channel(false);
    let owner = Owner {
        events: events.clone(),
        asking,
    };
    let connecting = async {
        let stream = TcpStream::connect((options.host.as_str(), options.port))
            .await
            .map_err(|error| {
                tracing::warn!(%error, "cannot reach the host");
                EndReason::Unreachable
            })?;
        // Every key press is a small packet that should not wait for the next.
        if let Err(error) = stream.set_nodelay(true) {
            tracing::warn!(%error, "cannot turn off the delay of small packets");
        }
        let write_timeout = timings.keepalive_interval * (timings.keepalive_max as u32 + 1);
        let (transport, lease) = Transport::new(stream, write_timeout);
        let config = config(timings, &options.known_host_keys);
        let agent = Agent::new(options.forwarded_keys, events.clone(), wishes.clone());
        let forwards_agent = agent.is_some();
        let client = Client {
            known_host_keys: options.known_host_keys,
            owner: owner.clone(),
            connection: transport.connection(),
            agent,
        };
        let shared = transport.connection();
        let connection = client::connect_stream(Arc::new(config), transport, client)
            .await
            .map_err(|error| match error {
                ClientError::HostKeyRejected => EndReason::HostKeyRejected,
                ClientError::HostKeyChanged => EndReason::HostKeyChanged,
                ClientError::HungUp => EndReason::ConnectionLost,
                ClientError::Ssh(error) => {
                    tracing::warn!(%error, "cannot agree on a connection with the host");
                    match error {
                        // No SSH server, or one that hung up first.
                        russh::Error::Version | russh::Error::Disconnect | russh::Error::IO(_) => {
                            EndReason::Unreachable
                        }
                        _ => EndReason::NegotiationFailed,
                    }
                }
            })?;
        let connection = log_in(connection, options.login, &owner, shared).await?;
        let (channel, size, forwarding_refused) = start_shell(&connection, forwards_agent, wishes)
            .await
            .map_err(|error| match error {
                russh::Error::ChannelOpenFailure(_) | russh::Error::RequestDenied => {
                    tracing::warn!(%error, "the host refuses the shell");
                    EndReason::ShellRefused
                }
                error => lost(error),
            })?;
        Ok(Shell {
            connection,
            channel,
            size,
            forwarding_refused,
            _lease: lease,
        })
    };
    // `owner` lives as long as this function, so `asked` always has a sender.
    let result = without_pauses(timings.connect_timeout, asked, connecting).await;
    drop(owner);
    result.unwrap_or(Err(EndReason::TimedOut))
}

fn lost(error: russh::Error) -> EndReason {
    tracing::warn!(%error, "the connection broke before the shell was running");
    EndReason::ConnectionLost
}

/// Awaits `future` for at most `limit`, not counting the time in which
/// `paused` is true. Returns `None` when the time is up.
async fn without_pauses<T>(
    limit: Duration,
    mut paused: watch::Receiver<bool>,
    future: impl Future<Output = T>,
) -> Option<T> {
    let mut future = pin!(future);
    let mut left = limit;
    loop {
        let is_paused = *paused.borrow_and_update();
        let started = Instant::now();
        select! {
            output = &mut future => return Some(output),
            () = sleep(left), if !is_paused => return None,
            _ = paused.changed() => {
                if !is_paused {
                    left = left.saturating_sub(started.elapsed());
                }
            }
        }
    }
}

/// The shell, the size that the Host knows, and whether it has refused to forward
/// the agent.
async fn start_shell(
    connection: &Handle<Client>,
    forwards_agent: bool,
    wishes: &watch::Receiver<Wishes>,
) -> Result<(Channel<Msg>, WindowSize, bool), russh::Error> {
    let mut channel = connection.channel_open_session().await?;
    let size = wishes.borrow().size;
    if forwards_agent {
        channel.agent_forward(true).await?;
    }
    channel
        .request_pty(
            true,
            "xterm-256color",
            size.columns.into(),
            size.rows.into(),
            size.pixel_width.into(),
            size.pixel_height.into(),
            &[(Pty::IUTF8, 1)],
        )
        .await?;
    channel.request_shell(true).await?;
    let forwarding_refused = forwards_agent && !is_granted(&mut channel).await?;
    for _ in ["the terminal", "the shell"] {
        if !is_granted(&mut channel).await? {
            return Err(russh::Error::RequestDenied);
        }
    }
    Ok((channel, size, forwarding_refused))
}

/// What the Host answers to the next request that was sent.
async fn is_granted(channel: &mut Channel<Msg>) -> Result<bool, russh::Error> {
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Success) => return Ok(true),
            Some(ChannelMsg::WindowAdjusted { .. }) => {}
            Some(_) => return Ok(false),
            None => return Err(russh::Error::Disconnect),
        }
    }
}

enum End {
    /// The reason is known.
    Closed(EndReason),
    /// The connection is gone and the Host has not closed the shell first.
    Vanished { exit_status: Option<u32> },
}

async fn forward_output(
    output: &mut ChannelReadHalf,
    mut forwarding_refused: bool,
    events: &mpsc::Sender<SessionEvent>,
) -> End {
    let mut exit_status = None;
    let mut event = SessionEvent::Connected;
    loop {
        if events.send(event).await.is_err() {
            return End::Closed(EndReason::ClosedByUser);
        }
        if mem::take(&mut forwarding_refused) {
            event = SessionEvent::ForwardingRefused;
            continue;
        }
        event = loop {
            match output.wait().await {
                Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                    break SessionEvent::Output(data.into());
                }
                Some(ChannelMsg::ExitStatus {
                    exit_status: status,
                }) => exit_status = Some(status),
                Some(ChannelMsg::Close) => {
                    return End::Closed(EndReason::ClosedByHost { exit_status });
                }
                Some(_) => {}
                None => return End::Vanished { exit_status },
            }
        };
    }
}

/// Sends input, and replies while there is none, until it is dropped. That the connection is gone shows in the
/// output, of which some may still be waiting.
async fn forward_input(
    channel: &ChannelWriteHalf<Msg>,
    input: &mut mpsc::Receiver<Vec<u8>>,
    replies: &mut mpsc::Receiver<Vec<u8>>,
) {
    loop {
        let bytes = select! {
            biased;
            Some(bytes) = input.recv() => bytes,
            Some(bytes) = replies.recv() => bytes,
            else => break,
        };
        if channel.data_bytes(bytes).await.is_err() {
            break;
        }
    }
    pending().await
}

/// Passes on size changes until it is dropped.
async fn forward_size(
    channel: &ChannelWriteHalf<Msg>,
    mut known: WindowSize,
    mut wishes: watch::Receiver<Wishes>,
) {
    loop {
        let size = wishes.borrow_and_update().size;
        if size != known {
            known = size;
            let sent = channel.window_change(
                size.columns.into(),
                size.rows.into(),
                size.pixel_width.into(),
                size.pixel_height.into(),
            );
            if sent.await.is_err() {
                break;
            }
        }
        if wishes.changed().await.is_err() {
            break;
        }
    }
    pending().await
}

#[cfg(test)]
mod tests {
    use russh::keys::{PublicKey, ssh_key::public::Ed25519PublicKey};

    use super::*;

    /// russh has a sender of its own, which can still ask for the host key when
    /// the session is cancelled in that moment. From outside that takes luck.
    #[tokio::test]
    async fn nothing_comes_after_the_end() {
        let (sender, receiver) = mpsc::channel(2);
        let mut events = SessionEvents(Some(receiver));
        let reason = EndReason::ClosedByUser;
        sender.send(SessionEvent::Ended(reason)).await.unwrap();
        let key = PublicKey::from(Ed25519PublicKey([0; 32]));
        let (prompt, answer) = HostKeyPrompt::new(HostKey::new(key));
        sender.send(SessionEvent::HostKey(prompt)).await.unwrap();

        assert!(matches!(events.next().await, Some(SessionEvent::Ended(_))));
        // Without an owner the question answers itself with no.
        let answer = timeout(Duration::from_secs(1), answer).await;
        assert!(matches!(answer, Ok(Err(_))));
        assert!(events.next().await.is_none());
    }
}
