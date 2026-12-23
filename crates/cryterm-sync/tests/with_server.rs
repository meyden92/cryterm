//! The app against a real Sync Server and a Sign-in Service. All tests need the
//! Postgres from `compose.yaml`; `just test-e2e` runs them.

use std::{
    io::{self, Write},
    sync::{Arc, Mutex},
};

use cryterm_sync::{Connection, Method, SignIn, SignInFor, SyncError, Unreachable, probe};
use cryterm_sync_protocol::{
    DeviceId, DeviceState, DeviceToken, ErrorCode, Event, OwnDevice, PublicKey, ServerAddress,
    SignedIn, UnlockSecret,
};
use cryterm_sync_testing::{Misbehavior, TestCredentials, TestProvider, TestServer, browse};
use tracing_subscriber::{filter::filter_fn, layer::SubscriberExt, util::SubscriberInitExt};

const ID: DeviceId = DeviceId([1; 16]);
const UNLOCK_SECRET: [u8; 32] = [3; 32];

fn address(server: &TestServer) -> ServerAddress {
    ServerAddress::parse(&server.url()).unwrap()
}

async fn alice() -> (TestProvider, TestServer) {
    let provider = TestProvider::start().await;
    provider.sign_in_as("alice");
    let server = TestServer::start_with(&provider).await;
    (provider, server)
}

fn new_device() -> SignInFor {
    SignInFor::NewDevice {
        id: ID,
        public_key: PublicKey([2; 32]),
        unlock_secret: UnlockSecret::new(UNLOCK_SECRET),
    }
}

async fn sign_in(server: &TestServer, device: SignInFor) -> Result<SignedIn, SyncError> {
    let sign_in = SignIn::start(address(server), device).await.unwrap();
    let browser_url = sign_in.browser_url().to_owned();
    let (signed_in, _) = tokio::join!(sign_in.finish(), browse(&browser_url));
    signed_in
}

fn connect(server: &TestServer, device: &TestCredentials) -> Connection {
    Connection::new(address(server), device.token.clone()).unwrap()
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn a_new_device_signs_in_and_later_gets_its_unlock_secret_back() {
    let (provider, server) = alice().await;
    assert_eq!(probe(&address(&server)).await, Ok(()));

    let signed_in = sign_in(&server, new_device()).await.unwrap();
    let SignedIn::Waiting { token, vault: None } = signed_in else {
        panic!("not waiting: {signed_in:?}");
    };
    let connection = Connection::new(address(&server), token).unwrap();
    let own: OwnDevice = connection
        .send(Method::GET, "/device", None::<&()>)
        .await
        .unwrap();
    assert_eq!(own.state, DeviceState::Waiting);
    assert_eq!(
        connection.events().await.err(),
        Some(SyncError::Refused(ErrorCode::NotApproved))
    );

    let signed_in = sign_in(&server, SignInFor::Unlocking { id: ID }).await;
    let Ok(SignedIn::Unlock { unlock_secret }) = signed_in else {
        panic!("no unlock secret: {signed_in:?}");
    };
    assert_eq!(*unlock_secret.expose(), UNLOCK_SECRET);

    provider.sign_in_as("bob");
    let signed_in = sign_in(&server, SignInFor::Unlocking { id: ID }).await;
    assert_eq!(
        signed_in.unwrap_err(),
        SyncError::Refused(ErrorCode::WrongUser)
    );
    provider.block("bob");
    let signed_in = sign_in(&server, SignInFor::Unlocking { id: ID }).await;
    assert_eq!(signed_in.unwrap_err(), SyncError::Cancelled);
    provider.sign_in_as("alice");
    provider.misbehave(Misbehavior::ClockAhead);
    let signed_in = sign_in(&server, SignInFor::Unlocking { id: ID }).await;
    assert_eq!(
        signed_in.unwrap_err(),
        SyncError::Refused(ErrorCode::WrongClock)
    );
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn events_arrive_until_the_device_loses_its_access() {
    let server = TestServer::start().await;
    let user = server.user().await;
    let device = user.device(DeviceState::Approved).await;
    let mut events = connect(&server, &device).events().await.unwrap();
    for event in [Event::Devices, Event::Approval { device: ID }] {
        server
            .sync_server()
            .events()
            .publish(user.id, event.clone());
        assert_eq!(events.next().await, Ok(event));
    }
    server.sync_server().events().disconnect_device(device.id);
    assert_eq!(
        events.next().await,
        Err(SyncError::Unreachable(Unreachable::NoConnection))
    );
}

/// Everything that is logged.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, text: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().write(text)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn neither_the_log_nor_errors_name_addresses_or_secrets() {
    let log = Log::default();
    let writer = log.clone();
    let this_crate = filter_fn(|metadata| {
        metadata
            .module_path()
            .is_some_and(|path| path.split("::").next() == Some("cryterm_sync"))
    });
    let _guard = tracing_subscriber::registry()
        .with(this_crate)
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(move || writer.clone()),
        )
        .set_default();

    let (_provider, server) = alice().await;
    let sign_in = SignIn::start(address(&server), new_device()).await.unwrap();
    let browser_url = sign_in.browser_url().to_owned();
    let (signed_in, returned) = tokio::join!(sign_in.finish(), browse(&browser_url));
    let Ok(SignedIn::Waiting { token, .. }) = signed_in else {
        panic!("not waiting: {signed_in:?}");
    };
    let secret = token.encode().as_str().to_owned();
    let port = server.url().rsplit(':').next().unwrap().to_owned();
    drop(server);
    let error = Connection::new(
        ServerAddress::parse(&format!("http://127.0.0.1:{port}")).unwrap(),
        DeviceToken::new(*token.expose()),
    )
    .unwrap()
    .send::<_, OwnDevice>(Method::GET, "/device", None::<&()>)
    .await
    .unwrap_err();

    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(
        log.contains(" cryterm_sync::http: the sync server cannot"),
        "{log}"
    );
    let code = returned
        .split(['?', '&'])
        .find_map(|part| part.strip_prefix("code="))
        .unwrap();
    for text in [log, format!("{error} {error:?}")] {
        for secret in [&secret, code, &port, "127.0.0.1"] {
            assert!(!text.contains(secret), "{text}");
        }
    }
}
