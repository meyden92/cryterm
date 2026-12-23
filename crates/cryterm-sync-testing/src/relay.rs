use std::net::SocketAddr;

use tokio::{
    io::copy_bidirectional,
    net::{TcpListener, TcpStream},
    sync::watch,
    task::{JoinHandle, JoinSet},
};

/// A TCP relay in front of Postgres that can fail in its place, so that the
/// container stays up for other tests.
pub struct Relay {
    pub address: SocketAddr,
    frozen: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl Relay {
    pub async fn start(address: SocketAddr, upstream: SocketAddr) -> Self {
        let listener = TcpListener::bind(address).await.expect("a free address");
        let address = listener.local_addr().unwrap();
        let (frozen, freezing) = watch::channel(false);
        let task = tokio::spawn(async move {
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
        }
    }

    /// Keeps all connections open and accepts new ones, but passes nothing on.
    pub fn freeze(&self) {
        self.frozen.send_replace(true);
    }

    /// Closes all connections and the port.
    pub async fn stop(self) {
        self.task.abort();
        let _ = self.task.await;
    }
}

async fn relay(mut client: TcpStream, upstream: SocketAddr, mut freezing: watch::Receiver<bool>) {
    let mut server = TcpStream::connect(upstream)
        .await
        .expect("Postgres accepts connections");
    let frozen = async { drop(freezing.wait_for(|frozen| *frozen).await) };
    tokio::select! {
        biased;
        () = frozen => {}
        _ = copy_bidirectional(&mut client, &mut server) => return,
    }
    // Holds both connections open.
    std::future::pending::<()>().await;
}
