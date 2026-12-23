//! The event connections. All tests need the Postgres from `compose.yaml`;
//! `just test-e2e` runs them.

use std::time::{Duration, Instant};

use cryterm_sync_protocol::{DeviceId, DeviceState, Event, KEEP_ALIVE, StateId};
use cryterm_sync_testing::{TestCredentials, TestServer};
use tokio::time::timeout;

struct Connection(reqwest::Response);

impl Connection {
    async fn open(server: &TestServer, device: &TestCredentials) -> Self {
        let url = format!("{}/events", server.url());
        let response = device.client().get(url).send().await.unwrap();
        assert_eq!(response.status(), 200);
        Self(response)
    }

    /// What the Sync Server sends next, `None` once it has ended the connection.
    async fn next(&mut self) -> Option<String> {
        let chunk = timeout(KEEP_ALIVE + Duration::from_secs(2), self.0.chunk())
            .await
            .expect("a sign of life")
            .expect("a proper end");
        chunk.map(|chunk| String::from_utf8(chunk.to_vec()).unwrap())
    }
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn events_reach_all_devices_of_the_user_and_no_others() {
    let server = TestServer::start().await;
    let (alice, bob) = (server.user().await, server.user().await);
    let laptop = alice.device(DeviceState::Approved).await;
    let desktop = alice.device(DeviceState::Approved).await;
    let foreign = bob.device(DeviceState::Approved).await;
    let mut laptop = Connection::open(&server, &laptop).await;
    let mut desktop = Connection::open(&server, &desktop).await;
    let mut foreign = Connection::open(&server, &foreign).await;

    let events = server.sync_server().events();
    let state = StateId([0xab; 16]);
    events.publish(alice.id, Event::Vault { state });
    events.publish(bob.id, Event::Devices);
    let device = DeviceId([0xcd; 16]);
    events.publish(alice.id, Event::Approval { device });

    for connection in [&mut laptop, &mut desktop] {
        assert_eq!(
            connection.next().await.unwrap(),
            format!("data: {{\"vault\":{{\"state\":\"{state}\"}}}}\n\n")
        );
        assert_eq!(
            connection.next().await.unwrap(),
            format!("data: {{\"approval\":{{\"device\":\"{device}\"}}}}\n\n")
        );
    }
    assert_eq!(foreign.next().await.unwrap(), "data: \"devices\"\n\n");
    // The next is a sign of life, so nothing of Alice's was sent to Bob.
    assert_eq!(foreign.next().await.unwrap(), ":\n\n");
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn gives_signs_of_life_that_no_proxy_holds_back() {
    let server = TestServer::start().await;
    let device = server.user().await.device(DeviceState::Approved).await;
    let mut connection = Connection::open(&server, &device).await;
    let headers = connection.0.headers();
    assert_eq!(headers["content-type"], "text/event-stream");
    assert_eq!(headers["x-accel-buffering"], "no");

    let connected = Instant::now();
    assert_eq!(connection.next().await.unwrap(), ":\n\n");
    let elapsed = connected.elapsed();
    assert!(elapsed > KEEP_ALIVE - Duration::from_secs(1), "{elapsed:?}");
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn ends_the_connections_of_removed_devices_and_blocked_users() {
    let server = TestServer::start().await;
    let (alice, bob) = (server.user().await, server.user().await);
    let laptop = alice.device(DeviceState::Approved).await;
    let desktop = alice.device(DeviceState::Approved).await;
    let foreign = bob.device(DeviceState::Approved).await;
    let removed = laptop.id;
    let mut laptop = Connection::open(&server, &laptop).await;
    let mut desktop = Connection::open(&server, &desktop).await;
    let mut foreign = Connection::open(&server, &foreign).await;
    let events = server.sync_server().events();

    events.disconnect_device(removed);
    assert_eq!(laptop.next().await, None);
    events.publish(alice.id, Event::Devices);
    assert_eq!(desktop.next().await.unwrap(), "data: \"devices\"\n\n");

    events.disconnect_user(alice.id);
    assert_eq!(desktop.next().await, None);
    events.publish(bob.id, Event::Devices);
    assert_eq!(foreign.next().await.unwrap(), "data: \"devices\"\n\n");
}
