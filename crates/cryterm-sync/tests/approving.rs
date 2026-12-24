//! Device Approvals between a new device and one with the Vault, over a real Sync
//! Server. All tests need the Postgres from `compose.yaml`; `just test-e2e` runs them.

use std::time::{Duration, Instant};

use cryterm_sync::{EndOfApproval, is_open};
use cryterm_sync_testing::{NewTestDevice, TestDevice, TestProvider, TestServer};
use tokio::time::sleep;

async fn server() -> (TestProvider, TestServer) {
    let provider = TestProvider::start().await;
    provider.sign_in_as("alice");
    let server = TestServer::start_with(&provider).await;
    (provider, server)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_new_device_gets_the_vault_once_both_have_confirmed() {
    let (_provider, server) = server().await;
    let mut first = TestDevice::first(&server).await;
    let id = first.with_vault(|vault| vault.id());
    for new_device_confirms_first in [true, false] {
        let new = NewTestDevice::sign_in(&server).await;
        let mut joining = new.join();
        let request = first.request().await;
        assert_eq!(request.device, new.join.keys.id);
        // The other device replies before the same message comes again.
        server.swallow_next_answer();
        new.swallow_next_answer();
        let mut approving = first.approve(request);
        let question = joining.question().await.unwrap();
        let asked = approving.question().await.unwrap();
        assert_eq!(asked.number, question.number);
        assert_eq!(asked.device_name, new.join.device_name);
        assert_eq!(question.vault, id);

        // The connections are made anew without anyone noticing.
        new.cut_connections();
        server.cut_connections();
        let key = if new_device_confirms_first {
            joining.answer(true);
            sleep(Duration::from_millis(300)).await;
            assert!(!joining.result.is_finished());
            assert!(!new.has_access().await);
            // The new device has the key before the other one can approve it.
            server.swallow_next_answer();
            approving.answer(true);
            let key = joining.result().await.unwrap();
            assert!(new.has_access().await);
            approving.result().await.unwrap();
            key
        } else {
            approving.answer(true);
            approving.result().await.unwrap();
            sleep(Duration::from_millis(300)).await;
            assert!(!joining.result.is_finished());
            joining.answer(true);
            joining.result().await.unwrap()
        };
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
    let mut first = TestDevice::first(&server).await;
    let new = NewTestDevice::sign_in(&server).await;
    let there = Some(EndOfApproval::DeclinedThere);
    let here = Some(EndOfApproval::Declined);

    let mut begin = async || {
        let mut joining = new.join();
        let request = first.request().await;
        let mut approving = first.approve(request);
        joining.question().await.unwrap();
        approving.question().await.unwrap();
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
        assert!(ended.elapsed() < Duration::from_secs(5));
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

/// The server learns of the end only when the new device has asked again.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn the_late_end_of_an_approval_leaves_the_next_one_alone() {
    let (_provider, server) = server().await;
    let mut first = TestDevice::first(&server).await;
    let new = NewTestDevice::sign_in(&server).await;
    for new_device_ends_it in [true, false] {
        let mut joining = new.join();
        let request = first.request().await;
        let mut approving = first.approve(request);
        joining.question().await.unwrap();
        approving.question().await.unwrap();
        if new_device_ends_it {
            new.go_offline();
        } else {
            first.go_offline();
        }
        joining.result.abort();
        approving.result.abort();
        // The first try fails, and the next comes after a second.
        sleep(Duration::from_millis(300)).await;
        new.go_online();
        first.go_online();

        let mut joining = new.join();
        let request = first.request().await;
        let mut approving = first.approve(request);
        joining.question().await.unwrap();
        approving.question().await.unwrap();
        sleep(Duration::from_millis(1500)).await;
        assert!(!joining.result.is_finished());
        assert!(!approving.result.is_finished());
        joining.answer(false);
        let there = Some(EndOfApproval::DeclinedThere);
        assert_eq!(approving.result().await.err(), there);
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn exactly_one_of_two_devices_answers() {
    let (_provider, server) = server().await;
    let mut first = TestDevice::first(&server).await;
    let mut second = TestDevice::another(&first).await;
    let new = NewTestDevice::sign_in(&server).await;
    let mut joining = new.join();
    let request = first.request().await;
    assert_eq!(second.request().await, request);

    let sides = [first.approve(request), second.approve(request)];
    let number = joining.question().await.unwrap().number;
    let mut answered = 0;
    let mut answering = None;
    for mut side in sides {
        match side.question().await {
            Some(question) => {
                assert_eq!(question.number, number);
                answered += 1;
                // Otherwise the approval ends with this side.
                answering = Some(side);
            }
            None => assert_eq!(side.result().await, Err(EndOfApproval::Taken)),
        }
    }
    assert_eq!(answered, 1);
    assert!(!is_open(first.access(), request).await);
    assert!(!is_open(second.access(), request).await);
    drop(answering);
}

/// The server is between the devices with a Vault and a new device of its own.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_malicious_server_makes_the_numbers_differ() {
    let (_provider, server) = server().await;
    let (_evil_provider, evil_server) = self::server().await;
    let mut first = TestDevice::first(&server).await;
    let mut evil_first = TestDevice::first(&evil_server).await;
    let new = NewTestDevice::sign_in(&evil_server).await;
    let evil_new = NewTestDevice::sign_in(&server).await;

    let (mut victim, mut evil_joining) = (new.join(), evil_new.join());
    let request = evil_first.request().await;
    let mut evil_approving = evil_first.approve(request);
    let request = first.request().await;
    let mut approving = first.approve(request);
    let shown_there = approving.question().await.unwrap().number;
    assert_ne!(victim.question().await.unwrap().number, shown_there);

    evil_approving.question().await.unwrap();
    evil_approving.answer(true);
    evil_joining.question().await.unwrap();
    evil_joining.answer(true);
    victim.answer(false);
    approving.answer(false);
    assert_eq!(victim.result().await.err(), Some(EndOfApproval::Declined));
    assert!(approving.result().await.is_err());
    assert!(evil_joining.result().await.is_err());
    assert!(!evil_new.has_access().await);
}
