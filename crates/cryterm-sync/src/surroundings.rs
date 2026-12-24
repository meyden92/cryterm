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
pub struct Surroundings {
    /// The Sync Server, or the proxy on the way there.
    peer: Mutex<Option<SocketAddr>>,
    own_address: fn(SocketAddr) -> Option<IpAddr>,
}

impl Surroundings {
    pub fn new() -> Self {
        Self::with(own_address)
    }

    fn with(own_address: fn(SocketAddr) -> Option<IpAddr>) -> Self {
        Self {
            peer: Mutex::new(None),
            own_address,
        }
    }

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
        Some((peer, (self.own_address)(peer)))
    }
}

/// The address of this computer that the peer gets to see. `None` without a network.
/// Sends nothing.
fn own_address(peer: SocketAddr) -> Option<IpAddr> {
    let any: SocketAddr = match peer {
        SocketAddr::V4(_) => ([0; 4], 0).into(),
        SocketAddr::V6(_) => ([0; 16], 0).into(),
    };
    let socket = UdpSocket::bind(any).ok()?;
    socket.connect(peer).ok()?;
    Some(socket.local_addr().ok()?.ip())
}

#[cfg(test)]
mod tests {
    use std::{
        cell::Cell,
        net::{Ipv4Addr, TcpListener},
        thread,
    };

    use tokio::time::{pause, timeout};

    use super::*;

    const DAY: Duration = Duration::from_secs(24 * 60 * 60);
    const PEER: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 443);

    /// Here the time of the runtime goes on by itself, and that of the computer does not.
    #[tokio::test]
    async fn notices_that_the_computer_has_slept() {
        pause();
        let surroundings = Surroundings::new();
        surroundings.set_peer(Some(PEER));
        assert!(timeout(DAY, surroundings.changed()).await.is_err());
        let sleeping = async {
            sleep(Duration::from_secs(1)).await;
            thread::sleep(CHECK_INTERVAL + TOLERANCE + Duration::from_secs(1));
        };
        let noticing = timeout(CHECK_INTERVAL * 2, surroundings.changed());
        assert!(tokio::join!(noticing, sleeping).0.is_ok());
    }

    thread_local! {
        static OWN_ADDRESS: Cell<Option<IpAddr>> = const { Cell::new(None) };
    }

    #[tokio::test]
    async fn notices_another_network() {
        pause();
        let surroundings = Surroundings::with(|_| OWN_ADDRESS.get());
        // Another peer is no other network.
        let connecting = async {
            sleep(DAY / 2).await;
            surroundings.set_peer(Some(PEER));
        };
        let noticing = timeout(DAY, surroundings.changed());
        assert!(tokio::join!(noticing, connecting).0.is_err());
        for address in [Some([192, 0, 2, 1]), Some([192, 0, 2, 2]), None] {
            let moving = async {
                sleep(DAY / 2).await;
                OWN_ADDRESS.set(address.map(IpAddr::from));
            };
            let noticing = timeout(DAY, surroundings.changed());
            assert!(tokio::join!(noticing, moving).0.is_ok(), "{address:?}");
        }
    }

    #[test]
    fn knows_what_the_peer_gets_to_see() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let peer = listener.local_addr().unwrap();
        assert_eq!(own_address(peer), Some(peer.ip()));
    }
}
