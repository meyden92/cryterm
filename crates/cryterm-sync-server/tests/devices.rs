//! Listing and removing devices, and Device Approvals. All tests need the
//! Postgres from `compose.yaml`; `just test-e2e` runs them.

use std::time::{Duration, Instant, SystemTime};

use cryterm_sync_protocol::{
    ApprovalId, ApprovalMessage, ApprovalMessages, Blob, DeviceId, DeviceInfo, DeviceState,
    ErrorCode, Event, KeyChange, KeyGeneration, KeyWrap, NewVault, OwnDevice, RemovalNotice,
    StoredVault, VaultId,
};
use cryterm_sync_testing::{Answer, TestCredentials, TestServer, TestUser, wait_for_blocked_query};
use futures_util::future::{join, join_all, join3};
use reqwest::{Method, StatusCode};
use sqlx::{Connection, PgConnection};
use tokio::time::{sleep, timeout};

const NOT_FOUND: (StatusCode, ErrorCode) = (StatusCode::NOT_FOUND, ErrorCode::NotFound);
const TAKEN: (StatusCode, ErrorCode) = (StatusCode::CONFLICT, ErrorCode::Taken);
const NOT_APPROVED: (StatusCode, ErrorCode) = (StatusCode::FORBIDDEN, ErrorCode::NotApproved);
const REMOVED: (StatusCode, ErrorCode) = (StatusCode::FORBIDDEN, ErrorCode::Removed);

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

fn wrap(sender: DeviceId) -> KeyWrap {
    KeyWrap {
        sender,
        sealed: Blob(b"key".to_vec()),
    }
}

fn notice(sender: DeviceId, text: &str) -> RemovalNotice {
    RemovalNotice {
        sender,
        sealed: Blob(text.as_bytes().to_vec()),
    }
}

impl Device<'_> {
    async fn send(&self, method: Method, path: &str) -> Answer<Vec<u8>> {
        let body = None::<&()>;
        self.credentials.send(self.server, method, path, body).await
    }

    async fn devices(&self) -> Answer<Vec<DeviceInfo>> {
        let body = self.send(Method::GET, "/devices").await?;
        Ok(serde_json::from_slice(&body).unwrap())
    }

    async fn own(&self) -> Answer<OwnDevice> {
        let body = self.send(Method::GET, "/device").await?;
        Ok(serde_json::from_slice(&body).unwrap())
    }

    async fn vault(&self) -> Answer<StoredVault> {
        let body = self.send(Method::GET, "/vault").await?;
        Ok(serde_json::from_slice(&body).unwrap())
    }

    async fn remove(&self, device: DeviceId, notice: &RemovalNotice) -> Answer<()> {
        let path = format!("/devices/{device}");
        let answer = self
            .credentials
            .send(self.server, Method::DELETE, &path, Some(notice))
            .await;
        answer.map(drop)
    }

    async fn sign_off(&self) -> Answer<()> {
        self.send(Method::DELETE, "/device").await.map(drop)
    }

    async fn begin(&self) -> Answer<ApprovalId> {
        let body = self.send(Method::POST, "/approvals").await?;
        Ok(serde_json::from_slice(&body).unwrap())
    }

    /// The approval that the new device has now, or one that does not exist.
    async fn current(&self, new: DeviceId) -> ApprovalId {
        let mut database = PgConnection::connect(&self.server.database_url())
            .await
            .unwrap();
        let approval = sqlx::query_scalar("SELECT id FROM approvals WHERE device_id = $1")
            .bind(new.0)
            .fetch_optional(&mut database)
            .await
            .unwrap();
        ApprovalId(approval.unwrap_or([0; 16]))
    }

    /// Sends a message to the approval that the new device has now.
    async fn message(&self, new: DeviceId, sequence: u32, text: &str) -> Answer<()> {
        let approval = self.current(new).await;
        self.message_to(new, approval, sequence, text).await
    }

    async fn message_to(
        &self,
        new: DeviceId,
        approval: ApprovalId,
        sequence: u32,
        text: &str,
    ) -> Answer<()> {
        let message = self.sent(sequence, text);
        let path = format!("/approvals/{new}/messages?approval={approval}");
        let answer = self
            .credentials
            .send(self.server, Method::POST, &path, Some(&message))
            .await;
        answer.map(drop)
    }

    /// The message as the other device gets it.
    fn sent(&self, sequence: u32, text: &str) -> ApprovalMessage {
        ApprovalMessage {
            sequence,
            sender: self.credentials.id,
            body: Blob(text.as_bytes().to_vec()),
        }
    }

    async fn messages(&self, new: DeviceId, after: u32) -> Answer<Vec<ApprovalMessage>> {
        let path = format!("/approvals/{new}?after={after}");
        let body = self.send(Method::GET, &path).await?;
        let answer: ApprovalMessages = serde_json::from_slice(&body).unwrap();
        Ok(answer.messages)
    }

    /// Approves the new device in the approval that it has now.
    async fn approve(&self, new: DeviceId) -> Answer<()> {
        let approval = self.current(new).await;
        self.approve_in(new, approval).await
    }

    async fn approve_in(&self, new: DeviceId, approval: ApprovalId) -> Answer<()> {
        let path = format!("/approvals/{new}/approve?approval={approval}");
        self.send(Method::POST, &path).await.map(drop)
    }

    /// Ends the approval that the new device has now.
    async fn end(&self, new: DeviceId) -> Answer<()> {
        let approval = self.current(new).await;
        self.end_one(new, approval).await
    }

    async fn end_one(&self, new: DeviceId, approval: ApprovalId) -> Answer<()> {
        let path = format!("/approvals/{new}?approval={approval}");
        self.send(Method::DELETE, &path).await.map(drop)
    }
}

/// A user with a Vault, and the device that created it.
async fn with_vault(server: &TestServer) -> (TestUser, TestCredentials) {
    let user = server.user().await;
    let device = user.device(DeviceState::Waiting).await;
    let vault = NewVault {
        vault_id: user.vault,
        generation: KeyGeneration {
            number: 1,
            id: [1; 16],
        },
        sealed: Blob(b"vault".to_vec()),
        recovery_envelope: Blob(Vec::new()),
        recovery_proof_hash: [0; 32],
    };
    device
        .send(server, Method::POST, "/vault", Some(&vault))
        .await
        .unwrap();
    (user, device)
}

async fn execute(server: &TestServer, sql: &str) {
    let mut database = PgConnection::connect(&server.database_url()).await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
        .execute(&mut database)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn lists_the_devices_of_the_same_vault() {
    let server = TestServer::start().await;
    let (user, laptop) = with_vault(&server).await;
    let desktop = user.device(DeviceState::Approved).await;
    let lost = user.device(DeviceState::Removed).await;
    let new = user.device(DeviceState::Waiting).await;
    let of_another_vault = user.device(DeviceState::Removed).await;
    execute(
        &server,
        &format!(
            "UPDATE devices SET vault_id = '\\x{}' WHERE id = '\\x{}';
             UPDATE devices SET last_seen = '2026-01-02 03:04:05.5Z' WHERE id = '\\x{}'",
            VaultId([7; 16]),
            of_another_vault.id,
            lost.id
        ),
    )
    .await;
    with_vault(&server).await;

    let devices = as_device(&server, &laptop).devices().await.unwrap();
    let mut expected = [
        (laptop.id, DeviceState::Approved),
        (desktop.id, DeviceState::Approved),
        (lost.id, DeviceState::Removed),
    ];
    expected.sort_by_key(|(id, _)| *id);
    let listed: Vec<_> = devices.iter().map(|info| (info.id, info.state)).collect();
    assert_eq!(listed, expected);
    for info in devices {
        if info.id == lost.id {
            let seen = SystemTime::UNIX_EPOCH + Duration::from_millis(1_767_323_045_500);
            assert_eq!(info.last_seen, seen);
        } else {
            assert!(info.last_seen.elapsed().unwrap() < Duration::from_secs(60));
        }
    }
    assert_eq!(as_device(&server, &new).devices().await, Err(NOT_APPROVED));
    assert_eq!(as_device(&server, &lost).devices().await, Err(REMOVED));
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn a_removed_device_learns_only_that() {
    let server = TestServer::start().await;
    let (user, laptop) = with_vault(&server).await;
    let desktop = user.device(DeviceState::Approved).await;
    let new = user.device(DeviceState::Waiting).await;
    let mut events_of_laptop = laptop.events(&server).await;
    let mut events_of_desktop = desktop.events(&server).await;
    let removing = as_device(&server, &laptop);
    let removed = as_device(&server, &desktop);
    as_device(&server, &new).begin().await.unwrap();
    as_device(&server, &new)
        .message(new.id, 1, "key")
        .await
        .unwrap();
    removed.message(new.id, 2, "answer").await.unwrap();

    let first = notice(laptop.id, "first");
    removing.remove(desktop.id, &first).await.unwrap();
    while events_of_desktop.next().await.is_some() {}
    let own = |notice| {
        Ok(OwnDevice {
            state: DeviceState::Removed,
            notice: Some(notice),
            vault: Some(user.vault),
        })
    };
    assert_eq!(removed.own().await, own(first));
    // It cannot go on with what it had begun.
    assert_eq!(removed.approve(new.id).await, Err(REMOVED));
    let messages = as_device(&server, &new).messages(new.id, 0).await;
    assert_eq!(messages, Err(NOT_FOUND));
    for (method, path) in [
        (Method::GET, "/vault"),
        (Method::DELETE, "/vault"),
        (Method::GET, "/devices"),
        (Method::DELETE, "/device"),
        (Method::POST, "/approvals"),
        (Method::GET, "/events"),
    ] {
        let answer = removed.send(method.clone(), path).await;
        assert_eq!(answer, Err(REMOVED), "{method} {path}");
    }

    // Once more replaces the notice.
    let second = notice(laptop.id, "second");
    removing.remove(desktop.id, &second).await.unwrap();
    assert_eq!(removed.own().await, own(second));

    let unlock_secret_left: bool = {
        let mut database = PgConnection::connect(&server.database_url()).await.unwrap();
        sqlx::query_scalar("SELECT unlock_secret IS NOT NULL FROM devices WHERE id = $1")
            .bind(desktop.id.0)
            .fetch_one(&mut database)
            .await
            .unwrap()
    };
    assert!(!unlock_secret_left);
    // The approval, its message and its answer, all from other devices.
    let approval = Event::Approval { device: new.id };
    for _ in 0..3 {
        assert_eq!(events_of_laptop.next().await, Some(approval.clone()));
    }

    // Of another Vault, or none of the devices there are.
    for id in [new.id, DeviceId([7; 16])] {
        let answer = removing.remove(id, &notice(laptop.id, "")).await;
        assert_eq!(answer, Err(NOT_FOUND));
    }
    let answer = removing.send(Method::DELETE, "/devices/laptop").await;
    assert_eq!(answer, Err(NOT_FOUND));
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn of_two_devices_that_remove_each_other_one_stays() {
    let server = TestServer::start().await;
    let (user, laptop) = with_vault(&server).await;
    let desktop = user.device(DeviceState::Approved).await;
    let (one, other) = (as_device(&server, &laptop), as_device(&server, &desktop));

    // Both requests wait for this.
    let mut database = PgConnection::connect(&server.database_url()).await.unwrap();
    let mut transaction = database.begin().await.unwrap();
    sqlx::query("SELECT FROM users FOR UPDATE")
        .execute(&mut *transaction)
        .await
        .unwrap();
    let (of_one, of_other) = (notice(laptop.id, ""), notice(desktop.id, ""));
    let (first, second, ()) = join3(
        one.remove(desktop.id, &of_one),
        other.remove(laptop.id, &of_other),
        async {
            wait_for_blocked_query(&mut transaction).await;
            sleep(Duration::from_millis(300)).await;
            transaction.rollback().await.unwrap();
        },
    )
    .await;
    let mut answers = [first, second];
    answers.sort_by_key(|answer| answer.is_err());
    assert_eq!(answers, [Ok(()), Err(REMOVED)]);
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn reports_changes_of_the_devices_and_the_approvals_that_end_with_them() {
    let server = TestServer::start().await;
    let (user, laptop) = with_vault(&server).await;
    let watching = user.device(DeviceState::Approved).await;
    let mut events = watching.events(&server).await;
    let old = as_device(&server, &laptop);
    let new = user.device(DeviceState::Waiting).await;
    let id = new.id;
    let new = as_device(&server, &new);
    let approval = Event::Approval { device: id };

    for way in ["removed", "signed off", "without the new key"] {
        let approver = user.device(DeviceState::Approved).await;
        new.begin().await.unwrap();
        let answering = as_device(&server, &approver);
        answering.message(id, 1, "one").await.unwrap();
        for _ in 0..2 {
            assert_eq!(events.next().await, Some(approval.clone()));
        }
        // The new device waits for the next message.
        let started = Instant::now();
        let (messages, ()) = join(new.messages(id, 1), async {
            sleep(Duration::from_millis(300)).await;
            match way {
                "removed" => {
                    let notice = notice(laptop.id, "");
                    old.remove(approver.id, &notice).await.unwrap();
                }
                "signed off" => answering.sign_off().await.unwrap(),
                _ => {
                    let change = KeyChange {
                        expected: old.vault().await.unwrap().state,
                        generation: KeyGeneration {
                            number: 2,
                            id: [2; 16],
                        },
                        sealed: Blob(b"vault".to_vec()),
                        wraps: [laptop.id, watching.id]
                            .map(|id| (id, wrap(laptop.id)))
                            .to_vec(),
                        recovery_envelope: Blob(Vec::new()),
                        recovery_proof_hash: [0; 32],
                        removed: Vec::new(),
                    };
                    let changed = laptop
                        .send(&server, Method::POST, "/vault/key", Some(&change))
                        .await;
                    changed.unwrap();
                    let event = events.next().await;
                    assert!(matches!(event, Some(Event::Vault { .. })), "{event:?}");
                }
            }
        })
        .await;
        assert_eq!(messages, Err(NOT_FOUND), "{way}");
        assert!(started.elapsed() < Duration::from_secs(5), "{way}");
        assert_eq!(events.next().await, Some(Event::Devices), "{way}");
        assert_eq!(events.next().await, Some(approval.clone()), "{way}");
    }

    new.begin().await.unwrap();
    old.message(id, 1, "one").await.unwrap();
    old.approve(id).await.unwrap();
    for _ in 0..3 {
        assert_eq!(events.next().await, Some(approval.clone()));
    }
    assert_eq!(events.next().await, Some(Event::Devices));
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn a_device_that_signs_off_is_forgotten() {
    let server = TestServer::start().await;
    let (user, laptop) = with_vault(&server).await;
    let desktop = user.device(DeviceState::Approved).await;
    let new = user.device(DeviceState::Waiting).await;
    let mut events = laptop.events(&server).await;
    let mut events_of_desktop = desktop.events(&server).await;

    let own = |state| OwnDevice {
        state,
        notice: None,
        vault: Some(user.vault),
    };
    let unknown = (StatusCode::UNAUTHORIZED, ErrorCode::UnknownDevice);
    for (device, state) in [
        (&desktop, DeviceState::Approved),
        (&new, DeviceState::Waiting),
    ] {
        let device = as_device(&server, device);
        assert_eq!(device.own().await, Ok(own(state)));
        device.sign_off().await.unwrap();
        assert_eq!(device.own().await, Err(unknown));
        assert_eq!(events.next().await, Some(Event::Devices));
    }
    assert_eq!(events_of_desktop.next().await, None);
    let left = as_device(&server, &laptop).devices().await.unwrap();
    assert_eq!(left.len(), 1);
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn two_devices_exchange_messages_until_the_new_one_is_approved() {
    let server = TestServer::start().await;
    let (user, laptop) = with_vault(&server).await;
    let desktop = user.device(DeviceState::Approved).await;
    let waiting = user.device(DeviceState::Waiting).await;
    let new = user.device(DeviceState::Waiting).await;
    let mut events = laptop.events(&server).await;
    let id = new.id;
    let (old, other) = (as_device(&server, &laptop), as_device(&server, &desktop));
    let (new, waiting) = (as_device(&server, &new), as_device(&server, &waiting));

    assert_eq!(old.messages(id, 0).await, Err(NOT_FOUND));
    new.begin().await.unwrap();
    assert_eq!(events.next().await, Some(Event::Approval { device: id }));
    // Nobody has answered yet.
    assert_eq!(old.approve(id).await, Err(NOT_FOUND));
    new.message(id, 1, "one").await.unwrap();
    assert_eq!(events.next().await, Some(Event::Approval { device: id }));

    for device in [&old, &other] {
        assert_eq!(device.messages(id, 0).await, Ok(vec![new.sent(1, "one")]));
    }
    old.message(id, 2, "two").await.unwrap();
    assert_eq!(other.messages(id, 0).await, Err(TAKEN));
    assert_eq!(other.message(id, 3, "other").await, Err(TAKEN));
    assert_eq!(other.approve(id).await, Err(TAKEN));
    assert_eq!(other.end(id).await, Err(TAKEN));
    // Another new device does not even learn that there is an approval.
    assert_eq!(waiting.messages(id, 0).await, Err(NOT_FOUND));
    assert_eq!(waiting.message(id, 3, "waiting").await, Err(NOT_FOUND));
    assert_eq!(waiting.end(id).await, Err(NOT_FOUND));
    assert_eq!(waiting.approve(id).await, Err(NOT_APPROVED));

    new.message(id, 3, "three").await.unwrap();
    // The answer was lost, so it sends the same again.
    new.message(id, 3, "three").await.unwrap();
    let stale = (StatusCode::CONFLICT, ErrorCode::Stale);
    assert_eq!(new.message(id, 3, "changed").await, Err(stale));
    assert_eq!(old.message(id, 5, "gap").await, Err(stale));
    old.message(id, 4, "four").await.unwrap();
    // The other device has replied already.
    new.message(id, 3, "three").await.unwrap();
    assert_eq!(new.message(id, 3, "changed").await, Err(stale));
    let all = vec![
        new.sent(1, "one"),
        old.sent(2, "two"),
        new.sent(3, "three"),
        old.sent(4, "four"),
    ];
    assert_eq!(new.messages(id, 0).await.unwrap(), all);
    assert_eq!(old.messages(id, 2).await.unwrap(), all[2..]);

    // A new device cannot approve itself.
    assert_eq!(new.approve(id).await, Err(NOT_APPROVED));
    assert_eq!(new.vault().await, Err(NOT_APPROVED));
    old.message(id, 5, "vault key").await.unwrap();
    old.approve(id).await.unwrap();
    old.approve(id).await.unwrap();
    let stored = new.vault().await.unwrap();
    assert_eq!(stored.vault_id, user.vault);
    assert_eq!(old.devices().await.unwrap().len(), 3);
    // It still gets the last message, but nobody can add one.
    assert_eq!(
        new.messages(id, 4).await,
        Ok(vec![old.sent(5, "vault key")])
    );
    // It does not wait for one that cannot come.
    let started = Instant::now();
    assert_eq!(new.messages(id, 5).await, Ok(Vec::new()));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(new.message(id, 6, "late").await, Err(NOT_FOUND));
    assert_eq!(old.end(id).await, Err(NOT_FOUND));
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn of_several_devices_that_answer_at_once_exactly_one_takes_over() {
    let server = TestServer::start().await;
    let (user, laptop) = with_vault(&server).await;
    let mut devices = vec![laptop];
    for _ in 0..7 {
        devices.push(user.device(DeviceState::Approved).await);
    }
    let new = user.device(DeviceState::Waiting).await;
    let id = new.id;
    let new = as_device(&server, &new);
    new.begin().await.unwrap();
    new.message(id, 1, "one").await.unwrap();

    let answers = join_all(devices.iter().map(async |device| {
        let answer = as_device(&server, device).message(id, 2, "two").await;
        (device, answer)
    }))
    .await;
    let (won, lost): (Vec<_>, Vec<_>) = answers.iter().partition(|(_, answer)| answer.is_ok());
    assert_eq!(won.len(), 1);
    assert!(lost.iter().all(|(_, answer)| *answer == Err(TAKEN)));
    let winner = as_device(&server, won[0].0);
    assert_eq!(new.messages(id, 1).await.unwrap(), [winner.sent(2, "two")]);
    for (device, _) in lost {
        let approved = as_device(&server, device).approve(id).await;
        assert_eq!(approved, Err(TAKEN));
    }
    winner.approve(id).await.unwrap();
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn waits_for_the_next_message() {
    let server = TestServer::start().await;
    let (user, laptop) = with_vault(&server).await;
    let new = user.device(DeviceState::Waiting).await;
    let id = new.id;
    let (old, new) = (as_device(&server, &laptop), as_device(&server, &new));
    new.begin().await.unwrap();
    new.message(id, 1, "one").await.unwrap();

    let started = Instant::now();
    let (messages, ()) = join(new.messages(id, 1), async {
        sleep(Duration::from_millis(300)).await;
        old.message(id, 2, "two").await.unwrap();
    })
    .await;
    assert_eq!(messages, Ok(vec![old.sent(2, "two")]));
    let elapsed = started.elapsed();
    assert!(elapsed >= Duration::from_millis(300), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");

    // It learns at once that it was declined.
    let (messages, ()) = join(new.messages(id, 2), async {
        sleep(Duration::from_millis(300)).await;
        old.end(id).await.unwrap();
    })
    .await;
    assert_eq!(messages, Err(NOT_FOUND));
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn does_not_hold_up_a_stop_while_a_device_waits() {
    let mut server = TestServer::start().await;
    let (user, _) = with_vault(&server).await;
    let new = user.device(DeviceState::Waiting).await;
    as_device(&server, &new).begin().await.unwrap();
    let url = format!("{}/approvals/{}?after=0", server.url(), new.id);
    let waiting = tokio::spawn(new.client().get(url).send());
    sleep(Duration::from_millis(500)).await;

    let started = Instant::now();
    server.restart().await;
    assert!(started.elapsed() < Duration::from_secs(3));
    let answer = waiting.await.unwrap().unwrap();
    let answer: ApprovalMessages = answer.json().await.unwrap();
    assert_eq!(answer.messages, []);
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn a_new_approval_ends_the_one_before() {
    let server = TestServer::start().await;
    let (user, laptop) = with_vault(&server).await;
    let desktop = user.device(DeviceState::Approved).await;
    let new = user.device(DeviceState::Waiting).await;
    let id = new.id;
    let (old, other) = (as_device(&server, &laptop), as_device(&server, &desktop));
    let new = as_device(&server, &new);
    new.begin().await.unwrap();
    new.message(id, 1, "one").await.unwrap();
    old.message(id, 2, "two").await.unwrap();

    new.begin().await.unwrap();
    assert_eq!(old.approve(id).await, Err(NOT_FOUND));
    assert_eq!(old.messages(id, 2).await, Err(NOT_FOUND));
    new.message(id, 1, "again").await.unwrap();
    // It still answers the messages of the one before.
    let stale = (StatusCode::CONFLICT, ErrorCode::Stale);
    assert_eq!(old.message(id, 4, "four").await, Err(stale));
    assert_eq!(other.messages(id, 0).await, Ok(vec![new.sent(1, "again")]));
    other.message(id, 2, "two").await.unwrap();
    assert_eq!(old.messages(id, 0).await, Err(TAKEN));

    new.end(id).await.unwrap();
    assert_eq!(other.approve(id).await, Err(NOT_FOUND));
    assert_eq!(new.vault().await, Err(NOT_APPROVED));
}

/// The request to end it can arrive late.
#[tokio::test]
#[ignore = "needs Docker"]
async fn ending_an_approval_leaves_the_next_one_alone() {
    let server = TestServer::start().await;
    let (user, laptop) = with_vault(&server).await;
    let new = user.device(DeviceState::Waiting).await;
    let id = new.id;
    let (old, new) = (as_device(&server, &laptop), as_device(&server, &new));
    let first = new.begin().await.unwrap();
    let second = new.begin().await.unwrap();
    new.message(id, 1, "one").await.unwrap();

    for device in [&new, &old] {
        assert_eq!(device.end_one(id, first).await, Err(NOT_FOUND));
        assert_eq!(device.messages(id, 0).await, Ok(vec![new.sent(1, "one")]));
    }
    old.end_one(id, second).await.unwrap();
    assert_eq!(new.messages(id, 0).await, Err(NOT_FOUND));
}

/// The new device has begun another one while the message was on its way.
#[tokio::test]
#[ignore = "needs Docker"]
async fn late_messages_and_approvals_leave_the_next_approval_alone() {
    let server = TestServer::start().await;
    let (user, laptop) = with_vault(&server).await;
    let desktop = user.device(DeviceState::Approved).await;
    let new = user.device(DeviceState::Waiting).await;
    let id = new.id;
    let (old, other) = (as_device(&server, &laptop), as_device(&server, &desktop));
    let new = as_device(&server, &new);
    let first = new.begin().await.unwrap();
    new.message(id, 1, "one").await.unwrap();
    let second = new.begin().await.unwrap();

    assert_eq!(new.message_to(id, first, 1, "one").await, Err(NOT_FOUND));
    new.message_to(id, second, 1, "one").await.unwrap();
    assert_eq!(old.message_to(id, first, 2, "two").await, Err(NOT_FOUND));
    // Nobody has answered it, so another device can.
    other.message_to(id, second, 2, "two").await.unwrap();
    assert_eq!(other.approve_in(id, first).await, Err(NOT_FOUND));
    assert_eq!(new.vault().await, Err(NOT_APPROVED));
    other.approve_in(id, second).await.unwrap();
    new.vault().await.unwrap();
}

/// Such as one that was locked when the new device began to wait.
#[tokio::test]
#[ignore = "needs Docker"]
async fn a_device_that_connects_learns_of_the_open_approvals() {
    let server = TestServer::start().await;
    let (user, laptop) = with_vault(&server).await;
    let desktop = user.device(DeviceState::Approved).await;
    let [new, taken, expired] = [
        user.device(DeviceState::Waiting).await,
        user.device(DeviceState::Waiting).await,
        user.device(DeviceState::Waiting).await,
    ];
    as_device(&server, &expired).begin().await.unwrap();
    execute(
        &server,
        "UPDATE approvals SET started_at = now() - interval '11 minutes'",
    )
    .await;
    // Knows of its own.
    as_device(&server, &laptop).begin().await.unwrap();
    for device in [&new, &taken] {
        let id = device.id;
        as_device(&server, device).begin().await.unwrap();
        as_device(&server, device)
            .message(id, 1, "one")
            .await
            .unwrap();
    }
    let desktop = as_device(&server, &desktop);
    desktop.message(taken.id, 2, "two").await.unwrap();

    let mut events = laptop.events(&server).await;
    as_device(&server, &new).end(new.id).await.unwrap();
    let approval = Event::Approval { device: new.id };
    // That it waits, and then that it has given up.
    for _ in 0..2 {
        assert_eq!(events.next().await, Some(approval.clone()));
    }
}

/// The user has confirmed the number on the other device, but not on the new one.
#[tokio::test]
#[ignore = "needs Docker"]
async fn a_new_device_that_gives_up_has_no_access() {
    let server = TestServer::start().await;
    let (user, laptop) = with_vault(&server).await;
    let new = user.device(DeviceState::Waiting).await;
    let id = new.id;
    let (old, device) = (as_device(&server, &laptop), as_device(&server, &new));
    device.begin().await.unwrap();
    device.message(id, 1, "one").await.unwrap();
    old.message(id, 2, "two").await.unwrap();
    old.approve(id).await.unwrap();
    device.vault().await.unwrap();
    let mut events = new.events(&server).await;

    device.end(id).await.unwrap();
    assert_eq!(device.vault().await, Err(NOT_APPROVED));
    assert_eq!(events.next().await, None);
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn an_approval_expires_after_10_minutes() {
    let mut server = TestServer::start().await;
    let (user, laptop) = with_vault(&server).await;
    let new = user.device(DeviceState::Waiting).await;
    let id = new.id;
    as_device(&server, &new).begin().await.unwrap();
    as_device(&server, &new)
        .message(id, 1, "one")
        .await
        .unwrap();
    as_device(&server, &laptop)
        .message(id, 2, "two")
        .await
        .unwrap();
    let started = |ago| format!("UPDATE approvals SET started_at = now() - interval '{ago}'");

    execute(&server, &started("9 minutes 50 seconds")).await;
    let messages = as_device(&server, &new).messages(id, 0).await;
    assert_eq!(messages.unwrap().len(), 2);

    execute(&server, &started("10 minutes 1 second")).await;
    let expired = (StatusCode::GONE, ErrorCode::Expired);
    let old = as_device(&server, &laptop);
    assert_eq!(old.approve(id).await, Err(expired));
    assert_eq!(old.messages(id, 0).await, Err(expired));
    let device = as_device(&server, &new);
    assert_eq!(device.messages(id, 0).await, Err(expired));
    assert_eq!(device.message(id, 3, "three").await, Err(expired));
    assert_eq!(device.vault().await, Err(NOT_APPROVED));

    device.begin().await.unwrap();
    device.message(id, 1, "again").await.unwrap();
    assert_eq!(old.messages(id, 0).await, Ok(vec![device.sent(1, "again")]));

    execute(&server, &started("10 minutes 1 second")).await;
    server.restart().await;
    timeout(Duration::from_secs(10), async {
        while as_device(&server, &new).messages(id, 0).await != Err(NOT_FOUND) {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the approval is deleted");
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn an_approved_device_without_the_key_can_be_approved_again() {
    let server = TestServer::start().await;
    let (user, laptop) = with_vault(&server).await;
    let desktop = user.device(DeviceState::Approved).await;
    let id = desktop.id;
    let (old, again) = (as_device(&server, &laptop), as_device(&server, &desktop));
    again.begin().await.unwrap();
    again.message(id, 1, "one").await.unwrap();
    assert_eq!(again.approve(id).await, Err(NOT_FOUND));
    old.message(id, 2, "two").await.unwrap();
    // Although it is approved, it cannot approve itself.
    assert_eq!(again.approve(id).await, Err(NOT_FOUND));
    old.approve(id).await.unwrap();
    assert_eq!(again.messages(id, 1).await, Ok(vec![old.sent(2, "two")]));
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn limits_the_messages_of_an_approval() {
    let server = TestServer::start().await;
    let (user, _) = with_vault(&server).await;
    let new = user.device(DeviceState::Waiting).await;
    let id = new.id;
    let new = as_device(&server, &new);
    new.begin().await.unwrap();
    for sequence in 1..=8 {
        new.message(id, sequence, "text").await.unwrap();
    }
    let invalid = (StatusCode::BAD_REQUEST, ErrorCode::InvalidRequest);
    for sequence in [0, 9, u32::MAX] {
        assert_eq!(new.message(id, sequence, "text").await, Err(invalid));
    }
    // In the name of another device.
    let mut message = new.sent(8, "text");
    message.sender = DeviceId([7; 16]);
    let approval = new.current(id).await;
    let path = format!("/approvals/{id}/messages?approval={approval}");
    let answer = new
        .credentials
        .send(&server, Method::POST, &path, Some(&message))
        .await;
    assert_eq!(answer, Err(invalid));
    let answer = new
        .send(Method::GET, &format!("/approvals/{id}?after=x"))
        .await;
    assert_eq!(answer, Err(invalid));
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn users_neither_see_nor_change_the_devices_of_others() {
    let server = TestServer::start().await;
    let (alice, laptop) = with_vault(&server).await;
    let new = alice.device(DeviceState::Waiting).await;
    let id = new.id;
    let (bob, foreign) = with_vault(&server).await;
    // Even with the same ID of the Vault.
    execute(
        &server,
        &format!(
            "UPDATE vaults SET vault_id = '\\x{0}';
             UPDATE devices SET vault_id = '\\x{0}' WHERE vault_id IS NOT NULL",
            bob.vault
        ),
    )
    .await;
    let foreign = as_device(&server, &foreign);
    let new = as_device(&server, &new);
    new.begin().await.unwrap();
    new.message(id, 1, "one").await.unwrap();

    assert_eq!(foreign.devices().await.unwrap().len(), 1);
    let removal = notice(foreign.credentials.id, "bob");
    assert_eq!(foreign.remove(laptop.id, &removal).await, Err(NOT_FOUND));
    assert_eq!(foreign.messages(id, 0).await, Err(NOT_FOUND));
    assert_eq!(foreign.message(id, 2, "bob").await, Err(NOT_FOUND));
    assert_eq!(foreign.approve(id).await, Err(NOT_FOUND));
    assert_eq!(foreign.end(id).await, Err(NOT_FOUND));

    let old = as_device(&server, &laptop);
    assert_eq!(old.messages(id, 0).await, Ok(vec![new.sent(1, "one")]));
    assert_eq!(old.own().await.unwrap().state, DeviceState::Approved);
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn a_connected_device_counts_as_seen() {
    let server = TestServer::start().await;
    let (user, laptop) = with_vault(&server).await;
    let desktop = user.device(DeviceState::Approved).await;
    let _events = desktop.events(&server).await;
    let long_ago = "UPDATE devices SET last_seen = now() - interval '1 hour'";
    execute(&server, long_ago).await;

    timeout(Duration::from_secs(20), async {
        loop {
            let devices = as_device(&server, &laptop).devices().await.unwrap();
            let desktop = devices.iter().find(|info| info.id == desktop.id).unwrap();
            if desktop.last_seen.elapsed().unwrap() < Duration::from_secs(60) {
                break;
            }
            sleep(Duration::from_millis(500)).await;
        }
    })
    .await
    .expect("the device is seen");
}
