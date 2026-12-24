//! Port forwards whose port opens on the Host, against russh's own server.

mod support;

use std::{
    future::pending,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use cryterm_ssh::{EndReason, FailureReason, ForwardEnd, ForwardRule, Stop};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    time::{sleep, timeout},
};

use support::forward_host::{
    Forward, Machine, echo, endpoint, free_port, numbers, options, serve, silent,
};

/// The port on the Host.
const PORT: u16 = 8080;

fn remote(destination: u16) -> ForwardRule {
    ForwardRule::Remote {
        bind: endpoint("127.0.0.1", PORT),
        destination: endpoint("localhost", destination),
    }
}

#[tokio::test]
async fn brings_connections_of_the_host_to_this_device() {
    let first = Machine::start("remote-first").await;
    let last = Machine::start("remote-last").await;
    for machines in [&[&last][..], &[&first, &last]] {
        let mut forward = Forward::running(options(machines, remote(echo().await))).await;
        // Hosts do not always name the address that was asked for.
        for address in ["127.0.0.1", "localhost", ""] {
            let host = last.session();
            let channel = host.channel_open_forwarded_tcpip(address, PORT.into(), "a", 1);
            let mut stream = channel.await.unwrap().into_stream();
            let question = numbers(0, 1024 * 1024);
            let mut answer = vec![0; question.len()];
            let (mut from, mut to) = tokio::io::split(&mut stream);
            let talking =
                async { tokio::join!(to.write_all(&question), from.read_exact(&mut answer)) };
            let (sent, received) = timeout(Duration::from_secs(20), talking).await.unwrap();
            sent.unwrap();
            received.unwrap();
            assert!(answer == question);
        }
        let activity = forward.shows("nobody", |activity| activity.open == 0).await;
        let total = 3 * 1024 * 1024;
        assert_eq!((activity.sent, activity.received), (total, total));

        forward.handle.stop();
        forward.ends(ForwardEnd::Stopped).await;
        let record = last.record();
        let opened = [
            format!("opens 127.0.0.1:{PORT}"),
            format!("closes 127.0.0.1:{PORT}"),
        ];
        assert_eq!(record[record.len() - 2..], opened);
    }
}

#[tokio::test]
async fn tells_that_the_host_does_not_open_the_port() {
    let machine = Machine::start_without_ports("remote-refused").await;
    let mut forward = Forward::start(options(&[&machine], remote(1)));
    forward.ends(ForwardEnd::RefusedByHost).await;
    let opens = format!("opens 127.0.0.1:{PORT}");
    assert_eq!(machine.record(), ["login".to_owned(), opens]);
}

#[tokio::test]
async fn turns_away_every_other_channel() {
    let machine = Machine::start("remote-other").await;
    let forward = Forward::running(options(&[&machine], remote(echo().await))).await;
    let host = machine.session();
    let port = u32::from(PORT);
    for other in [port + 1, 0, port + 0x1_0000] {
        let channel = host.channel_open_forwarded_tcpip("127.0.0.1", other, "a", 1);
        assert!(channel.await.is_err(), "{other}");
    }
    let accepted = [
        host.channel_open_session().await.is_ok(),
        host.channel_open_agent().await.is_ok(),
        host.channel_open_x11("a", 1).await.is_ok(),
        host.channel_open_direct_tcpip("127.0.0.1", port, "a", 1)
            .await
            .is_ok(),
        host.channel_open_direct_streamlocal("/a").await.is_ok(),
        host.channel_open_forwarded_streamlocal("/a").await.is_ok(),
    ];
    assert_eq!(accepted, [false; 6]);
    assert!(forward.handle.activity().last_failure.is_none());
}

#[tokio::test]
async fn goes_on_when_this_device_does_not_reach_the_destination() {
    let machine = Machine::start("remote-unreachable").await;
    let nobody = free_port().await;
    let forward = Forward::running(options(&[&machine], remote(nobody))).await;
    for _ in 0..2 {
        let host = machine.session();
        let channel = host.channel_open_forwarded_tcpip("127.0.0.1", PORT.into(), "a", 1);
        assert!(channel.await.is_err());
        let failure = forward.handle.activity().last_failure.unwrap();
        assert_eq!(failure.reason, FailureReason::UnreachableFromDevice);
        assert!(failure.destination == endpoint("localhost", nobody));
    }
}

#[tokio::test]
async fn turns_away_who_comes_when_there_is_no_more_room() {
    let machine = Machine::start("remote-many").await;
    let forward = Forward::running(options(&[&machine], remote(silent().await))).await;
    let host = machine.session();
    let connect = || host.channel_open_forwarded_tcpip("127.0.0.1", PORT.into(), "a", 1);
    let mut channels = Vec::new();
    for _ in 0..128 {
        channels.push(connect().await.unwrap());
    }
    assert_eq!(forward.handle.activity().open, 128);
    assert!(connect().await.is_err());
    let failure = forward.handle.activity().last_failure.unwrap();
    assert_eq!(failure.reason, FailureReason::TooManyConnections);

    channels.pop().unwrap().close().await.unwrap();
    forward.shows("room", |activity| activity.open == 127).await;
    connect().await.unwrap();
}

#[tokio::test]
async fn a_destination_that_stops_reading_holds_up_the_others_only_for_a_while() {
    let machine = Machine::start("remote-stuck").await;
    let is_first = AtomicBool::new(true);
    let destination = serve(move |mut stream| {
        let is_stuck = is_first.swap(false, Ordering::Relaxed);
        async move {
            if is_stuck {
                pending::<()>().await;
            }
            let (mut from, mut to) = stream.split();
            let _ = tokio::io::copy(&mut from, &mut to).await;
        }
    });
    let forward = Forward::running(options(&[&machine], remote(destination.await))).await;
    let host = machine.session();
    let connect = || host.channel_open_forwarded_tcpip("127.0.0.1", PORT.into(), "a", 1);
    let mut stuck = connect().await.unwrap().into_stream();
    let sending = tokio::spawn(async move { stuck.write_all(&vec![7; 64 * 1024 * 1024]).await });
    let is_full = |count: u64| count >= 4 * 1024 * 1024;
    let shows = forward.shows("a full buffer", |activity| is_full(activity.received));
    shows.await;
    sleep(Duration::from_secs(1)).await;

    let other = timeout(Duration::from_secs(12), connect()).await;
    let mut other = other.expect("an answer in time").unwrap().into_stream();
    other.write_all(b"hello").await.unwrap();
    let mut answer = [0; 5];
    other.read_exact(&mut answer).await.unwrap();
    assert_eq!(&answer, b"hello");
    let failure = forward.handle.activity().last_failure.unwrap();
    assert_eq!(failure.reason, FailureReason::StoppedReading);
    drop(sending);
}

#[tokio::test]
async fn ends_with_the_connection() {
    let machine = Machine::start("remote-lost").await;
    let mut forward = Forward::running(options(&[&machine], remote(1))).await;
    machine.breaks();
    let (stop, reason) = (Stop::Target, EndReason::ConnectionLost);
    forward.ends(ForwardEnd::Connection { stop, reason }).await;
}
