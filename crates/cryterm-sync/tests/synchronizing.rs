//! Several devices with a Vault each against a real Sync Server. All tests need
//! the Postgres from `compose.yaml`; `just test-e2e` runs them.

use std::time::{Duration, Instant};

use cryterm_sync::{Connection, Method, Stopped, SyncStatus, Unreachable};
use cryterm_sync_protocol::{Pushed, ServerAddress};
use cryterm_sync_testing::{TestDevice, TestProvider, TestServer};
use cryterm_vault::{Contents, EntryValue, Host, HostId, HostLogin, HostValue, Login, Protection};
use tokio::time::{sleep, timeout};

async fn server() -> (TestProvider, TestServer) {
    let provider = TestProvider::start().await;
    provider.sign_in_as("alice");
    let server = TestServer::start_with(&provider).await;
    (provider, server)
}

fn host(name: &str) -> Host {
    Host {
        id: HostId::random(),
        name: name.to_owned(),
        address: format!("{name}.example"),
        port: 22,
        login: HostLogin::Own(Login {
            user: "bosun".to_owned(),
            key: None,
            password: None,
        }),
        forwarded_keys: Vec::new(),
        group: None,
        tags: Vec::new(),
        notes: String::new(),
        jump_host: None,
        last_used: None,
        deleted_at: None,
    }
}

fn names(contents: &Contents) -> Vec<&str> {
    let mut names: Vec<_> = contents.hosts.iter().map(|it| it.name.as_str()).collect();
    names.sort();
    names
}

/// How often this device has sent the Vault.
fn pushes(device: &TestDevice) -> u64 {
    let own = device.with_vault(|vault| match vault.protection() {
        Protection::SignIn { device, .. } => device,
        Protection::Password => panic!("the vault is synced"),
    });
    let devices = device.contents().devices;
    devices.iter().find(|it| it.id == own).unwrap().pushes
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_change_appears_on_the_other_device_within_two_seconds() {
    let (_provider, server) = server().await;
    let mut first = TestDevice::first(&server).await;
    let mut second = TestDevice::another(&first).await;
    first.wait_until_equal(&second).await;
    assert_eq!(first.contents().devices.len(), 2);

    for (from, to, name) in [
        (&first, &second, "gatehouse"),
        (&second, &first, "boathouse"),
    ] {
        let started = Instant::now();
        from.change(|contents| contents.hosts.push(host(name)));
        while !names(&to.contents()).contains(&name) {
            assert!(started.elapsed() < Duration::from_secs(2));
            sleep(Duration::from_millis(10)).await;
        }
    }
    first.wait_until_equal(&second).await;
    first.wait_until_up_to_date().await;
    second.wait_until_up_to_date().await;

    // After that there is silence.
    let before = (first.contents(), second.contents());
    sleep(Duration::from_secs(2)).await;
    assert!((first.contents(), second.contents()) == before);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn many_changes_in_a_row_are_sent_once() {
    let (_provider, server) = server().await;
    let first = TestDevice::first(&server).await;
    let second = TestDevice::another(&first).await;
    first.wait_until_equal(&second).await;
    let before = pushes(&first);
    for number in 0..100 {
        first.change(|contents| contents.hosts.push(host(&format!("host-{number}"))));
    }
    first.wait_until_equal(&second).await;
    assert_eq!(second.contents().hosts.len(), 100);
    assert_eq!(pushes(&first), before + 1);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn news_from_another_device_does_not_hasten_sending() {
    let (_provider, server) = server().await;
    let first = TestDevice::first(&server).await;
    let second = TestDevice::another(&first).await;
    first.wait_until_equal(&second).await;
    let before = pushes(&first);
    second.change(|contents| contents.hosts.push(host("boathouse")));
    let started = Instant::now();
    let mut typed = 0;
    while !names(&first.contents()).contains(&"boathouse") {
        assert!(started.elapsed() < Duration::from_secs(10));
        first.change(|contents| contents.hosts.push(host(&format!("host-{typed}"))));
        typed += 1;
        sleep(Duration::from_millis(20)).await;
    }
    sleep(Duration::from_millis(100)).await;
    first.change(|contents| contents.hosts.push(host("gatehouse")));
    first.wait_until_equal(&second).await;
    assert_eq!(pushes(&first), before + 1);
}

/// Both send at the same moment, so one of them builds on a state that is no
/// longer the latest.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn changes_at_the_same_moment_all_arrive() {
    let (_provider, server) = server().await;
    let first = TestDevice::first(&server).await;
    first.change(|contents| contents.hosts.push(host("gatehouse")));
    let second = TestDevice::another(&first).await;
    first.wait_until_equal(&second).await;

    for (device, port) in [(&first, 2022), (&second, 2222)] {
        device.change(|contents| {
            contents.hosts[0].port = port;
            contents.hosts.push(host(&format!("host-{port}")));
        });
    }
    first.wait_until_equal(&second).await;
    let contents = first.contents();
    assert_eq!(names(&contents), ["gatehouse", "host-2022", "host-2222"]);
    let [conflict] = contents.conflicts.as_slice() else {
        panic!("one conflict: {}", contents.conflicts.len());
    };
    let gatehouse = contents.hosts.iter().find(|it| it.name == "gatehouse");
    let EntryValue::Host(_, HostValue::Port(other)) = conflict.other else {
        panic!("the conflict is about the port");
    };
    let mut ports = [gatehouse.unwrap().port, other];
    ports.sort();
    assert_eq!(ports, [2022, 2222]);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn what_changes_offline_arrives_afterwards() {
    let (_provider, server) = server().await;
    let mut first = TestDevice::first(&server).await;
    let second = TestDevice::another(&first).await;
    first.wait_until_equal(&second).await;

    first.go_offline().await;
    let is_offline = |status: &SyncStatus| matches!(status, SyncStatus::Offline { .. });
    let since = *first.status.wait_for(is_offline).await.unwrap();
    first.change(|contents| contents.hosts.push(host("gatehouse")));
    second.change(|contents| contents.hosts.push(host("boathouse")));
    // It has tried again by then, but is offline since the same time.
    sleep(Duration::from_secs(2)).await;
    assert_eq!(*first.status.borrow(), since);
    assert_eq!(names(&first.contents()), ["gatehouse"]);

    first.go_online().await;
    first.wait_until_equal(&second).await;
    assert_eq!(names(&first.contents()), ["boathouse", "gatehouse"]);
    first.wait_until_up_to_date().await;
}

/// The user changes the same field again before the device gets to know that the first
/// change has arrived.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_lost_answer_makes_no_conflict() {
    let (_provider, server) = server().await;
    let mut first = TestDevice::before_first_contact(&server).await;
    first.change(|contents| contents.hosts.push(host("gatehouse")));
    server.swallow_next_answer();
    first.start();
    first.wait_until_up_to_date().await;
    let second = TestDevice::another(&first).await;
    first.wait_until_equal(&second).await;

    let port = |device: &TestDevice| device.contents().hosts[0].port;
    server.swallow_next_answer();
    first.change(|contents| contents.hosts[0].port = 2022);
    while port(&second) != 2022 {
        sleep(Duration::from_millis(5)).await;
    }
    let is_sent = |contents: Contents| contents.sync.unwrap().sent.is_some();
    assert!(is_sent(first.contents()), "the answer was lost");
    first.change(|contents| contents.hosts[0].port = 2222);
    first.wait_until_equal(&second).await;
    let contents = second.contents();
    assert_eq!(contents.hosts[0].port, 2222);
    assert!(contents.conflicts.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn does_not_replace_what_it_cannot_read() {
    let (_provider, server) = server().await;
    let mut device = TestDevice::first(&server).await;
    device.change(|contents| contents.hosts.push(host("gatehouse")));
    device.wait_until_up_to_date().await;
    let before = pushes(&device);
    // The version comes first.
    for (position, is_newer) in [(0, true), (100, false)] {
        device.crash().await;
        server.flip_byte_of_vaults(position).await;
        device.start();
        if is_newer {
            assert_eq!(device.stopped().await, Stopped::UpdateApp);
        } else {
            let has_problem = |status: &SyncStatus| {
                let reason = Unreachable::ServerProblem;
                matches!(status, SyncStatus::Offline { reason: why, .. } if *why == reason)
            };
            device.status.wait_for(has_problem).await.unwrap();
        }
        device.change(|contents| contents.hosts[0].port += 1);
        sleep(Duration::from_secs(1)).await;
        assert_eq!(pushes(&device), before);
        server.flip_byte_of_vaults(position).await;
    }
    device.crash().await;
    device.start();
    device.wait_until_up_to_date().await;
    assert_eq!(pushes(&device), before + 1);
    let second = TestDevice::another(&device).await;
    assert_eq!(second.contents().hosts[0].port, 24);
}

/// The devices have been offline since different moments, and come back in every order.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn an_old_backup_of_the_server_costs_nothing() {
    let (_provider, mut server) = server().await;
    let first = TestDevice::first(&server).await;
    first.change(|contents| contents.hosts.push(host("gatehouse")));
    let second = TestDevice::another(&first).await;
    let third = TestDevice::another(&second).await;
    let mut devices = [first, second, third];
    let mut expected = vec!["gatehouse".to_owned()];
    for (round, order) in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ]
    .into_iter()
    .enumerate()
    {
        for other in &devices[1..] {
            devices[0].wait_until_equal(other).await;
        }
        let backup = server.snapshot().await;
        let port = 2000 + round as u16;
        let mut add = |device: &TestDevice, name: String| {
            device.change(|contents| contents.hosts.push(host(&name)));
            expected.push(name);
        };
        for (number, latest) in [(0, 2), (1, 1)] {
            add(&devices[number], format!("host-{round}-{number}"));
            devices[number].change(|contents| contents.hosts[0].port = port + 100);
            devices[0].wait_until_equal(&devices[latest]).await;
            devices[latest].go_offline().await;
        }
        devices[0].change(|contents| contents.hosts[0].port = port);
        devices[0].wait_until_up_to_date().await;
        devices[0].go_offline().await;
        server.roll_back_to(&backup).await;
        // One that nobody else has seen.
        add(&devices[order[2]], format!("host-{round}-offline"));

        for number in order {
            devices[number].go_online().await;
            // Would otherwise wait longer and longer before it connects again.
            devices[number].crash().await;
            devices[number].start();
            devices[number].wait_until_up_to_date().await;
        }
        for other in &devices[1..] {
            devices[0].wait_until_equal(other).await;
        }
        let contents = devices[0].contents();
        expected.sort();
        assert_eq!(names(&contents), expected, "{order:?}");
        assert_eq!(contents.hosts[0].port, port, "{order:?}");
        assert!(contents.conflicts.is_empty(), "{order:?}");
    }
}

/// Such as by a reverse proxy that ends every connection after a while.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn comes_back_at_once_if_a_connection_that_works_is_cut() {
    let (_provider, server) = server().await;
    let mut device = TestDevice::first(&server).await;
    for _ in 0..3 {
        sleep(Duration::from_secs(11)).await;
        server.cut_connections();
        let is_offline = |status: &SyncStatus| matches!(status, SyncStatus::Offline { .. });
        device.status.wait_for(is_offline).await.unwrap();
        let cut = Instant::now();
        device.wait_until_up_to_date().await;
        assert!(cut.elapsed() < Duration::from_millis(1500));
    }
}

/// Such as by a proxy that is not made for connections that stay open.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn waits_longer_if_every_connection_is_cut_at_once() {
    let (_provider, server) = server().await;
    let mut device = TestDevice::first(&server).await;
    let mut pause = Duration::ZERO;
    for _ in 0..4 {
        server.cut_connections();
        let is_offline = |status: &SyncStatus| matches!(status, SyncStatus::Offline { .. });
        device.status.wait_for(is_offline).await.unwrap();
        let cut = Instant::now();
        device.wait_until_up_to_date().await;
        pause = cut.elapsed();
    }
    assert!(pause > Duration::from_secs(3));
}

/// The connections from before are dead then, and nobody tells the device.
#[tokio::test]
#[ignore = "needs Docker"]
async fn connects_anew_once_the_computer_has_slept() {
    let (_provider, server) = server().await;
    let first = TestDevice::first(&server).await;
    let second = TestDevice::another(&first).await;
    second.stop_answers();
    // Longer than any pause without a sleep. Nothing goes on in the runtime meanwhile.
    std::thread::sleep(Duration::from_secs(16));
    second.answer_again();
    first.change(|contents| contents.hosts.push(host("gatehouse")));
    let equal = first.wait_until_equal(&second);
    timeout(Duration::from_secs(8), equal)
        .await
        .expect("it notices");
}

/// Whether the app crashes before the Vault is on the Sync Server, or before it
/// gets to know that it is. What the user has changed since counts.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn turning_the_sync_on_goes_on_after_a_crash() {
    for was_created in [false, true] {
        let (_provider, server) = server().await;
        let mut device = TestDevice::before_first_contact(&server).await;
        device.change(|contents| contents.hosts = vec![host("gatehouse"), host("boathouse")]);
        device.crash().await;
        if was_created {
            let upload = device.with_vault(|vault| vault.prepare_upload().unwrap());
            let connection = connect(&device);
            let _: Pushed = connection
                .send(Method::POST, "/vault", Some(&upload))
                .await
                .unwrap();
        }
        device.crash().await;
        device.change(|contents| {
            contents.hosts[0].port = 2022;
            contents.purge_host(contents.hosts[1].id);
        });
        device.start();
        device.wait_until_up_to_date().await;
        let second = TestDevice::another(&device).await;
        second.wait_until_equal(&device).await;
        let contents = second.contents();
        assert_eq!(names(&contents), ["gatehouse"]);
        assert_eq!(contents.hosts[0].port, 2022);
        assert!(contents.conflicts.is_empty());
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_crash_at_any_moment_loses_nothing() {
    let (_provider, server) = server().await;
    let mut first = TestDevice::first(&server).await;
    let second = TestDevice::another(&first).await;
    first.wait_until_equal(&second).await;
    // Sending begins after 500 ms.
    for delay in [0, 500, 502, 505, 510, 515, 520, 530, 540, 560, 600] {
        let name = format!("host-{delay}");
        first.change(|contents| contents.hosts.push(host(&name)));
        sleep(Duration::from_millis(delay)).await;
        first.crash().await;
        assert!(names(&first.contents()).contains(&name.as_str()));
        first.start();
    }
    first.wait_until_equal(&second).await;
    assert_eq!(second.contents().hosts.len(), 11);
    assert!(second.contents().conflicts.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn only_one_of_two_first_devices_creates_the_vault() {
    let (_provider, server) = server().await;
    let mut devices = [
        TestDevice::before_first_contact(&server).await,
        TestDevice::before_first_contact(&server).await,
    ];
    for device in &mut devices {
        device.start();
    }
    let [one, other] = &mut devices;
    tokio::select! {
        reason = one.stopped() => {
            assert_eq!(reason, Stopped::NeedsApproval);
            other.wait_until_up_to_date().await;
        }
        reason = other.stopped() => {
            assert_eq!(reason, Stopped::NeedsApproval);
            one.wait_until_up_to_date().await;
        }
    }
}

/// With what the Vault knows about its server.
fn connect(device: &TestDevice) -> Connection {
    let (server, token): (ServerAddress, _) = device.with_vault(|vault| {
        let Protection::SignIn { server, .. } = vault.protection() else {
            panic!("the vault is synced");
        };
        let sync = vault.contents().sync.as_ref().unwrap();
        (server, sync.token.clone())
    });
    Connection::new(server, token).unwrap()
}
