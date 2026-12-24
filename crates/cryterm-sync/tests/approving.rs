//! Device Approvals between a new device and one with the Vault, over a real Sync
//! Server. All tests need the Postgres from `compose.yaml`; `just test-e2e` runs them.

use std::time::{Duration, Instant};

use cryterm_sync::{
    ApprovalQuestion, ApprovalRequest, EndOfApproval, JoinQuestion, approve, is_open, join,
};
use cryterm_sync_testing::{NewTestDevice, TestDevice, TestProvider, TestServer};
use cryterm_vault::JoinedKey;
use tokio::{
    sync::oneshot,
    task::JoinHandle,
    time::{sleep, timeout},
};

/// How long the other device may need to learn something.
const SOON: Duration = Duration::from_secs(5);

/// One side of an approval that is under way.
struct Side<Q, T> {
    question: oneshot::Receiver<Q>,
    answer: Option<oneshot::Sender<bool>>,
    result: JoinHandle<Result<T, EndOfApproval>>,
}

impl<Q, T> Side<Q, T> {
    async fn question(&mut self) -> Q {
        let question = timeout(SOON, &mut self.question).await;
        question.expect("it comes soon").expect("it comes")
    }

    fn answer(&mut self, is_the_same: bool) {
        let answer = self.answer.take().expect("it is the first");
        answer.send(is_the_same).expect("somebody waits for it");
    }

    async fn result(self) -> Result<T, EndOfApproval> {
        let result = timeout(SOON, self.result).await;
        result.expect("it ends soon").unwrap()
    }
}

fn joining(device: &NewTestDevice) -> Side<JoinQuestion, JoinedKey> {
    let (question, asked) = oneshot::channel();
    let (answer, answered) = oneshot::channel();
    Side {
        question: asked,
        answer: Some(answer),
        result: tokio::spawn(join(device.join.clone(), question, answered)),
    }
}

fn approving(device: &TestDevice, new: &NewTestDevice) -> Side<ApprovalQuestion, ()> {
    let (question, asked) = oneshot::channel();
    let (answer, answered) = oneshot::channel();
    let request = ApprovalRequest {
        device: new.join.keys.id,
    };
    Side {
        question: asked,
        answer: Some(answer),
        result: tokio::spawn(approve(device.access(), request, question, answered)),
    }
}

async fn server() -> (TestProvider, TestServer) {
    let provider = TestProvider::start().await;
    provider.sign_in_as("alice");
    let server = TestServer::start_with(&provider).await;
    (provider, server)
}

/// Waits until the device knows of the new one, and that nobody has answered it.
async fn learns_of(device: &mut TestDevice, new: &NewTestDevice) {
    let open = async {
        loop {
            let request = device.requests.recv().await.expect("the sync runs");
            if is_open(device.access(), request).await {
                break request;
            }
        }
    };
    let request = timeout(SOON, open).await.expect("it learns of it");
    assert_eq!(request.device, new.join.keys.id);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_new_device_gets_the_vault_once_both_have_confirmed() {
    let (_provider, server) = server().await;
    let mut first = TestDevice::first(&server).await;
    let id = first.with_vault(|vault| vault.id());
    for new_device_confirms_first in [true, false] {
        let new = NewTestDevice::sign_in(&server).await;
        let mut joining = joining(&new);
        learns_of(&mut first, &new).await;
        let mut approving = approving(&first, &new);
        let question = joining.question().await;
        let asked = approving.question().await;
        assert_eq!(asked.number, question.number);
        assert_eq!(asked.device_name, new.join.device_name);
        assert_eq!(question.vault, id);

        // The connections are made anew without anyone noticing.
        new.cut_connections();
        server.cut_connections();
        if new_device_confirms_first {
            joining.answer(true);
            sleep(Duration::from_millis(300)).await;
            assert!(!joining.result.is_finished());
            assert!(!new.has_access().await);
            server.swallow_next_answer();
            approving.answer(true);
            approving.result().await.unwrap();
        } else {
            approving.answer(true);
            approving.result().await.unwrap();
            sleep(Duration::from_millis(300)).await;
            assert!(!joining.result.is_finished());
            joining.answer(true);
        }
        let key = joining.result().await.unwrap();
        let second = new.has_joined(key).await;
        first.wait_until_equal(&second).await;
    }
    assert_eq!(first.contents().devices.len(), 3);
}

/// Whoever ends it and however, the new device has no access, and the other side
/// learns of it at once.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn an_approval_that_ends_gives_no_access() {
    let (_provider, server) = server().await;
    let first = TestDevice::first(&server).await;
    let new = NewTestDevice::sign_in(&server).await;
    let there = Some(EndOfApproval::DeclinedThere);
    let here = Some(EndOfApproval::Declined);

    let begin = async || {
        let mut joining = joining(&new);
        sleep(Duration::from_millis(200)).await;
        let mut approving = approving(&first, &new);
        joining.question().await;
        approving.question().await;
        (joining, approving)
    };
    let (mut joining, approving) = begin().await;
    joining.answer(false);
    assert_eq!(joining.result().await.err(), here);
    assert_eq!(approving.result().await.err(), there);
    assert!(!new.has_access().await);

    let (joining, mut approving) = begin().await;
    approving.answer(false);
    assert_eq!(approving.result().await.err(), here);
    assert_eq!(joining.result().await.err(), there);
    assert!(!new.has_access().await);

    // The other device has confirmed already.
    let (mut joining, mut approving) = begin().await;
    approving.answer(true);
    approving.result().await.unwrap();
    assert!(new.has_access().await);
    joining.answer(false);
    assert_eq!(joining.result().await.err(), here);
    let ended = Instant::now();
    while new.has_access().await {
        assert!(ended.elapsed() < SOON);
        sleep(Duration::from_millis(20)).await;
    }

    // Such as when one of them locks.
    let (joining, approving) = begin().await;
    joining.result.abort();
    assert_eq!(approving.result().await.err(), there);
    let (joining, approving) = begin().await;
    approving.result.abort();
    assert_eq!(joining.result().await.err(), there);
    assert!(!new.has_access().await);

    let (joining, approving) = begin().await;
    server.let_approvals_expire().await;
    // Both look again as soon as the connection has gone.
    server.cut_connections();
    let expired = Some(EndOfApproval::Expired);
    assert_eq!(joining.result().await.err(), expired);
    assert_eq!(approving.result().await.err(), expired);
    assert!(!new.has_access().await);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn exactly_one_of_two_devices_answers() {
    let (_provider, server) = server().await;
    let mut first = TestDevice::first(&server).await;
    let mut second = TestDevice::another(&first).await;
    let new = NewTestDevice::sign_in(&server).await;
    let mut joining = joining(&new);
    learns_of(&mut first, &new).await;
    learns_of(&mut second, &new).await;

    let sides = [approving(&first, &new), approving(&second, &new)];
    let number = joining.question().await.number;
    let mut answered = 0;
    for mut side in sides {
        match timeout(SOON, &mut side.question).await.unwrap() {
            Ok(question) => {
                assert_eq!(question.number, number);
                answered += 1;
            }
            Err(_) => assert_eq!(side.result().await, Err(EndOfApproval::Taken)),
        }
    }
    assert_eq!(answered, 1);
    let request = ApprovalRequest {
        device: new.join.keys.id,
    };
    assert!(!is_open(first.access(), request).await);
    assert!(!is_open(second.access(), request).await);
}

/// The server is between the devices with a Vault and a new device of its own.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_malicious_server_makes_the_numbers_differ() {
    let (_provider, server) = server().await;
    let (_evil_provider, evil_server) = self::server().await;
    let first = TestDevice::first(&server).await;
    let evil_first = TestDevice::first(&evil_server).await;
    let new = NewTestDevice::sign_in(&evil_server).await;
    let evil_new = NewTestDevice::sign_in(&server).await;

    let (mut victim, mut evil_joining) = (joining(&new), joining(&evil_new));
    sleep(Duration::from_millis(200)).await;
    let mut evil_approving = approving(&evil_first, &new);
    let mut approving = approving(&first, &evil_new);
    let shown_there = approving.question().await.number;
    assert_ne!(victim.question().await.number, shown_there);

    evil_approving.question().await;
    evil_approving.answer(true);
    evil_joining.question().await;
    evil_joining.answer(true);
    victim.answer(false);
    approving.answer(false);
    assert_eq!(victim.result().await.err(), Some(EndOfApproval::Declined));
    assert!(approving.result().await.is_err());
    assert!(evil_joining.result().await.is_err());
    assert!(!evil_new.has_access().await);
}
