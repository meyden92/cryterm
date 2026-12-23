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
/// channels, also those to the agent, and what the packets add to them.
const READ_AHEAD_OF_WRITE: usize = 4 * 1024 * 1024;

/// The connection russh runs on. It fails in two cases in which russh, whose
/// task cannot be aborted, would otherwise wait for a silent Host forever:
/// when the [`Lease`] is gone, and when nothing could be written for a while.
/// russh sends no keepalives while it waits for a write.
///
/// russh does not read either while it waits for a write. Through a Jump Host that
/// would be forever: the connection to it cannot go on with the write until what it has
/// received is read. So this reads ahead meanwhile. The same goes for hanging up, which is
/// a write as well.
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
                has_ended: false,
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

    /// Writes, or whatever else waits for the Host, but not forever. Is `None` once it
    /// shows that the Host has hung up: nobody gets it any more, and what the Host has sent
    /// before still has to be read. From then on the stream gets no further write, because a
    /// channel would go on with the one that was given up.
    fn poll_waiting<T>(
        &mut self,
        cx: &mut Context<'_>,
        write: impl FnOnce(Pin<&mut dyn Stream>, &mut Context<'_>) -> Poll<Result<T>>,
    ) -> Poll<Result<Option<T>>> {
        self.check_lease(cx)?;
        let mut connection = self.connection.lock();
        if connection.has_ended {
            return Poll::Ready(Ok(None));
        }
        let written = match write(Pin::new(&mut *connection.stream), cx) {
            Poll::Ready(result) => Poll::Ready(result.map(Some)),
            Poll::Pending => {
                let hung_up = connection.poll_read_ahead(cx, READ_AHEAD_OF_WRITE);
                hung_up.map(|()| Ok(None))
            }
        };
        drop(connection);
        if written.is_ready() {
            self.write_deadline = None;
            return written;
        }
        let timeout = self.write_timeout;
        let deadline = self
            .write_deadline
            .get_or_insert_with(|| Box::pin(sleep(timeout)));
        ready!(deadline.as_mut().poll(cx));
        Poll::Ready(Err(ErrorKind::TimedOut.into()))
    }
}

struct Connection {
    stream: Box<dyn Stream>,
    /// What has been read, but not by russh yet.
    ahead: VecDeque<u8>,
    /// Whether the Host has hung up behind that.
    has_ended: bool,
}

impl Connection {
    /// Reads until `limit` bytes wait for russh. Is ready when the Host has hung up.
    fn poll_read_ahead(&mut self, cx: &mut Context<'_>, limit: usize) -> Poll<()> {
        let mut bytes = [0; READ_AHEAD];
        while !self.has_ended && self.ahead.len() < limit {
            let room = bytes.len().min(limit - self.ahead.len());
            let mut buffer = ReadBuf::new(&mut bytes[..room]);
            let result = ready!(Pin::new(&mut self.stream).poll_read(cx, &mut buffer));
            self.has_ended = result.is_err() || buffer.filled().is_empty();
            self.ahead.extend(buffer.filled());
        }
        match self.has_ended {
            true => Poll::Ready(()),
            false => Poll::Pending,
        }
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
        let Connection {
            stream,
            ahead,
            has_ended,
        } = &mut *self.connection.lock();
        if ahead.is_empty() && !*has_ended {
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
        let written = self.poll_waiting(cx, |stream, cx| stream.poll_write(cx, bytes));
        written.map_ok(|written| written.unwrap_or(bytes.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        Pin::new(&mut self.connection.lock().stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        let hung_up = self.poll_waiting(cx, |stream, cx| stream.poll_shutdown(cx));
        hung_up.map_ok(|_| ())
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

    /// The way through a Jump Host that has no room for what is written first.
    struct Full {
        /// How long that is. Like a channel, it goes on with that when it gets the next.
        waiting: Option<usize>,
        /// What the Host has sent before it hung up, or `None` if it is still there.
        sent: Option<&'static [u8]>,
    }

    impl AsyncRead for Full {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buffer: &mut ReadBuf<'_>,
        ) -> Poll<Result<()>> {
            let Some(sent) = &mut self.sent else {
                return Poll::Pending;
            };
            buffer.put_slice(std::mem::take(sent));
            Poll::Ready(Ok(()))
        }
    }

    impl AsyncWrite for Full {
        fn poll_write(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            bytes: &[u8],
        ) -> Poll<Result<usize>> {
            match self.waiting.take() {
                Some(written) => Poll::Ready(Ok(written)),
                None => {
                    self.waiting = Some(bytes.len());
                    Poll::Pending
                }
            }
        }

        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<()>> {
            Poll::Pending
        }
    }

    #[tokio::test]
    async fn does_not_wait_for_a_host_that_has_hung_up() {
        let full = Full {
            waiting: None,
            sent: Some(b"exit status"),
        };
        let (mut transport, _lease) = Transport::new(full, Duration::from_secs(20));
        for input in [&b"a long input"[..], b"short"] {
            let written = timeout(Duration::from_secs(1), transport.write_all(input)).await;
            written.expect("the write does not wait").unwrap();
        }
        let hung_up = timeout(Duration::from_secs(1), transport.shutdown()).await;
        hung_up.expect("nor does hanging up").unwrap();
        let mut received = Vec::new();
        transport.read_to_end(&mut received).await.unwrap();
        assert_eq!(received, b"exit status");
    }

    #[tokio::test]
    async fn hangs_up_at_the_latest_when_the_lease_is_gone() {
        let full = Full {
            waiting: None,
            sent: None,
        };
        let (mut transport, lease) = Transport::new(full, Duration::from_secs(20));
        let hanging_up = tokio::spawn(async move { transport.shutdown().await });
        tokio::task::yield_now().await;
        assert!(!hanging_up.is_finished());
        drop(lease);
        let hung_up = timeout(Duration::from_secs(1), hanging_up).await;
        let error = hung_up.expect("it does not wait").unwrap().unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ConnectionAborted);
    }
}
