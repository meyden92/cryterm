//! The way to a Host: one connection after the other, each with a confirmed host key and
//! an accepted login. What the last one is for is not known here.

use std::{pin::pin, sync::Arc, time::Duration};

use russh::{
    ChannelOpenFailure, Disconnect,
    client::{self, Handle},
};
use tokio::{
    net::TcpStream,
    select,
    sync::watch,
    time::{Instant, sleep, timeout},
};

use crate::{
    EndReason, Hop, SessionTimings, Stop,
    client::{Client, ClientError, Guest, config},
    login::log_in,
    owner::{AsksOwner, Owner},
    transport::{Lease, Transport},
};

/// How long to wait at the end until the Host has been told.
const GOODBYE_TIMEOUT: Duration = Duration::from_secs(1);

/// Applies to every connection on the way.
#[derive(Clone)]
pub(crate) struct Limits {
    /// How much a Host may send on one channel before it hears from this side.
    pub(crate) receive_window: u32,
    /// How many bytes to read ahead at most while a write waits. Has to be more than the
    /// receive windows of all channels that are open at the same time, also those to the
    /// agent, and what the packets add to them.
    pub(crate) read_ahead: usize,
    pub(crate) key_limits: russh::Limits,
    pub(crate) timings: SessionTimings,
}

/// The connection to a Host that has accepted the login.
pub(crate) struct Connection {
    pub(crate) stop: Stop,
    pub(crate) handle: Arc<Handle<Client>>,
    lease: Lease,
}

impl Connection {
    /// Resolves once the connection is gone.
    pub(crate) async fn lost(&mut self) {
        self.lease.closed().await;
    }
}

/// The first connection that is gone. Those after it ran through it.
pub(crate) fn broken(path: &[Connection]) -> Option<Stop> {
    let broken = path.iter().find(|connection| connection.handle.is_closed());
    broken.map(|connection| connection.stop)
}

/// Leaves it to the Host to renew the keys, as several busy channels need it: russh hangs
/// up when more than twice the receive window arrives after it has asked for new keys.
/// OpenSSH renews them after 1 GiB or 64 GiB, depending on the cipher, and never because of
/// the time.
///
/// Every packet needs a number that was not used with the same key, and there are 2^32. For
/// those of the Host it takes care itself. For those of this side, `write_limit` tells how
/// many bytes surely fit into fewer packets.
pub(crate) const fn keys_from_host(write_limit: usize) -> russh::Limits {
    russh::Limits {
        rekey_write_limit: write_limit,
        rekey_read_limit: usize::MAX,
        rekey_time_limit: Duration::MAX,
    }
}

/// Closes all connections, the last one first, because the others carry it. Nobody else
/// may use them any more. Returns whether the last Host has said goodbye itself.
pub(crate) async fn leave(mut path: Vec<Connection>) -> bool {
    let mut said_goodbye = None;
    let goodbyes = async {
        while let Some(Connection {
            handle,
            lease: _lease,
            ..
        }) = path.pop()
        {
            let _ = handle.disconnect(Disconnect::ByApplication, "", "").await;
            let handle = Arc::into_inner(handle).expect("nobody else uses it");
            // russh only ends without an error when the Host has said goodbye.
            let result = handle.await;
            said_goodbye.get_or_insert(result.is_ok());
        }
    };
    // Whatever is left closes when it is dropped.
    let _ = timeout(GOODBYE_TIMEOUT, goodbyes).await;
    said_goodbye.unwrap_or(false)
}

/// Logs in to one Host after the other, and has `start` begin on the target what the
/// connection is for, which counts as time for connecting. Leaves the connections in
/// `path`, also when it fails or is cancelled.
pub(crate) async fn log_in_along<T>(
    jump_hosts: Vec<Hop>,
    target: Hop,
    path: &mut Vec<Connection>,
    limits: Limits,
    asks: Arc<dyn AsksOwner>,
    guest: Option<Guest>,
    start: impl AsyncFnOnce(&Handle<Client>) -> Result<T, EndReason>,
) -> Result<T, (Stop, EndReason)> {
    let connect_timeout = limits.timings.connect_timeout;
    // The sender lives as long as this function, which `without_pauses` relies on.
    let (asking, asked) = watch::channel(false);
    let owner = |stop| Owner {
        stop,
        asks: asks.clone(),
        asking: asking.clone(),
    };
    for (index, hop) in jump_hosts.into_iter().enumerate() {
        let stop = Stop::JumpHost(index);
        let connecting = log_in_to(hop, path, &limits, owner(stop), None);
        let result = without_pauses(connect_timeout, asked.clone(), connecting).await;
        let connection = result.unwrap_or(Err((stop, EndReason::TimedOut)))?;
        path.push(connection);
    }

    let stop = Stop::Target;
    let connecting = async {
        let connection = log_in_to(target, path, &limits, owner(stop), guest).await?;
        // Before anything starts, so that the goodbye is not left out if it never does.
        path.push(connection);
        let target = &path.last().expect("has just been added").handle;
        start(target).await.map_err(|reason| (stop, reason))
    };
    let result = without_pauses(connect_timeout, asked, connecting).await;
    result.unwrap_or(Err((stop, EndReason::TimedOut)))
}

/// Connects to a Host, through the last one in `path` if there is one, and logs in.
async fn log_in_to(
    hop: Hop,
    path: &[Connection],
    limits: &Limits,
    owner: Owner,
    guest: Option<Guest>,
) -> Result<Connection, (Stop, EndReason)> {
    let stop = owner.stop;
    let mut timings = limits.timings;
    // When nothing answers any more, the connection that is broken should end first,
    // and not one that runs through it.
    timings.keepalive_max += path.len();
    let write_timeout = timings.keepalive_interval * (timings.keepalive_max as u32 + 1);
    let (transport, lease) = match path.last() {
        None => {
            let stream = TcpStream::connect((hop.host.as_str(), hop.port)).await;
            let stream = stream.map_err(|error| {
                tracing::warn!(%error, "cannot reach the host");
                (stop, EndReason::Unreachable)
            })?;
            // Every key press is a small packet that should not wait for the next.
            if let Err(error) = stream.set_nodelay(true) {
                tracing::warn!(%error, "cannot turn off the delay of small packets");
            }
            Transport::new(stream, write_timeout, limits.read_ahead)
        }
        Some(jump_host) => {
            let channel = jump_host.handle.channel_open_direct_tcpip(
                hop.host,
                hop.port.into(),
                "127.0.0.1",
                0,
            );
            let channel = channel.await.map_err(|error| {
                tracing::warn!(%error, "the jump host opens no way to the next host");
                let reason = match error {
                    russh::Error::ChannelOpenFailure(ChannelOpenFailure::ConnectFailed) => {
                        EndReason::UnreachableFromJumpHost
                    }
                    russh::Error::ChannelOpenFailure(_) => EndReason::JumpRefused,
                    _ => EndReason::ConnectionLost,
                };
                (jump_host.stop, reason)
            })?;
            Transport::new(channel.into_stream(), write_timeout, limits.read_ahead)
        }
    };
    let config = config(
        timings,
        limits.receive_window,
        limits.key_limits.clone(),
        &hop.known_host_keys,
    );
    let client = Client {
        known_host_keys: hop.known_host_keys,
        owner: owner.clone(),
        connection: transport.connection(),
        guest,
    };
    let shared = transport.connection();
    let handle = client::connect_stream(Arc::new(config), transport, client).await;
    let handle = handle.map_err(|error| match error {
        ClientError::HostKeyRejected => (stop, EndReason::HostKeyRejected),
        ClientError::HostKeyChanged => (stop, EndReason::HostKeyChanged),
        ClientError::HungUp => (stop, EndReason::ConnectionLost),
        ClientError::Ssh(error) => {
            tracing::warn!(%error, "cannot agree on a connection with the host");
            let reason = match error {
                // No SSH server, or one that hung up first.
                russh::Error::Version | russh::Error::Disconnect | russh::Error::IO(_) => {
                    EndReason::Unreachable
                }
                _ => EndReason::NegotiationFailed,
            };
            (stop, reason)
        }
    })?;
    let handle = log_in(handle, hop.login, &owner, shared).await;
    Ok(Connection {
        stop,
        handle: Arc::new(handle.map_err(|reason| (stop, reason))?),
        lease,
    })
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
