//! A port on this device.

use std::{
    future::poll_fn,
    io::{self, ErrorKind},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    task::Poll,
    time::Duration,
};

use tokio::{
    net::{TcpListener, TcpSocket, TcpStream},
    time::timeout,
};

use super::{Endpoint, ForwardEnd};

/// How long another program on this device may take to answer. Only Windows needs that
/// long to tell that nobody listens.
const PROBE_TIMEOUT: Duration = Duration::from_millis(500);

/// How many programs may wait until they are accepted.
const BACKLOG: u32 = 128;

/// A port that belongs to CryTerm, but that still turns away everyone. On Linux others
/// may open it as well until CryTerm listens, which then fails.
pub(super) struct ReservedPort(Vec<TcpSocket>);

impl ReservedPort {
    pub(super) async fn new(bind: &Endpoint) -> Result<Self, ForwardEnd> {
        let address = |ip| SocketAddr::new(ip, bind.port);
        if !bind.address.eq_ignore_ascii_case("localhost") {
            let ip = bind.address.parse();
            let ip = ip.map_err(|_| ForwardEnd::AddressNotAvailable)?;
            return Ok(Self(vec![reserve(address(ip)).await?]));
        }
        let mut sockets = vec![reserve(address(Ipv4Addr::LOCALHOST.into())).await?];
        match reserve(address(Ipv6Addr::LOCALHOST.into())).await {
            Ok(socket) => sockets.push(socket),
            // Not every device has IPv6.
            Err(ForwardEnd::AddressNotAvailable) => {}
            Err(end) => return Err(end),
        }
        Ok(Self(sockets))
    }

    pub(super) fn listen(self) -> Result<LocalPort, ForwardEnd> {
        let listeners = self.0.into_iter().map(|socket| socket.listen(BACKLOG));
        let listeners = listeners.collect::<io::Result<_>>();
        listeners.map(LocalPort).map_err(cannot_open)
    }
}

/// A port that programs can connect to.
pub(super) struct LocalPort(Vec<TcpListener>);

impl LocalPort {
    pub(super) async fn accept(&self) -> io::Result<TcpStream> {
        poll_fn(|cx| {
            let mut listeners = self.0.iter();
            let accepted = listeners.find_map(|listener| match listener.poll_accept(cx) {
                Poll::Ready(accepted) => Some(accepted),
                Poll::Pending => None,
            });
            accepted.map_or(Poll::Pending, Poll::Ready)
        })
        .await
        .map(|(stream, _)| stream)
    }
}

async fn reserve(address: SocketAddr) -> Result<TcpSocket, ForwardEnd> {
    // Any port, to know that the address is one of this device before connecting to it.
    drop(bind(SocketAddr::new(address.ip(), 0)).map_err(cannot_open)?);
    if is_in_use(address).await {
        return Err(ForwardEnd::PortInUse);
    }
    bind(address).map_err(cannot_open)
}

fn bind(address: SocketAddr) -> io::Result<TcpSocket> {
    let socket = match address {
        SocketAddr::V4(_) => TcpSocket::new_v4(),
        SocketAddr::V6(_) => TcpSocket::new_v6(),
    }?;
    // Otherwise the port stays taken for minutes after the last connection. On Windows
    // it is free at once, and this would let two programs share it.
    if cfg!(not(windows)) {
        socket.set_reuseaddr(true)?;
    }
    socket.bind(address)?;
    Ok(socket)
}

/// Whether a program answers there. macOS and Windows would let CryTerm open the port of
/// one that listens on all addresses, and take its connections away.
async fn is_in_use(address: SocketAddr) -> bool {
    let own: &[IpAddr] = match address.ip() {
        IpAddr::V4(Ipv4Addr::UNSPECIFIED) => &[IpAddr::V4(Ipv4Addr::LOCALHOST)],
        // Stands for all addresses of both kinds.
        IpAddr::V6(Ipv6Addr::UNSPECIFIED) => &[
            IpAddr::V6(Ipv6Addr::LOCALHOST),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
        ],
        ip => &[ip],
    };
    for ip in own {
        let stream = TcpStream::connect((*ip, address.port()));
        if let Ok(Ok(stream)) = timeout(PROBE_TIMEOUT, stream).await {
            // Without a listener, a connection can by chance start from the very port
            // that it leads to, and then reaches itself.
            let is_itself = stream.local_addr().ok() == stream.peer_addr().ok();
            if !is_itself {
                return true;
            }
        }
    }
    false
}

fn cannot_open(error: io::Error) -> ForwardEnd {
    tracing::warn!(%error, "cannot open the port on this device");
    match error.kind() {
        ErrorKind::AddrInUse => ForwardEnd::PortInUse,
        ErrorKind::PermissionDenied => ForwardEnd::PortNotAllowed,
        _ => ForwardEnd::AddressNotAvailable,
    }
}
