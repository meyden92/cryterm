use std::{
    convert::Infallible,
    io::{Error, ErrorKind, Result},
    pin::Pin,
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

/// The connection russh runs on. It fails in two cases in which russh, whose
/// task cannot be aborted, would otherwise wait for a silent Host forever:
/// when the [`Lease`] is gone, and when nothing could be written for a while.
/// russh sends no keepalives while it waits for a write.
pub(crate) struct Transport {
    stream: TcpStream,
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
            stream,
            lease: receiver,
            released: false,
            write_timeout,
            write_deadline: None,
        };
        (transport, lease)
    }

    fn check_lease(&mut self, cx: &mut Context<'_>) -> Result<()> {
        self.released = self.released || Pin::new(&mut self.lease).poll(cx).is_ready();
        if self.released {
            return Err(Error::new(ErrorKind::ConnectionAborted, "session is over"));
        }
        Ok(())
    }
}

impl AsyncRead for Transport {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<Result<()>> {
        self.check_lease(cx)?;
        Pin::new(&mut self.stream).poll_read(cx, buffer)
    }
}

impl AsyncWrite for Transport {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<Result<usize>> {
        self.check_lease(cx)?;
        if let Poll::Ready(result) = Pin::new(&mut self.stream).poll_write(cx, bytes) {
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

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}
