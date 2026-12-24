use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket},
    time::{Duration, SystemTime},
};

use tokio::time::sleep;

const CHECK_INTERVAL: Duration = Duration::from_secs(5);

/// How much longer than planned a pause may last. The timers of the runtime stand
/// still while the computer sleeps, the clock goes on.
const TOLERANCE: Duration = Duration::from_secs(10);

/// Somewhere in the internet, from ranges that are only for documentation.
const FAR_AWAY: [IpAddr; 2] = [
    IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)),
    IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1)),
];

/// Notices what leaves an open connection dead without telling it, and what makes a
/// new one worth a try.
pub struct Surroundings {
    own_address: fn(IpAddr) -> Option<IpAddr>,
}

impl Surroundings {
    pub fn new() -> Self {
        Self { own_address }
    }

    /// Waits until the computer has slept or is in another network.
    pub async fn changed(&self) {
        let network = FAR_AWAY.map(self.own_address);
        loop {
            let before = SystemTime::now();
            sleep(CHECK_INTERVAL).await;
            let passed = before.elapsed();
            let has_slept = passed.is_ok_and(|passed| passed > CHECK_INTERVAL + TOLERANCE);
            if has_slept || FAR_AWAY.map(self.own_address) != network {
                return;
            }
        }
    }
}

/// The address of this computer that the other one gets to see. `None` without a
/// network. Sends nothing.
fn own_address(other: IpAddr) -> Option<IpAddr> {
    let any: IpAddr = match other {
        IpAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        IpAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    };
    let socket = UdpSocket::bind(SocketAddr::new(any, 0)).ok()?;
    socket.connect(SocketAddr::new(other, 443)).ok()?;
    Some(socket.local_addr().ok()?.ip())
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, thread};

    use tokio::time::{pause, timeout};

    use super::*;

    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    /// Here the time of the runtime goes on by itself, and that of the computer does not.
    #[tokio::test]
    async fn notices_that_the_computer_has_slept() {
        pause();
        let surroundings = Surroundings::new();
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
        let surroundings = Surroundings {
            own_address: |_| OWN_ADDRESS.get(),
        };
        assert!(timeout(DAY, surroundings.changed()).await.is_err());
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
    fn knows_what_others_get_to_see() {
        let this = IpAddr::V4(Ipv4Addr::LOCALHOST);
        assert_eq!(own_address(this), Some(this));
    }
}
