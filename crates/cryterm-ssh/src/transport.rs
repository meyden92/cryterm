use std::{
    collections::VecDeque,
    convert::Infallible,
    future::poll_fn,
    io::{Error, ErrorKind, Result},
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard},
    task::{Context, Poll, ready},
    time::Duration,
};

use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    sync::oneshot,
    time::{Sleep, sleep},
};

/// Keeps the connection of a [`Transport`] open.
pub(crate) type Lease = oneshot::Sender<Infallible>;

/// How many bytes to read ahead at most. OpenSSH sends a few hundred while the
/// owner decides about its key.
const READ_AHEAD: usize = 4096;

/// What a connection can run on: TCP, or a channel through a Jump Host.
pub(crate) trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

/// How many bytes to read ahead at most while a write waits. Has to be more than a Host
/// may send before it hears from this side, which are the receive windows of its
/// channels and what the packets add to them.
const READ_AHEAD_OF_WRITE: usize = 1024 * 1024;

/// The connection russh runs on. It fails in two cases in which russh, whose
/// task cannot be aborted, would otherwise wait for a silent Host forever:
/// when the [`Lease`] is gone, and when nothing could be written for a while.
/// russh sends no keepalives while it waits for a write.
///
/// russh does not read either while it waits for a write. Through a Jump Host that
/// would be forever: the connection to it cannot go on with the write until what it has
/// received is read. So this reads ahead meanwhile.
pub(crate) struct Transport {
    connection: SharedConnection,
    lease: oneshot::Receiver<Infallible>,
    released: bool,
    write_timeout: Duration,
    /// Runs while a write is waiting.
    write_deadline: Option<Pin<Box<Sleep>>>,
}

impl Transport {
    pub(crate) fn new(stream: impl Stream + 'static, write_timeout: Duration) -> (Self, Lease) {
        let (lease, receiver) = oneshot::channel();
        let transport = Self {
            connection: SharedConnection(Arc::new(Mutex::new(Connection {
                stream: Box::new(stream),
                ahead: VecDeque::new(),
            }))),
            lease: receiver,
            released: false,
            write_timeout,
            write_deadline: None,
        };
        (transport, lease)
    }

    pub(crate) fn connection(&self) -> SharedConnection {
        self.connection.clone()
    }

    fn check_lease(&mut self, cx: &mut Context<'_>) -> Result<()> {
        self.released = self.released || Pin::new(&mut self.lease).poll(cx).is_ready();
        if self.released {
            return Err(Error::new(ErrorKind::ConnectionAborted, "session is over"));
        }
        Ok(())
    }
}

struct Connection {
    stream: Box<dyn Stream>,
    /// What has been read, but not by russh yet.
    ahead: VecDeque<u8>,
}

impl Connection {
    /// Reads until `limit` bytes wait for russh. Is ready when the Host has hung up.
    fn poll_read_ahead(&mut self, cx: &mut Context<'_>, limit: usize) -> Poll<()> {
        let mut bytes = [0; READ_AHEAD];
        while self.ahead.len() < limit {
            let room = bytes.len().min(limit - self.ahead.len());
            let mut buffer = ReadBuf::new(&mut bytes[..room]);
            let result = ready!(Pin::new(&mut self.stream).poll_read(cx, &mut buffer));
            if result.is_err() || buffer.filled().is_empty() {
                return Poll::Ready(());
            }
            self.ahead.extend(buffer.filled());
        }
        Poll::Pending
    }
}

/// Watches the connection of a [`Transport`] while russh does not read from it.
#[derive(Clone)]
pub(crate) struct SharedConnection(Arc<Mutex<Connection>>);

impl SharedConnection {
    /// Resolves when the Host hangs up. That only shows by reading, so what the
    /// Host sends meanwhile is kept for russh. When that is too much, reading
    /// stops, and the end shows once russh goes on.
    pub(crate) async fn hung_up(&self) {
        poll_fn(|cx| self.lock().poll_read_ahead(cx, READ_AHEAD)).await;
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.0.lock().expect("nothing panics with the lock")
    }
}

impl AsyncRead for Transport {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<Result<()>> {
        self.check_lease(cx)?;
        let Connection { stream, ahead } = &mut *self.connection.lock();
        if ahead.is_empty() {
            return Pin::new(stream).poll_read(cx, buffer);
        }
        let (bytes, _) = ahead.as_slices();
        let count = bytes.len().min(buffer.remaining());
        buffer.put_slice(&bytes[..count]);
        ahead.drain(..count);
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Transport {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<Result<usize>> {
        self.check_lease(cx)?;
        let mut connection = self.connection.lock();
        let written = Pin::new(&mut connection.stream).poll_write(cx, bytes);
        if written.is_pending() {
            // When the Host has hung up, the write fails as well.
            let _ = connection.poll_read_ahead(cx, READ_AHEAD_OF_WRITE);
        }
        drop(connection);
        if let Poll::Ready(result) = written {
            self.write_deadline = None;
            return Poll::Ready(result);
        }
        let timeout = self.write_timeout;
        let deadline = self
            .write_deadline
            .get_or_insert_with(|| Box::pin(sleep(timeout)));
        ready!(deadline.as_mut().poll(cx));
        Poll::Ready(Err(ErrorKind::TimedOut.into()))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        Pin::new(&mut self.connection.lock().stream).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        Pin::new(&mut self.connection.lock().stream).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
        time::timeout,
    };

    use super::*;

    /// No Host that a test can run sends that much before the login.
    #[tokio::test]
    async fn reads_ahead_a_little_and_loses_nothing() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let stream = TcpStream::connect(address).await.unwrap();
        let (mut host, _) = listener.accept().await.unwrap();
        let (mut transport, _lease) = Transport::new(stream, Duration::from_secs(20));
        let connection = transport.connection();

        let sent: Vec<u8> = (0..READ_AHEAD * 4)
            .map(|index| (index % 251) as u8)
            .collect();
        host.write_all(&sent).await.unwrap();
        host.shutdown().await.unwrap();
        let hung_up = timeout(Duration::from_millis(200), connection.hung_up()).await;
        assert!(hung_up.is_err(), "has read everything");

        let mut received = Vec::new();
        transport.read_to_end(&mut received).await.unwrap();
        assert!(received == sent);
    }
}
