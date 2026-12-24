use std::{
    net::{IpAddr, SocketAddr, UdpSocket},
    sync::Mutex,
    time::{Duration, SystemTime},
};

use tokio::time::sleep;

const CHECK_INTERVAL: Duration = Duration::from_secs(5);

/// How much longer than planned a pause may last. The timers of the runtime stand
/// still while the computer sleeps, the clock goes on.
const TOLERANCE: Duration = Duration::from_secs(10);

/// Notices what leaves an open connection dead without telling it.
#[derive(Default)]
pub struct Surroundings {
    /// The Sync Server, or the proxy on the way there.
    peer: Mutex<Option<SocketAddr>>,
}

impl Surroundings {
    pub fn set_peer(&self, peer: Option<SocketAddr>) {
        *self.peer.lock().expect("nothing panics with the lock") = peer;
    }

    /// Waits until the computer has slept or reaches the Sync Server through
    /// another network.
    pub async fn changed(&self) {
        let mut route = self.route();
        loop {
            let before = SystemTime::now();
            sleep(CHECK_INTERVAL).await;
            let passed = before.elapsed();
            if passed.is_ok_and(|passed| passed > CHECK_INTERVAL + TOLERANCE) {
                return;
            }
            let now = self.route();
            let has_same_peer = now.map(|(peer, _)| peer) == route.map(|(peer, _)| peer);
            if has_same_peer && now != route {
                return;
            }
            route = now;
        }
    }

    /// The peer, and the address of this computer that it gets to see.
    fn route(&self) -> Option<(SocketAddr, Option<IpAddr>)> {
        let peer = (*self.peer.lock().expect("nothing panics with the lock"))?;
        Some((peer, own_address(peer)))
    }
}

/// `None` without a network. Sends nothing.
fn own_address(peer: SocketAddr) -> Option<IpAddr> {
    let any: SocketAddr = match peer {
        SocketAddr::V4(_) => ([0; 4], 0).into(),
        SocketAddr::V6(_) => ([0; 16], 0).into(),
    };
    let socket = UdpSocket::bind(any).ok()?;
    socket.connect(peer).ok()?;
    Some(socket.local_addr().ok()?.ip())
}
