//! Exchanging the Vault. All tests need the Postgres from `compose.yaml`;
//! `just test-e2e` runs them. What is encrypted is any bytes here, because the
//! Sync Server does not understand it.

use std::time::Duration;

use cryterm_sync_protocol::{
    ApprovalId, ApprovalMessage, Blob, DeviceId, DeviceState, ErrorCode, Event, KeyChange,
    KeyChanged, KeyGeneration, KeyWrap, MAX_SEALED_VAULT, MAX_VAULT_BODY, NewVault, Push, Pushed,
    RecoveryProof, RemovalNotice, StateId, StoredVault, VaultId,
};
use cryterm_sync_testing::{Answer, TestCredentials, TestServer, TestUser, wait_for_blocked_query};
use futures_util::future::{join, join_all};
use reqwest::{Method, StatusCode};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::{sleep, timeout},
};

const NO_VAULT: (StatusCode, ErrorCode) = (StatusCode::NOT_FOUND, ErrorCode::NoVault);
const STALE: (StatusCode, ErrorCode) = (StatusCode::CONFLICT, ErrorCode::Stale);
const NOT_APPROVED: (StatusCode, ErrorCode) = (StatusCode::FORBIDDEN, ErrorCode::NotApproved);

const REMOVED: (StatusCode, ErrorCode) = (StatusCode::FORBIDDEN, ErrorCode::Removed);

const PROOF: [u8; 32] = [8; 32];

/// The Sync Server has checked the device and now reads the body.
const CONTINUE: &[u8] = b"HTTP/1.1 100 Continue\r\n\r\n";

fn blob(text: &str) -> Blob {
    Blob(text.as_bytes().to_vec())
}

fn proof_hash(proof: [u8; 32]) -> [u8; 32] {
    Sha256::digest(proof).into()
}

fn new_vault(vault_id: VaultId) -> NewVault {
    NewVault {
        vault_id,
        generation: KeyGeneration {
            number: 1,
            id: [1; 16],
        },
        sealed: blob("first"),
        recovery_envelope: blob("first envelope"),
        recovery_proof_hash: proof_hash(PROOF),
    }
}

fn wrap(device: &TestCredentials, sender: &TestCredentials) -> (DeviceId, KeyWrap) {
    let wrap = KeyWrap {
        sender: sender.id,
        sealed: blob(&format!("key for {}", device.id)),
    };
    (device.id, wrap)
}

fn removal(device: &TestCredentials, sender: &TestCredentials) -> (DeviceId, RemovalNotice) {
    let notice = RemovalNotice {
        sender: sender.id,
        sealed: blob("notice"),
    };
    (device.id, notice)
}

/// A change to the second key, which only the named devices get.
fn key_change(expected: StateId, wraps: Vec<(DeviceId, KeyWrap)>) -> KeyChange {
    KeyChange {
        expected,
        generation: KeyGeneration {
            number: 2,
            id: [2; 16],
        },
        sealed: blob("under a new key"),
        wraps,
        recovery_envelope: blob("second envelope"),
        recovery_proof_hash: proof_hash([9; 32]),
        removed: Vec::new(),
    }
}

/// The requests of one device.
struct Device<'a> {
    server: &'a TestServer,
    credentials: &'a TestCredentials,
}

fn as_device<'a>(server: &'a TestServer, credentials: &'a TestCredentials) -> Device<'a> {
    Device {
        server,
        credentials,
    }
}

impl Device<'_> {
    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&impl Serialize>,
    ) -> Answer<Vec<u8>> {
        self.credentials.send(self.server, method, path, body).await
    }

    async fn send_json<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: &impl Serialize,
    ) -> Answer<T> {
        let body = self.send(method, path, Some(body)).await?;
        Ok(serde_json::from_slice(&body).unwrap())
    }

    async fn create(&self, vault: &NewVault) -> Answer<StateId> {
        let created = self.send_json(Method::POST, "/vault", vault).await;
        created.map(|Pushed { state }| state)
    }

    async fn fetch(&self) -> Answer<StoredVault> {
        let body = self.send(Method::GET, "/vault", None::<&()>).await?;
        Ok(serde_json::from_slice(&body).unwrap())
    }

    async fn push(&self, expected: StateId, sealed: Blob) -> Answer<StateId> {
        let push = Push { expected, sealed };
        let pushed = self.send_json(Method::PUT, "/vault", &push).await;
        pushed.map(|Pushed { state }| state)
    }

    async fn change_key(&self, change: &KeyChange) -> Answer<KeyChanged> {
        self.send_json(Method::POST, "/vault/key", change).await
    }

    async fn recover(&self, proof: [u8; 32]) -> Answer<Blob> {
        let proof = RecoveryProof::new(proof);
        self.send_json(Method::POST, "/recovery", &proof).await
    }

    async fn delete(&self) -> Answer<()> {
        let body = self.send(Method::DELETE, "/vault", None::<&()>).await?;
        assert_eq!(body, b"");
        Ok(())
    }
}

/// A user with a Vault in its first state, and the device that created it.
async fn with_vault(server: &TestServer) -> (TestUser, TestCredentials, StateId) {
    let user = server.user().await;
    let device = user.device(DeviceState::Waiting).await;
    let state = as_device(server, &device)
        .create(&new_vault(user.vault))
        .await
        .unwrap();
    (user, device, state)
}

/// Opens a connection for a single request and sends its head.
async fn send_head(
    server: &TestServer,
    device: &TestCredentials,
    request: &str,
    body_length: usize,
) -> TcpStream {
    let address = server.url().replace("http://", "");
    let mut stream = TcpStream::connect(&address).await.unwrap();
    let head = format!(
        "{request} HTTP/1.1\r\nHost: {address}\r\ncryterm-protocol: 1\r\n\
         Authorization: Bearer {}\r\nContent-Type: application/json\r\n\
         Content-Length: {body_length}\r\nExpect: 100-continue\r\nConnection: close\r\n\r\n",
        device.token.encode().as_str()
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    stream
}

async fn database(server: &TestServer) -> PgConnection {
    PgConnection::connect(&server.database_url()).await.unwrap()
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn the_first_device_creates_the_vault_and_may_repeat_that() {
    let server = TestServer::start().await;
    let user = server.user().await;
    let device = user.device(DeviceState::Waiting).await;
    let other = user.device(DeviceState::Waiting).await;
    let vault = new_vault(user.vault);
    let (device, other) = (as_device(&server, &device), as_device(&server, &other));

    let state = device.create(&vault).await.unwrap();
    assert_eq!(
        device.fetch().await.unwrap(),
        StoredVault {
            state,
            vault_id: vault.vault_id,
            generation: vault.generation,
            sealed: vault.sealed.clone(),
            wrap: None,
        }
    );

    let newer = device.push(state, blob("second")).await.unwrap();
    // The state it got then, so that it sees that there is a newer one.
    assert_eq!(device.create(&vault).await, Ok(state));
    assert_eq!(device.fetch().await.unwrap().state, newer);

    let exists = (StatusCode::CONFLICT, ErrorCode::VaultExists);
    let another = new_vault(VaultId([7; 16]));
    assert_eq!(device.create(&another).await, Err(exists));
    assert_eq!(other.create(&vault).await, Err(exists));
    assert_eq!(other.fetch().await, Err(NOT_APPROVED));
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn only_one_of_many_devices_creates_the_vault() {
    let server = TestServer::start().await;
    let user = server.user().await;
    let devices = join_all((0..10).map(|_| user.device(DeviceState::Waiting))).await;
    let answers = join_all(devices.iter().enumerate().map(async |(number, device)| {
        let vault = new_vault(VaultId([number as u8; 16]));
        as_device(&server, device).create(&vault).await
    }))
    .await;
    assert_eq!(answers.iter().filter(|answer| answer.is_ok()).count(), 1);
    for (device, created) in devices.iter().zip(&answers) {
        let fetched = as_device(&server, device).fetch().await;
        assert_eq!(fetched.map(|vault| vault.state).ok(), created.ok());
    }
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn a_state_that_is_not_based_on_the_latest_changes_nothing() {
    let server = TestServer::start().await;
    let (user, device, first) = with_vault(&server).await;
    let other = user.device(DeviceState::Approved).await;
    let (device, other) = (as_device(&server, &device), as_device(&server, &other));

    let second = device.push(first, blob("second")).await.unwrap();
    assert_ne!(first, second);
    for expected in [first, StateId([7; 16])] {
        assert_eq!(other.push(expected, blob("lost")).await, Err(STALE));
        let change = key_change(expected, Vec::new());
        assert_eq!(other.change_key(&change).await, Err(STALE));
    }
    let stored = other.fetch().await.unwrap();
    assert_eq!((stored.state, stored.sealed), (second, blob("second")));
    assert_eq!(stored.generation.number, 1);

    let known = |state| format!("/vault?known={state}");
    let fetch = async |path: String| device.send(Method::GET, &path, None::<&()>).await;
    assert_eq!(fetch(known(second)).await, Ok(Vec::new()));
    let newer: StoredVault = serde_json::from_slice(&fetch(known(first)).await.unwrap()).unwrap();
    assert_eq!(newer.state, second);
    assert_eq!(
        fetch("/vault?known=second".to_owned()).await,
        Err((StatusCode::BAD_REQUEST, ErrorCode::InvalidRequest))
    );
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn of_many_changes_at_once_exactly_one_wins() {
    let server = TestServer::start().await;
    let (_, device, first) = with_vault(&server).await;
    let device = as_device(&server, &device);

    let answers = join_all((0..20).map(async |number: u8| {
        let answer = device.push(first, Blob(vec![number])).await;
        answer.map(|state| (state, Blob(vec![number])))
    }))
    .await;
    let (won, lost): (Vec<_>, Vec<_>) = answers.into_iter().partition(Result::is_ok);
    assert_eq!(won.len(), 1);
    assert!(lost.iter().all(|answer| *answer == Err(STALE)));
    let stored = device.fetch().await.unwrap();
    assert_eq!(won[0], Ok((stored.state, stored.sealed)));
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn a_new_key_reaches_the_named_devices_and_removes_others() {
    let server = TestServer::start().await;
    let (user, laptop, first) = with_vault(&server).await;
    let desktop = user.device(DeviceState::Approved).await;
    let forgotten = user.device(DeviceState::Approved).await;
    let lost = user.device(DeviceState::Approved).await;
    let lost_before = user.device(DeviceState::Removed).await;
    let new = user.device(DeviceState::Waiting).await;
    let mut events_of_lost = lost.events(&server).await;
    let mut events_of_forgotten = forgotten.events(&server).await;

    let mut change = key_change(
        first,
        [&laptop, &desktop, &lost, &new]
            .map(|device| wrap(device, &laptop))
            .to_vec(),
    );
    // One device has signed itself off.
    let mut gone = lost.clone();
    gone.id = DeviceId([7; 16]);
    change.removed = [&lost, &lost_before, &gone]
        .map(|device| removal(device, &laptop))
        .to_vec();
    let changed = as_device(&server, &laptop)
        .change_key(&change)
        .await
        .unwrap();
    assert_eq!(changed.without_wrap, [forgotten.id]);

    for device in [&laptop, &desktop] {
        assert_eq!(
            as_device(&server, device).fetch().await.unwrap(),
            StoredVault {
                state: changed.state,
                vault_id: user.vault,
                generation: change.generation,
                sealed: change.sealed.clone(),
                wrap: Some(wrap(device, &laptop).1),
            }
        );
    }
    for device in [&forgotten, &new] {
        let answer = as_device(&server, device).fetch().await;
        assert_eq!(answer, Err(NOT_APPROVED));
    }
    let removed = (StatusCode::FORBIDDEN, ErrorCode::Removed);
    for device in [&lost, &lost_before] {
        let device = as_device(&server, device);
        assert_eq!(device.fetch().await, Err(removed));
        assert_eq!(device.recover([9; 32]).await, Err(removed));
        assert_eq!(device.delete().await, Err(removed));
        assert_eq!(device.create(&new_vault(user.vault)).await, Err(removed));
    }
    let notices: i64 =
        sqlx::query_scalar("SELECT count(*) FROM devices WHERE removal_sealed = 'notice'")
            .fetch_one(&mut database(&server).await)
            .await
            .unwrap();
    assert_eq!(notices, 2);
    // Without hearing of the new state.
    assert_eq!(events_of_lost.next().await, None);
    assert_eq!(events_of_forgotten.next().await, None);

    // The old Recovery Code is worth nothing any more, the new one is.
    let new = as_device(&server, &new);
    let wrong = (StatusCode::FORBIDDEN, ErrorCode::WrongProof);
    assert_eq!(new.recover(PROOF).await, Err(wrong));
    assert_eq!(new.recover([9; 32]).await, Ok(blob("second envelope")));
    assert_eq!(new.fetch().await.unwrap().wrap, None);
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn wraps_of_the_key_before_count_no_more() {
    let server = TestServer::start().await;
    let (user, laptop, first) = with_vault(&server).await;
    let desktop = user.device(DeviceState::Approved).await;
    let change = key_change(first, vec![wrap(&laptop, &laptop), wrap(&desktop, &laptop)]);
    let changed = as_device(&server, &laptop).change_key(&change).await;

    let mut change = key_change(changed.unwrap().state, vec![wrap(&laptop, &desktop)]);
    change.generation.number = 3;
    let changed = as_device(&server, &laptop).change_key(&change).await;
    assert_eq!(changed.unwrap().without_wrap, [desktop.id]);
    let stored = as_device(&server, &laptop).fetch().await.unwrap();
    assert_eq!(stored.wrap, Some(wrap(&laptop, &desktop).1));
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn a_change_of_the_key_happens_as_a_whole_or_not_at_all() {
    let server = TestServer::start().await;
    let (user, laptop, first) = with_vault(&server).await;
    let desktop = user.device(DeviceState::Approved).await;
    let mut database = database(&server).await;

    // Stops the change halfway.
    let mut lock = database.begin().await.unwrap();
    sqlx::query("LOCK TABLE key_wraps IN SHARE MODE")
        .execute(&mut *lock)
        .await
        .unwrap();
    let mut change = key_change(first, vec![wrap(&laptop, &laptop)]);
    change.removed = vec![removal(&desktop, &laptop)];
    let url = format!("{}/vault/key", server.url());
    let request = laptop.client().post(url).json(&change).send();
    let request = tokio::spawn(request);
    let waiting = "SELECT count(*) FROM pg_locks WHERE NOT granted
                   AND relation = 'key_wraps'::regclass";
    while sqlx::query_scalar::<_, i64>(waiting)
        .fetch_one(&mut *lock)
        .await
        .unwrap()
        == 0
    {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    server.set_reachable(false);
    assert_eq!(
        request.await.unwrap().unwrap().status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    lock.rollback().await.unwrap();
    server.set_reachable(true);

    for device in [&laptop, &desktop] {
        let stored = as_device(&server, device).fetch().await.unwrap();
        assert_eq!((stored.state, stored.sealed), (first, blob("first")));
        assert_eq!(stored.generation.number, 1);
    }
    let new = user.device(DeviceState::Waiting).await;
    let envelope = as_device(&server, &new).recover(PROOF).await;
    assert_eq!(envelope, Ok(blob("first envelope")));
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn the_recovery_code_lets_a_device_in_but_cannot_be_guessed() {
    let server = TestServer::start().await;
    let (user, laptop, first) = with_vault(&server).await;
    let new = user.device(DeviceState::Waiting).await;
    let guessing = user.device(DeviceState::Waiting).await;
    let (new, guessing) = (as_device(&server, &new), as_device(&server, &guessing));
    let mut events = laptop.events(&server).await;

    assert_eq!(new.recover(PROOF).await, Ok(blob("first envelope")));
    assert_eq!(new.fetch().await.unwrap().state, first);
    assert_eq!(events.next().await, Some(Event::Devices));
    // An approved device may need it as well, if it has no wrap.
    assert_eq!(new.recover(PROOF).await, Ok(blob("first envelope")));

    let wrong = (StatusCode::FORBIDDEN, ErrorCode::WrongProof);
    for _ in 2..10 {
        assert_eq!(guessing.recover([1; 32]).await, Err(wrong));
    }
    let too_many = (
        StatusCode::TOO_MANY_REQUESTS,
        ErrorCode::TooManyRecoveryAttempts,
    );
    assert_eq!(guessing.recover(PROOF).await, Err(too_many));
    assert_eq!(guessing.fetch().await, Err(NOT_APPROVED));

    let hour_later = "UPDATE users SET recovery_attempts_since =
                      recovery_attempts_since - interval '1 hour'";
    sqlx::query(hour_later)
        .execute(&mut database(&server).await)
        .await
        .unwrap();
    assert_eq!(guessing.recover(PROOF).await, Ok(blob("first envelope")));
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn after_the_vault_is_deleted_devices_wait_and_removed_ones_stay_removed() {
    let server = TestServer::start().await;
    let (user, laptop, first) = with_vault(&server).await;
    let desktop = user.device(DeviceState::Approved).await;
    let lost = user.device(DeviceState::Removed).await;
    let change = key_change(first, vec![wrap(&laptop, &laptop), wrap(&desktop, &laptop)]);
    as_device(&server, &laptop)
        .change_key(&change)
        .await
        .unwrap();
    let mut events = desktop.events(&server).await;

    as_device(&server, &laptop).delete().await.unwrap();
    while events.next().await.is_some() {}
    for device in [&laptop, &desktop] {
        let answer = as_device(&server, device).fetch().await;
        assert_eq!(answer, Err(NOT_APPROVED));
    }
    // Still there, so that the devices can open their Local Copies.
    let with_secret: i64 =
        sqlx::query_scalar("SELECT count(*) FROM devices WHERE unlock_secret IS NOT NULL")
            .fetch_one(&mut database(&server).await)
            .await
            .unwrap();
    assert_eq!(with_secret, 2);
    assert_eq!(as_device(&server, &laptop).delete().await, Err(NO_VAULT));
    let gone = as_device(&server, &laptop).recover([9; 32]).await;
    assert_eq!(gone, Err(NO_VAULT));

    let vault = new_vault(VaultId([7; 16]));
    as_device(&server, &desktop).create(&vault).await.unwrap();
    let stored = as_device(&server, &desktop).fetch().await.unwrap();
    assert_eq!((stored.vault_id, stored.wrap), (vault.vault_id, None));
    let answer = as_device(&server, &laptop).fetch().await;
    assert_eq!(answer, Err(NOT_APPROVED));
    let removed = (StatusCode::FORBIDDEN, ErrorCode::Removed);
    let lost = as_device(&server, &lost);
    assert_eq!(lost.fetch().await, Err(removed));
    assert_eq!(lost.recover(PROOF).await, Err(removed));
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn a_waiting_device_can_delete_the_vault_only_after_a_new_sign_in() {
    let server = TestServer::start().await;
    let (user, laptop, first) = with_vault(&server).await;
    let new = user.device(DeviceState::Waiting).await;
    let mut database = database(&server).await;
    let mut signed_in = async |ago: &str| {
        sqlx::query("UPDATE devices SET signed_in_at = now() - $1::interval")
            .bind(ago)
            .execute(&mut database)
            .await
            .unwrap();
    };

    signed_in("10 minutes 1 second").await;
    let too_old = (StatusCode::FORBIDDEN, ErrorCode::SignInTooOld);
    assert_eq!(as_device(&server, &new).delete().await, Err(too_old));
    let stored = as_device(&server, &laptop).fetch().await.unwrap();
    assert_eq!(stored.state, first);

    signed_in("9 minutes").await;
    as_device(&server, &new).delete().await.unwrap();

    // An approved one needs none.
    signed_in("1 day").await;
    let laptop = as_device(&server, &laptop);
    laptop.create(&new_vault(user.vault)).await.unwrap();
    laptop.delete().await.unwrap();
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn users_neither_see_nor_change_what_belongs_to_others() {
    let server = TestServer::start().await;
    let (alice, laptop, first) = with_vault(&server).await;
    let desktop = alice.device(DeviceState::Approved).await;
    let mut events_of_alice = desktop.events(&server).await;

    // Without a Vault, Bob gets the same answers as if Alice had none.
    let bob = server.user().await;
    let foreign = bob.device(DeviceState::Approved).await;
    let device = as_device(&server, &foreign);
    let change = key_change(first, Vec::new());
    assert_eq!(device.fetch().await, Err(NO_VAULT));
    assert_eq!(device.push(first, blob("bob")).await, Err(NO_VAULT));
    assert_eq!(device.change_key(&change).await, Err(NO_VAULT));
    assert_eq!(device.recover(PROOF).await, Err(NO_VAULT));
    assert_eq!(device.delete().await, Err(NO_VAULT));

    // With one, even of the same ID, he cannot reach her devices.
    let foreign = bob.device(DeviceState::Waiting).await;
    let device = as_device(&server, &foreign);
    let state = device.create(&new_vault(alice.vault)).await.unwrap();
    let mut change = key_change(
        state,
        vec![wrap(&foreign, &foreign), wrap(&laptop, &foreign)],
    );
    change.removed = vec![removal(&laptop, &foreign), removal(&desktop, &foreign)];
    device.change_key(&change).await.unwrap();

    let stored = as_device(&server, &laptop).fetch().await.unwrap();
    assert_eq!((stored.state, stored.wrap), (first, None));
    let second = as_device(&server, &laptop)
        .push(first, blob("second"))
        .await
        .unwrap();
    // Her connection is still open and has heard nothing of Bob.
    let event = events_of_alice.next().await;
    assert_eq!(event, Some(Event::Vault { state: second }));
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn reports_changes_to_the_other_devices() {
    let server = TestServer::start().await;
    let (user, laptop, first) = with_vault(&server).await;
    let desktop = user.device(DeviceState::Approved).await;
    let mut of_laptop = laptop.events(&server).await;
    let mut of_desktop = desktop.events(&server).await;
    let (laptop, desktop) = (as_device(&server, &laptop), as_device(&server, &desktop));

    let second = laptop.push(first, blob("second")).await.unwrap();
    let event = of_desktop.next().await;
    assert_eq!(event, Some(Event::Vault { state: second }));

    let wraps = [&laptop, &desktop].map(|device| wrap(device.credentials, laptop.credentials));
    let change = key_change(second, wraps.to_vec());
    let KeyChanged { state, .. } = desktop.change_key(&change).await.unwrap();
    // The first that the laptop hears, so nothing of its own change.
    let event = of_laptop.next().await;
    assert_eq!(event, Some(Event::Vault { state }));
    assert_eq!(of_laptop.next().await, Some(Event::Devices));
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn takes_a_vault_up_to_the_largest_size() {
    let server = TestServer::start().await;
    let (_, credentials, first) = with_vault(&server).await;
    let device = as_device(&server, &credentials);

    let largest = Blob(vec![0xa5; MAX_SEALED_VAULT]);
    let state = device.push(first, largest.clone()).await.unwrap();
    let stored = device.fetch().await.unwrap();
    assert!(stored.sealed == largest, "the Vault comes back unchanged");

    let too_large = Err((StatusCode::PAYLOAD_TOO_LARGE, ErrorCode::TooLarge));
    let larger = Blob(vec![0xa5; MAX_SEALED_VAULT + 1]);
    let mut vault = new_vault(VaultId([7; 16]));
    vault.sealed = larger.clone();
    assert_eq!(device.create(&vault).await, too_large);
    assert_eq!(device.push(state, larger.clone()).await, too_large);
    let mut change = key_change(state, Vec::new());
    change.sealed = larger;
    assert_eq!(
        device
            .change_key(&change)
            .await
            .map(|changed| changed.state),
        too_large
    );

    // Turned down as soon as it is too long, without waiting for the rest.
    let mut stream = send_head(&server, &credentials, "PUT /vault", 100_000_000).await;
    let mut allowed = [0; CONTINUE.len()];
    stream.read_exact(&mut allowed).await.unwrap();
    let start = vec![b' '; MAX_VAULT_BODY + 1];
    stream.write_all(&start).await.unwrap();
    let mut answer = [0; 12];
    timeout(Duration::from_secs(5), stream.read_exact(&mut answer))
        .await
        .expect("an answer")
        .unwrap();
    assert_eq!(&answer, b"HTTP/1.1 413");
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn a_device_changes_nothing_once_it_is_removed() {
    let server = TestServer::start().await;
    let (user, laptop, state) = with_vault(&server).await;
    let desktop = user.device(DeviceState::Approved).await;
    let new = user.device(DeviceState::Waiting).await;
    let approval = as_device(&server, &new)
        .send(Method::POST, "/approvals", None::<&()>)
        .await
        .unwrap();
    let approval: ApprovalId = serde_json::from_slice(&approval).unwrap();

    let push = Push {
        expected: state,
        sealed: blob("from a removed device"),
    };
    let mut change = key_change(state, vec![wrap(&desktop, &desktop)]);
    change.removed = vec![removal(&laptop, &desktop)];
    let (_, notice) = removal(&laptop, &desktop);
    let answer = ApprovalMessage {
        sequence: 1,
        sender: desktop.id,
        body: blob("answer"),
    };
    let requests = [
        ("PUT /vault".to_owned(), serde_json::to_vec(&push).unwrap()),
        (
            "POST /vault/key".to_owned(),
            serde_json::to_vec(&change).unwrap(),
        ),
        (
            format!("DELETE /devices/{}", laptop.id),
            serde_json::to_vec(&notice).unwrap(),
        ),
        (
            "POST /recovery".to_owned(),
            serde_json::to_vec(&RecoveryProof::new([9; 32])).unwrap(),
        ),
        (
            format!("POST /approvals/{}/messages?approval={approval}", new.id),
            serde_json::to_vec(&answer).unwrap(),
        ),
    ];
    // It was approved when it began its requests.
    let mut open = Vec::new();
    for (request, body) in &requests {
        let mut stream = send_head(&server, &desktop, request, body.len()).await;
        let mut allowed = [0; CONTINUE.len()];
        stream.read_exact(&mut allowed).await.unwrap();
        assert_eq!(allowed, CONTINUE);
        open.push((stream, body));
    }
    let (_, notice) = removal(&desktop, &laptop);
    let path = format!("/devices/{}", desktop.id);
    let laptop = as_device(&server, &laptop);
    let removed = laptop.send(Method::DELETE, &path, Some(&notice)).await;
    removed.unwrap();

    for (mut stream, body) in open {
        stream.write_all(body).await.unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
        assert!(answer.starts_with("HTTP/1.1 403"), "{answer}");
        assert!(answer.contains("removed"), "{answer}");
    }
    let vault = laptop.fetch().await.unwrap();
    assert_eq!((vault.state, vault.sealed), (state, blob("first")));
    let attempts: i32 = sqlx::query_scalar("SELECT recovery_attempts FROM users")
        .fetch_one(&mut database(&server).await)
        .await
        .unwrap();
    assert_eq!(attempts, 0);
    // Nobody has taken the approval over.
    let path = format!("/approvals/{}?approval={approval}", new.id);
    let ended = laptop.send(Method::DELETE, &path, None::<&()>).await;
    ended.unwrap();
}

/// Otherwise it would get the Vault without a key, and ask for a new approval.
#[tokio::test]
#[ignore = "needs Docker"]
async fn a_device_that_is_removed_while_it_fetches_learns_of_that() {
    let server = TestServer::start().await;
    let (user, _, _) = with_vault(&server).await;
    let desktop = user.device(DeviceState::Approved).await;

    // The request waits for this.
    let mut database = database(&server).await;
    let mut transaction = database.begin().await.unwrap();
    sqlx::query("LOCK TABLE key_wraps")
        .execute(&mut *transaction)
        .await
        .unwrap();
    let (fetched, ()) = join(as_device(&server, &desktop).fetch(), async {
        wait_for_blocked_query(&mut transaction).await;
        sqlx::query("UPDATE devices SET state = 'removed', unlock_secret = NULL WHERE id = $1")
            .bind(desktop.id.0)
            .execute(&mut *transaction)
            .await
            .unwrap();
        transaction.commit().await.unwrap();
    })
    .await;
    assert_eq!(fetched, Err(REMOVED));
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn a_user_changes_nothing_once_they_are_blocked() {
    let server = TestServer::start().await;
    let (user, laptop, state) = with_vault(&server).await;
    let push = Push {
        expected: state,
        sealed: blob("from a blocked user"),
    };
    let body = serde_json::to_vec(&push).unwrap();
    let mut stream = send_head(&server, &laptop, "PUT /vault", body.len()).await;
    let mut allowed = [0; CONTINUE.len()];
    stream.read_exact(&mut allowed).await.unwrap();
    user.set_blocked(true).await;

    stream.write_all(&body).await.unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.unwrap();
    assert!(answer.contains("signed_out"), "{answer}");
    user.set_blocked(false).await;
    let vault = as_device(&server, &laptop).fetch().await.unwrap();
    assert_eq!(vault.state, state);
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn the_others_hear_of_a_change_whose_device_is_gone() {
    let server = TestServer::start().await;
    let (user, laptop, state) = with_vault(&server).await;
    let desktop = user.device(DeviceState::Approved).await;
    let mut events = desktop.events(&server).await;

    // Keeps the change waiting until the connection is closed.
    let mut database = database(&server).await;
    let mut transaction = database.begin().await.unwrap();
    sqlx::query("SELECT FROM vaults FOR UPDATE")
        .execute(&mut *transaction)
        .await
        .unwrap();
    let push = Push {
        expected: state,
        sealed: blob("second"),
    };
    let body = serde_json::to_vec(&push).unwrap();
    let mut stream = send_head(&server, &laptop, "PUT /vault", body.len()).await;
    stream.write_all(&body).await.unwrap();
    wait_for_blocked_query(&mut transaction).await;
    drop(stream);
    // For the Sync Server to notice.
    sleep(Duration::from_millis(200)).await;
    transaction.rollback().await.unwrap();

    let Some(Event::Vault { state: latest }) = events.next().await else {
        panic!("no new state");
    };
    let vault = as_device(&server, &desktop).fetch().await.unwrap();
    assert_eq!((vault.state, vault.sealed), (latest, blob("second")));
}
