use std::net::SocketAddr;

use tokio::{
    io::copy_bidirectional,
    net::{TcpListener, TcpStream},
    runtime::Runtime,
    sync::watch,
    task::{JoinHandle, JoinSet},
};

/// A TCP relay in front of Postgres, a [`TestProvider`](crate::TestProvider) or a
/// [`TestServer`](crate::TestServer) that can fail in its place, so that the container stays up for other tests.
pub struct Relay {
    pub address: SocketAddr,
    frozen: watch::Sender<bool>,
    task: JoinHandle<()>,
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
        let (frozen, freezing) = watch::channel(false);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("a runtime");
        let task = runtime.spawn(async move {
            let listener = TcpListener::from_std(listener).expect("a listener");
            // Owned by this task, so the connections end together with it.
            let mut connections = JoinSet::new();
            while let Ok((client, _)) = listener.accept().await {
                connections.spawn(relay(client, upstream, freezing.clone()));
            }
        });
        Self {
            address,
            frozen,
            task,
            runtime: Some(runtime),
        }
    }

    /// Keeps all connections open and accepts new ones, but passes nothing on.
    pub fn freeze(&self) {
        self.frozen.send_replace(true);
    }

    /// Closes all connections and the port.
    pub async fn stop(mut self) {
        self.task.abort();
        let _ = (&mut self.task).await;
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

async fn relay(mut client: TcpStream, upstream: SocketAddr, mut freezing: watch::Receiver<bool>) {
    let mut server = TcpStream::connect(upstream)
        .await
        .expect("the service behind the relay accepts connections");
    let frozen = async { drop(freezing.wait_for(|frozen| *frozen).await) };
    tokio::select! {
        biased;
        () = frozen => {}
        _ = copy_bidirectional(&mut client, &mut server) => return,
    }
    // Holds both connections open.
    std::future::pending::<()>().await;
}
