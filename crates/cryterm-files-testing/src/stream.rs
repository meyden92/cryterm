use std::{
    io::{Error, ErrorKind, Result},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::Shared;

/// The server's end of a connection, which breaks or falls silent when the test wants it.
pub(crate) struct Fragile<S> {
    stream: S,
    shared: Arc<Shared>,
    broken: Pin<Box<dyn Future<Output = ()> + Send>>,
    is_broken: bool,
}

impl<S> Fragile<S> {
    pub(crate) fn new(stream: S, shared: &Arc<Shared>) -> Self {
        let mut hang_ups = shared.hang_ups.subscribe();
        Self {
            stream,
            shared: Arc::clone(shared),
            broken: Box::pin(async move {
                let _ = hang_ups.changed().await;
            }),
            is_broken: false,
        }
    }

    /// Is pending while it is silent, without anyone who would wake it.
    fn poll_usable(&mut self, cx: &mut Context<'_>) -> Poll<bool> {
        self.is_broken = self.is_broken || self.broken.as_mut().poll(cx).is_ready();
        if !self.is_broken && self.shared.behavior().is_silent {
            return Poll::Pending;
        }
        Poll::Ready(!self.is_broken)
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Fragile<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<Result<()>> {
        match self.poll_usable(cx) {
            Poll::Ready(true) => Pin::new(&mut self.stream).poll_read(cx, buffer),
            Poll::Ready(false) => Poll::Ready(Ok(())),
            Poll::Pending => Poll::Pending,
        }
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Fragile<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<Result<usize>> {
        match self.poll_usable(cx) {
            Poll::Ready(true) => Pin::new(&mut self.stream).poll_write(cx, bytes),
            Poll::Ready(false) => Poll::Ready(Err(Error::from(ErrorKind::BrokenPipe))),
            Poll::Pending => Poll::Pending,
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}
