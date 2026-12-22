use std::{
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
    net::TcpStream,
    sync::oneshot,
    time::{Sleep, sleep},
};

/// Keeps the connection of a [`Transport`] open.
pub(crate) type Lease = oneshot::Sender<Infallible>;

/// How many bytes to read ahead at most. OpenSSH sends a few hundred while the
/// owner decides about its key.
const READ_AHEAD: usize = 4096;

/// The connection russh runs on. It fails in two cases in which russh, whose
/// task cannot be aborted, would otherwise wait for a silent Host forever:
/// when the [`Lease`] is gone, and when nothing could be written for a while.
/// russh sends no keepalives while it waits for a write.
pub(crate) struct Transport {
    connection: SharedConnection,
    lease: oneshot::Receiver<Infallible>,
    released: bool,
    write_timeout: Duration,
    /// Runs while a write is waiting.
    write_deadline: Option<Pin<Box<Sleep>>>,
}

impl Transport {
    pub(crate) fn new(stream: TcpStream, write_timeout: Duration) -> (Self, Lease) {
        let (lease, receiver) = oneshot::channel();
        let transport = Self {
            connection: SharedConnection(Arc::new(Mutex::new(Connection {
                stream,
                ahead: Vec::new(),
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
    stream: TcpStream,
    /// What has been read, but not by russh yet.
    ahead: Vec<u8>,
}

/// Watches the connection of a [`Transport`] while russh does not read from it.
#[derive(Clone)]
pub(crate) struct SharedConnection(Arc<Mutex<Connection>>);

impl SharedConnection {
    /// Resolves when the Host hangs up. That only shows by reading, so what the
    /// Host sends meanwhile is kept for russh. When that is too much, reading
    /// stops, and the end shows once russh goes on.
    pub(crate) async fn hung_up(&self) {
        poll_fn(|cx| {
            let Connection { stream, ahead } = &mut *self.lock();
            let mut bytes = [0; READ_AHEAD];
            while ahead.len() < READ_AHEAD {
                let mut buffer = ReadBuf::new(&mut bytes[ahead.len()..]);
                let result = ready!(Pin::new(&mut *stream).poll_read(cx, &mut buffer));
                if result.is_err() || buffer.filled().is_empty() {
                    return Poll::Ready(());
                }
                ahead.extend_from_slice(buffer.filled());
            }
            Poll::Pending
        })
        .await;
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
        let count = ahead.len().min(buffer.remaining());
        buffer.put_slice(&ahead[..count]);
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
        let written = Pin::new(&mut self.connection.lock().stream).poll_write(cx, bytes);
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
        net::TcpListener,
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
