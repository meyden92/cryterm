//! Port forwards that speak SOCKS5, against russh's own server. What programs say is
//! written out byte by byte, so that no test uses the code that it checks.

mod support;

use std::time::{Duration, Instant};

use cryterm_ssh::{FailureReason, ForwardEnd, ForwardRule};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpStream,
    time::{sleep, timeout},
};

use support::forward_host::{
    FORBIDDEN, Forward, Log, Machine, UNREACHABLE, connect, echo, echoes, endpoint, free_port,
    options, rest,
};

/// Version 5 and one kind of login: none.
const GREETING: &[u8] = &[5, 1, 0];
const WELCOME: &[u8] = &[5, 0];
const CONNECTED: &[u8] = &[5, 0, 0, 1, 0, 0, 0, 0, 0, 0];

/// A machine, and the port of a port forward to it.
struct Proxy {
    machine: Machine,
    forward: Forward,
    port: u16,
}

impl Proxy {
    async fn start(name: &str) -> Self {
        let machine = Machine::start(name).await;
        let port = free_port().await;
        let bind = endpoint("127.0.0.1", port);
        let rule = ForwardRule::Dynamic { bind };
        let forward = Forward::running(options(&[&machine], rule)).await;
        Self {
            machine,
            forward,
            port,
        }
    }

    /// The way that the machine was last asked for.
    fn last_way(&self) -> String {
        self.machine.record().pop().unwrap()
    }
}

/// The request to connect to a name.
fn to_name(name: &str, port: u16) -> Vec<u8> {
    let mut request = vec![5, 1, 0, 3, name.len() as u8];
    request.extend(name.as_bytes());
    request.extend(port.to_be_bytes());
    request
}

async fn hears(program: &mut TcpStream, expected: &[u8]) {
    let mut heard = vec![0; expected.len()];
    let reading = timeout(Duration::from_secs(20), program.read_exact(&mut heard));
    reading.await.expect("an answer").unwrap();
    assert_eq!(heard, expected);
}

/// Greets the proxy and asks for something.
async fn ask(port: u16, request: &[u8]) -> TcpStream {
    let mut program = connect(port).await;
    program.write_all(GREETING).await.unwrap();
    hears(&mut program, WELCOME).await;
    program.write_all(request).await.unwrap();
    program
}

#[tokio::test]
async fn leads_to_addresses_and_names() {
    let proxy = Proxy::start("dynamic-ways").await;
    let echo = echo().await;
    let mut ipv6 = vec![5, 1, 0, 4, 0xfd, 0];
    ipv6.extend([0; 13]);
    ipv6.extend([9, 0x1f, 0x90]);
    for (request, name, port) in [
        (
            vec![5, 1, 0, 1, 10, 1, 30, 42, 0x0c, 0xea],
            "10.1.30.42",
            3306,
        ),
        (ipv6, "fd00::9", 8080),
        // Nobody but the Host could look it up.
        (to_name("db.internal", 5432), "db.internal", 5432),
    ] {
        proxy.machine.knows(name, echo);
        let mut program = ask(proxy.port, &request).await;
        hears(&mut program, CONNECTED).await;
        echoes(&mut program, b"hello").await;
        let way = format!("way to {name}:{port} from 127.0.0.1:0");
        assert_eq!(proxy.last_way(), way);
    }
}

#[tokio::test]
async fn tells_why_it_leads_nowhere() {
    let proxy = Proxy::start("dynamic-nowhere").await;
    proxy.machine.knows("db.internal", echo().await);
    for (name, code, reason) in [
        (UNREACHABLE, 4, FailureReason::UnreachableFromHost),
        (FORBIDDEN, 2, FailureReason::ForbiddenByHost),
    ] {
        let mut program = ask(proxy.port, &to_name(name, 80)).await;
        assert_eq!(rest(&mut program).await, [5, code, 0, 1, 0, 0, 0, 0, 0, 0]);
        let failure = proxy.forward.handle.activity().last_failure.unwrap();
        assert_eq!(failure.reason, reason);
        assert!(failure.destination == endpoint(name, 80));
        assert!(!failure.is_over);

        let mut program = ask(proxy.port, &to_name("db.internal", 80)).await;
        hears(&mut program, CONNECTED).await;
        echoes(&mut program, b"hello").await;
        let failure = proxy.forward.handle.activity().last_failure.unwrap();
        assert!(failure.is_over && failure.reason == reason);
    }
}

#[tokio::test]
async fn tells_what_it_does_not_support() {
    let proxy = Proxy::start("dynamic-unsupported").await;
    let refusal = |code| [5, code, 0, 1, 0, 0, 0, 0, 0, 0];
    let mut bind = to_name("db.internal", 80);
    bind[1] = 2;
    let mut udp = to_name("db.internal", 80);
    udp[1] = 3;
    let mut unknown_address = to_name("db.internal", 80);
    unknown_address[3] = 9;
    for (request, code) in [(bind, 7), (udp, 7), (unknown_address, 8)] {
        let mut program = ask(proxy.port, &request).await;
        assert_eq!(rest(&mut program).await, refusal(code));
    }
    // Only with a password.
    let mut program = connect(proxy.port).await;
    program.write_all(&[5, 1, 2]).await.unwrap();
    assert_eq!(rest(&mut program).await, [5, 0xFF]);

    assert_eq!(proxy.machine.record(), ["login"]);
    assert!(proxy.forward.handle.activity().last_failure.is_none());
}

#[tokio::test]
async fn hangs_up_on_those_who_speak_something_else() {
    let proxy = Proxy::start("dynamic-strangers").await;
    let started = Instant::now();
    let mut silent = connect(proxy.port).await;
    for words in [
        &b"GET / HTTP/1.1\r\nHost: a\r\n\r\n"[..],
        &[4, 1, 0, 80, 10, 0, 0, 1, 0],
    ] {
        let mut program = connect(proxy.port).await;
        program.write_all(words).await.unwrap();
        let mut heard = Vec::new();
        // The system may tell that nobody has read all of it.
        let _ = timeout(Duration::from_secs(5), program.read_to_end(&mut heard))
            .await
            .expect("the end");
        assert_eq!(heard, b"");
    }
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(rest(&mut silent).await, b"");
    let elapsed = started.elapsed();
    assert!((9..15).contains(&elapsed.as_secs()), "{elapsed:?}");

    assert!(proxy.forward.handle.activity().last_failure.is_none());
    proxy.machine.knows("db.internal", echo().await);
    let mut program = ask(proxy.port, &to_name("db.internal", 80)).await;
    hears(&mut program, CONNECTED).await;
}

#[tokio::test]
async fn takes_what_comes_in_pieces_or_all_at_once() {
    let proxy = Proxy::start("dynamic-pieces").await;
    proxy.machine.knows("db.internal", echo().await);
    let words = [GREETING, &to_name("db.internal", 80), b"first data"].concat();
    let answers = [WELCOME, CONNECTED, b"first data"].concat();

    let mut at_once = connect(proxy.port).await;
    at_once.write_all(&words).await.unwrap();
    hears(&mut at_once, &answers).await;

    let mut in_pieces = connect(proxy.port).await;
    in_pieces.set_nodelay(true).unwrap();
    for byte in words {
        in_pieces.write_all(&[byte]).await.unwrap();
        sleep(Duration::from_millis(5)).await;
    }
    hears(&mut in_pieces, &answers).await;
}

#[tokio::test]
async fn logs_no_destination() {
    let log = Log::begin();
    let mut proxy = Proxy::start("dynamic-logged").await;
    proxy.machine.knows("db.internal", echo().await);
    for name in ["db.internal", UNREACHABLE, FORBIDDEN] {
        let mut program = ask(proxy.port, &to_name(name, 5432)).await;
        hears(&mut program, &CONNECTED[..1]).await;
    }
    let activity = proxy.forward.handle.activity();
    assert!(activity.last_failure.is_some());
    proxy.forward.handle.stop();
    proxy.forward.ends(ForwardEnd::Stopped).await;
    let shown = format!("{activity:?}\n{}", log.text());
    assert!(shown.contains("port forward ended"), "{shown}");
    for hidden in ["internal", "5432"] {
        assert!(!shown.contains(hidden), "{shown}");
    }
}
