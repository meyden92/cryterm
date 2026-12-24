use std::{
    io,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    runtime::Runtime,
    sync::watch,
    task::JoinSet,
};

/// A TCP relay in front of Postgres, a [`TestProvider`](crate::TestProvider) or a
/// [`TestServer`](crate::TestServer) that can fail in its place, so that the
/// container stays up for other tests. It keeps its address until it is dropped, so that no
/// other test gets it.
pub struct Relay {
    pub address: SocketAddr,
    upstream: watch::Sender<Option<SocketAddr>>,
    frozen: watch::Sender<bool>,
    cut: watch::Sender<()>,
    /// Whether to drop the connection instead of the answer to the next change.
    swallows: Arc<AtomicBool>,
    /// Its own, because a test blocks its runtime while it deletes the
    /// database. Postgres waits up to a minute for a connection that is being
    /// opened at that moment, and only the relay can end it. `None` once
    /// dropped.
    runtime: Option<Runtime>,
}

impl Relay {
    pub async fn start(address: SocketAddr, upstream: SocketAddr) -> Self {
        let listener = TcpListener::bind(address).await.expect("a free address");
        let address = listener.local_addr().unwrap();
        let listener = listener.into_std().unwrap();
        let upstream = watch::Sender::new(Some(upstream));
        let upstreams = upstream.subscribe();
        let (frozen, freezing) = watch::channel(false);
        let cut = watch::Sender::new(());
        let cutting = cut.clone();
        let swallows = Arc::new(AtomicBool::new(false));
        let swallowing = swallows.clone();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("a runtime");
        runtime.spawn(async move {
            let listener = TcpListener::from_std(listener).expect("a listener");
            // Owned by this task, so the connections end together with it.
            let mut connections = JoinSet::new();
            while let Ok((client, _)) = listener.accept().await {
                // First, so that cutting after a change of the upstream reaches everything
                // that leads to the old one.
                let mut cut = cutting.subscribe();
                let Some(upstream) = *upstreams.borrow() else {
                    continue;
                };
                let (freezing, swallowing) = (freezing.clone(), swallowing.clone());
                connections.spawn(async move {
                    tokio::select! {
                        () = relay(client, upstream, freezing, &swallowing) => {}
                        _ = cut.changed() => {}
                    }
                });
            }
        });
        Self {
            address,
            upstream,
            frozen,
            cut,
            swallows,
            runtime: Some(runtime),
        }
    }

    /// Keeps all connections open and accepts new ones, but passes nothing on.
    pub fn freeze(&self) {
        self.frozen.send_replace(true);
    }

    /// Passes on again what comes over new connections, but not over the others.
    pub fn thaw(&self) {
        self.frozen.send_replace(false);
    }

    /// Closes all connections, but accepts new ones.
    pub fn cut_connections(&self) {
        self.cut.send_replace(());
    }

    /// Closes the next connection over which something is sent with `POST` or `PUT`,
    /// once the answer to that is there. Nobody gets to see it.
    pub fn swallow_next_answer(&self) {
        self.swallows.store(true, Ordering::Relaxed);
    }

    /// Where new connections lead from now on. With `None` they are closed at once. Those
    /// that are open stay.
    pub fn set_upstream(&self, upstream: Option<SocketAddr>) {
        self.upstream.send_replace(upstream);
    }

    pub(crate) fn has_upstream(&self) -> bool {
        self.upstream.borrow().is_some()
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

async fn relay(
    mut client: TcpStream,
    upstream: SocketAddr,
    mut freezing: watch::Receiver<bool>,
    swallows: &AtomicBool,
) {
    // A server that is just stopping.
    let Ok(mut server) = TcpStream::connect(upstream).await else {
        return;
    };
    let frozen = async { drop(freezing.wait_for(|frozen| *frozen).await) };
    tokio::select! {
        biased;
        () = frozen => {}
        _ = pass_on(&mut client, &mut server, swallows) => return,
    }
    // Holds both connections open.
    std::future::pending::<()>().await;
}

/// Until one side closes the connection, or an answer is swallowed.
async fn pass_on(
    client: &mut TcpStream,
    server: &mut TcpStream,
    swallows: &AtomicBool,
) -> io::Result<()> {
    let (mut from_client, mut to_client) = client.split();
    let (mut from_server, mut to_server) = server.split();
    let (mut request, mut answer) = (vec![0; 64 * 1024], vec![0; 64 * 1024]);
    let mut is_swallowing = false;
    loop {
        tokio::select! {
            length = from_client.read(&mut request) => {
                let request = &request[..length?];
                let is_change = request.starts_with(b"POST ") || request.starts_with(b"PUT ");
                is_swallowing |= is_change && swallows.swap(false, Ordering::Relaxed);
                to_server.write_all(request).await?;
                if request.is_empty() {
                    return Ok(());
                }
            }
            length = from_server.read(&mut answer) => {
                let answer = &answer[..length?];
                if answer.is_empty() || is_swallowing {
                    return Ok(());
                }
                to_client.write_all(answer).await?;
            }
        }
    }
}
