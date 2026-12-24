//! Port forwards: a connection of their own to a Host, without a shell, that carries the
//! connections of programs.

mod local_port;
mod monitor;
mod remote_port;
mod socks;
mod transfer;

use std::{convert::Infallible, fmt, future::pending, sync::Arc, time::Duration};

use russh::{ChannelOpenFailure, client::Handle};
use tokio::{
    net::TcpStream,
    runtime, select,
    sync::{mpsc, watch},
    task::JoinSet,
    time::{sleep, timeout},
};

use crate::{
    EndReason, Hop, HostKeyPrompt, LoginPrompt, SessionTimings, Stop,
    client::{Client, Guest},
    connection::{Connection, Limits, broken, leave, log_in_along},
    owner::Question,
};

pub(crate) use remote_port::{RemoteChannel, RemotePort};

pub use monitor::{Activity, Failure, FailureReason};

use local_port::{LocalPort, ReservedPort};
use monitor::{Monitor, Open, Others};
use transfer::transfer;

/// Events that wait for the owner.
const EVENT_BUFFER: usize = 1;

/// How many connections a port forward carries at once.
const MAX_CONNECTIONS: usize = 128;

/// How much the Host may send on each connection before it hears from this side.
const RECEIVE_WINDOW: u32 = 1024 * 1024;

/// Has room for the windows of all connections, and for what the packets add to them.
const READ_AHEAD: usize = MAX_CONNECTIONS * RECEIVE_WINDOW as usize + 4 * 1024 * 1024;

/// When to renew the keys, if the Host does not do so before. With several busy channels
/// that has to be left to the Host: russh hangs up when more than twice the receive window
/// arrives after it has asked for new keys. OpenSSH renews them after 1 GiB or 64 GiB,
/// depending on the cipher, and never because of the time.
///
/// Every packet needs a number that was not used with the same key, and there are 2^32.
/// For those of the Host it takes care itself.
const KEY_LIMITS: russh::Limits = russh::Limits {
    rekey_write_limit: 1 << 32,
    rekey_read_limit: usize::MAX,
    rekey_time_limit: Duration::MAX,
};

/// How long a program may take to say where it wants to connect to.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// How long to wait before accepting programs again when the system does not let any in,
/// which is mostly because too many files are open.
const ACCEPT_PAUSE: Duration = Duration::from_millis(100);

/// How long the Host may take at the end to close its port.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);

pub struct ForwardOptions {
    /// The way to the target, in this order. Without any, the port forward goes there
    /// directly.
    pub jump_hosts: Vec<Hop>,
    pub target: Hop,
    pub rule: ForwardRule,
    pub timings: SessionTimings,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForwardRule {
    /// The port opens on this device, the Host connects to the destination.
    Local {
        bind: Endpoint,
        destination: Endpoint,
    },
    /// The port opens on the Host, this device connects to the destination.
    Remote {
        bind: Endpoint,
        destination: Endpoint,
    },
    /// The port opens on this device and speaks SOCKS5.
    Dynamic { bind: Endpoint },
}

#[derive(Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub address: String,
    pub port: u16,
}

/// Leaves out what the user connects to, so that it does not end up in a log.
impl fmt::Debug for Endpoint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Endpoint").finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub enum ForwardEvent {
    /// The port forward waits until the prompt is answered.
    HostKey { stop: Stop, prompt: HostKeyPrompt },
    /// The port forward waits until the prompt is answered. Comes after the host key is
    /// confirmed, and as often as the Host wants to know something.
    LoginQuestion { stop: Stop, prompt: LoginPrompt },
    /// The port is open.
    Running,
    /// Always the last event.
    Ended(ForwardEnd),
}

impl From<(Stop, Question)> for ForwardEvent {
    fn from((stop, question): (Stop, Question)) -> Self {
        match question {
            Question::HostKey(prompt) => Self::HostKey { stop, prompt },
            Question::Login(prompt) => Self::LoginQuestion { stop, prompt },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForwardEnd {
    Stopped,
    /// `stop` tells where the reason lies.
    Connection {
        stop: Stop,
        reason: EndReason,
    },
    /// Another program on this device listens there.
    PortInUse,
    /// The system does not allow the user to open the port.
    PortNotAllowed,
    /// This device has no such address.
    AddressNotAvailable,
    /// The Host does not open the port.
    RefusedByHost,
}

/// Controls a port forward. Dropping it stops the port forward.
pub struct ForwardHandle {
    stopped: watch::Sender<bool>,
    /// Closed once the port forward is over.
    running: watch::Receiver<()>,
    monitor: Arc<Monitor>,
}

impl ForwardHandle {
    pub fn stop(&self) {
        self.stopped.send_replace(true);
    }

    /// Whether the port forward is over and the Host has been told.
    pub fn is_ended(&self) -> bool {
        self.running.has_changed().is_err()
    }

    /// Resolves once the port forward is over and the Host has been told.
    pub fn ended(&self) -> impl Future<Output = ()> + use<> {
        let mut running = self.running.clone();
        async move { while running.changed().await.is_ok() {} }
    }

    pub fn activity(&self) -> Activity {
        self.monitor.activity()
    }
}

/// `None` after the last event.
pub struct ForwardEvents(Option<mpsc::Receiver<ForwardEvent>>);

impl ForwardEvents {
    /// The next event, or `None` after the last one.
    pub async fn next(&mut self) -> Option<ForwardEvent> {
        let event = self.0.as_mut()?.recv().await;
        if let Some(ForwardEvent::Ended(_)) = event {
            // russh may still be about to ask for the host key.
            self.0 = None;
        }
        event
    }
}

/// Opens a port forward, which runs on `runtime`, and returns at once.
pub fn open_forward(
    options: ForwardOptions,
    runtime: &runtime::Handle,
) -> (ForwardHandle, ForwardEvents) {
    let (stopped, mut stopping) = watch::channel(false);
    let (is_running, running) = watch::channel(());
    let (events, event_receiver) = mpsc::channel(EVENT_BUFFER);
    let monitor = Arc::new(Monitor::default());
    let monitoring = Arc::clone(&monitor);
    runtime.spawn(async move {
        let stopped = async {
            // An error means that the handle was dropped.
            let _ = stopping.wait_for(|stopped| *stopped).await;
        };
        let end = run(options, stopped, &monitoring, &events).await;
        drop(is_running);
        tracing::info!(?end, "port forward ended");
        // Fails when the owner is gone.
        let _ = events.send(ForwardEvent::Ended(end)).await;
    });
    let handle = ForwardHandle {
        stopped,
        running,
        monitor,
    };
    (handle, ForwardEvents(Some(event_receiver)))
}

async fn run(
    options: ForwardOptions,
    stopped: impl Future<Output = ()>,
    monitor: &Arc<Monitor>,
    events: &mpsc::Sender<ForwardEvent>,
) -> ForwardEnd {
    let remote_port = match &options.rule {
        ForwardRule::Remote { bind, .. } => Some(bind.clone()),
        ForwardRule::Local { .. } | ForwardRule::Dynamic { .. } => None,
    };
    let mut path = Vec::new();
    let mut programs = JoinSet::new();
    let end = select! {
        biased;
        () = stopped => ForwardEnd::Stopped,
        result = forward(options, &mut path, &mut programs, monitor, events) => {
            let Err(end) = result;
            end
        }
    };
    // The port on this device is closed by now. The connections end before the way that
    // carries them.
    programs.shutdown().await;
    let broken = broken(&path);
    if end == ForwardEnd::Stopped
        && let Some(Endpoint { address, port }) = remote_port
        && let Some(target) = path.last().filter(|last| last.stop == Stop::Target)
    {
        let closing = target.handle.cancel_tcpip_forward(address, port.into());
        // Otherwise the Host closes it with the connection.
        let _ = timeout(CLOSE_TIMEOUT, closing).await;
    }
    leave(path).await;
    match (end, broken) {
        // That is also how it looks when a Jump Host before it is gone.
        (
            ForwardEnd::Connection {
                reason: EndReason::Unreachable | EndReason::ConnectionLost,
                ..
            },
            Some(stop),
        ) => ForwardEnd::Connection {
            stop,
            reason: EndReason::ConnectionLost,
        },
        (end, _) => end,
    }
}

/// Where the connections of programs come from, and where they go.
enum Way {
    /// Without a destination every program names one itself.
    FromDevice {
        port: ReservedPort,
        destination: Option<Endpoint>,
    },
    FromHost {
        bind: Endpoint,
        channels: mpsc::Receiver<RemoteChannel>,
        destination: Endpoint,
    },
}

/// Runs until the port forward ends by itself. Leaves the connections to the Hosts in
/// `path` and those of the programs in `programs`, also when it is cancelled.
async fn forward(
    options: ForwardOptions,
    path: &mut Vec<Connection>,
    programs: &mut JoinSet<()>,
    monitor: &Arc<Monitor>,
    events: &mpsc::Sender<ForwardEvent>,
) -> Result<Infallible, ForwardEnd> {
    // A port on this device comes before the login, so that one that is in use costs no
    // one-time code.
    let from_device = async |bind, destination| {
        let port = ReservedPort::new(&bind).await?;
        Ok((Way::FromDevice { port, destination }, None))
    };
    let (way, guest) = match options.rule {
        ForwardRule::Local { bind, destination } => from_device(bind, Some(destination)).await?,
        ForwardRule::Dynamic { bind } => from_device(bind, None).await?,
        ForwardRule::Remote { bind, destination } => {
            let (port, channels) = RemotePort::new(bind.port);
            let way = Way::FromHost {
                bind,
                channels,
                destination,
            };
            (way, Some(Guest::RemotePort(port)))
        }
    };
    let limits = Limits {
        receive_window: RECEIVE_WINDOW,
        read_ahead: READ_AHEAD,
        key_limits: KEY_LIMITS,
        timings: options.timings,
    };
    let is_open = log_in_along(
        options.jump_hosts,
        options.target,
        path,
        limits,
        Arc::new(events.clone()),
        guest,
        async |target: &Handle<Client>| match &way {
            Way::FromDevice { .. } => Ok(true),
            Way::FromHost { bind, .. } => open_remote_port(target, bind).await,
        },
    );
    match is_open.await {
        Ok(true) => {}
        Ok(false) => return Err(ForwardEnd::RefusedByHost),
        Err((stop, reason)) => return Err(ForwardEnd::Connection { stop, reason }),
    }

    let target = path.last_mut().expect("the login has left it there");
    let host = Arc::clone(&target.handle);
    let serving = async {
        match way {
            Way::FromDevice { port, destination } => {
                let port = port.listen()?;
                // Fails when nobody wants to know.
                let _ = events.send(ForwardEvent::Running).await;
                serve_port(port, destination, &host, programs, monitor).await
            }
            Way::FromHost {
                channels,
                destination,
                ..
            } => {
                let _ = events.send(ForwardEvent::Running).await;
                let connect_timeout = options.timings.connect_timeout;
                serve_remote_port(channels, destination, connect_timeout, programs, monitor).await;
                // The connection is about to be lost.
                pending().await
            }
        }
    };
    select! {
        result = serving => result,
        () = target.lost() => Err(ForwardEnd::Connection {
            stop: Stop::Target,
            reason: EndReason::ConnectionLost,
        }),
    }
}

/// Returns whether the Host opens the port.
async fn open_remote_port(host: &Handle<Client>, bind: &Endpoint) -> Result<bool, EndReason> {
    match host.tcpip_forward(&bind.address, bind.port.into()).await {
        Ok(_) => Ok(true),
        Err(russh::Error::RequestDenied) => Ok(false),
        Err(error) => {
            tracing::warn!(%error, "the connection broke before the port was open");
            Err(EndReason::ConnectionLost)
        }
    }
}

/// Carries every program that connects to `port`, until it is cancelled.
async fn serve_port(
    port: LocalPort,
    destination: Option<Endpoint>,
    host: &Arc<Handle<Client>>,
    programs: &mut JoinSet<()>,
    monitor: &Arc<Monitor>,
) -> ! {
    loop {
        select! {
            // Makes room again.
            Some(_) = programs.join_next() => {}
            // Those for whom there is no room wait until they are accepted.
            accepted = port.accept(), if programs.len() < MAX_CONNECTIONS => match accepted {
                Ok(program) => {
                    let destination = destination.clone();
                    let host = Arc::clone(host);
                    let open = Open::new(monitor, Others::Show);
                    programs.spawn(carry_to_host(program, destination, host, open));
                }
                Err(error) => {
                    tracing::warn!(%error, "cannot accept a program");
                    sleep(ACCEPT_PAUSE).await;
                }
            },
        }
    }
}

/// Connects a program with its destination through the Host. Without a destination the
/// program names one itself.
async fn carry_to_host(
    mut program: TcpStream,
    destination: Option<Endpoint>,
    host: Arc<Handle<Client>>,
    open: Open,
) {
    let speaks_socks = destination.is_none();
    let destination = match destination {
        Some(destination) => destination,
        None => match timeout(HANDSHAKE_TIMEOUT, socks::read_request(&mut program)).await {
            Ok(Ok(destination)) => destination,
            // It does not speak SOCKS5, or wants something else than to connect.
            Ok(Err(_)) | Err(_) => return,
        },
    };
    let Endpoint { address, port } = destination.clone();
    let channel = host.channel_open_direct_tcpip(address, port.into(), "127.0.0.1", 0);
    let channel = match channel.await {
        Ok(channel) => channel,
        Err(russh::Error::ChannelOpenFailure(failure)) => {
            let reason = match failure {
                ChannelOpenFailure::ConnectFailed => FailureReason::UnreachableFromHost,
                _ => FailureReason::ForbiddenByHost,
            };
            open.monitor().fail(destination, reason);
            if speaks_socks {
                let rejecting = socks::reject(&mut program, reason);
                let _ = timeout(HANDSHAKE_TIMEOUT, rejecting).await;
            }
            return;
        }
        // The Host is gone, which ends the port forward.
        Err(_) => return,
    };
    if speaks_socks && socks::accept(&mut program).await.is_err() {
        // Dropping the channel would leave it open.
        let _ = channel.close().await;
        return;
    }
    transfer(program, channel, destination, open).await;
}

/// Carries every connection to the port on the Host, until it is cancelled.
async fn serve_remote_port(
    mut channels: mpsc::Receiver<RemoteChannel>,
    destination: Endpoint,
    connect_timeout: Duration,
    programs: &mut JoinSet<()>,
    monitor: &Arc<Monitor>,
) {
    loop {
        select! {
            // First, so that those who are done do not count any more.
            biased;
            Some(_) = programs.join_next() => {}
            Some(channel) = channels.recv() => {
                let destination = destination.clone();
                if programs.len() == MAX_CONNECTIONS {
                    // At the Host nobody can wait.
                    channel.reply.reject(ChannelOpenFailure::ResourceShortage).await;
                    monitor.fail(destination, FailureReason::TooManyConnections);
                    continue;
                }
                let open = Open::new(monitor, Others::AreHidden);
                programs.spawn(carry_to_device(channel, destination, connect_timeout, open));
            }
            else => return,
        }
    }
}

/// Connects somebody at the Host with the destination that this device reaches.
async fn carry_to_device(
    RemoteChannel { channel, reply }: RemoteChannel,
    destination: Endpoint,
    connect_timeout: Duration,
    open: Open,
) {
    let stream = TcpStream::connect((destination.address.as_str(), destination.port));
    match timeout(connect_timeout, stream).await {
        Ok(Ok(program)) => {
            reply.accept().await;
            transfer(program, channel, destination, open).await;
        }
        Ok(Err(_)) | Err(_) => {
            open.monitor()
                .fail(destination, FailureReason::UnreachableFromDevice);
            reply.reject(ChannelOpenFailure::ConnectFailed).await;
        }
    }
}
