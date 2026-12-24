//! Port forwards whose port opens on this device, against russh's own server.

mod support;

use std::{
    io,
    net::Ipv4Addr,
    time::{Duration, Instant},
};

use cryterm_ssh::{
    EndReason,
    FailureReason::{ForbiddenByHost, StoppedReading, UnreachableFromHost},
    ForwardEnd, ForwardEvent, ForwardOptions, ForwardRule, Stop,
};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time::{sleep, timeout},
};
use zeroize::Zeroizing;

use support::forward_host::{
    FORBIDDEN, Forward, Log, Machine, NEXT, UNREACHABLE, connect, echo, echoes, endless, endpoint,
    free_port, numbers, options, rest, serve, silent,
};

/// The destination that only the last machine knows.
const DATABASE: &str = "db.internal";

const MIB: usize = 1024 * 1024;

fn local(port: u16, destination: &str) -> ForwardRule {
    ForwardRule::Local {
        bind: endpoint("127.0.0.1", port),
        destination: endpoint(destination, 5432),
    }
}

/// A port forward to `database`, a port of this device that the machine knows by name.
/// Returns its port, too.
async fn forward_to(machine: &Machine, database: u16) -> (Forward, u16) {
    machine.knows(DATABASE, database);
    let port = free_port().await;
    let forward = Forward::running(options(&[machine], local(port, DATABASE))).await;
    (forward, port)
}

/// Whether a program can connect to the port.
async fn is_open(port: u16) -> bool {
    TcpStream::connect(("127.0.0.1", port)).await.is_ok()
}

#[tokio::test]
async fn leads_to_what_only_the_host_reaches() {
    let first = Machine::start("local-first").await;
    let last = Machine::start("local-last").await;
    last.knows(DATABASE, echo().await);
    for machines in [&[&last][..], &[&first, &last]] {
        let port = free_port().await;
        let mut forward = Forward::running(options(machines, local(port, DATABASE))).await;
        let mut program = connect(port).await;
        echoes(&mut program, b"hello").await;
        echoes(&mut program, &numbers(0, 3 * MIB)).await;

        let record = last.record();
        let way = format!("way to {DATABASE}:5432 from 127.0.0.1:0");
        assert_eq!(record[record.len() - 2..], ["login".to_owned(), way]);
        forward.handle.stop();
        forward.ends(ForwardEnd::Stopped).await;
        assert_eq!(rest(&mut program).await, b"");
    }
    let way = format!("way to {NEXT}:{} from 127.0.0.1:0", last.port);
    assert_eq!(first.record(), ["login".to_owned(), way]);
}

#[tokio::test]
async fn asks_for_the_host_key_and_the_login() {
    let machine = Machine::start("local-questions").await;
    machine.knows(DATABASE, echo().await);
    let port = free_port().await;
    let mut options = options(&[&machine], local(port, DATABASE));
    options.target.known_host_keys.clear();
    let password = options.target.login.password.take().unwrap();
    let mut forward = Forward::start(options);
    let event = forward.next().await;
    let ForwardEvent::HostKey { stop, prompt } = event else {
        panic!("expected the host key, got {event:?}");
    };
    assert_eq!((stop, prompt.host_key()), (Stop::Target, &machine.key));
    prompt.accept();
    let event = forward.next().await;
    let ForwardEvent::LoginQuestion { stop, prompt } = event else {
        panic!("expected a question, got {event:?}");
    };
    assert_eq!(stop, Stop::Target);
    // Programs would wait for a port that may never lead anywhere.
    assert!(!is_open(port).await);
    prompt.answer(vec![Zeroizing::new(password.to_string())]);
    assert!(matches!(forward.next().await, ForwardEvent::Running));
    echoes(&mut connect(port).await, b"hello").await;
}

#[tokio::test]
async fn leaves_a_port_to_the_program_that_has_it() {
    let machine = Machine::start("local-in-use").await;
    for address in [Ipv4Addr::LOCALHOST, Ipv4Addr::UNSPECIFIED] {
        let listener = TcpListener::bind((address, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let other = tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                // Fails for the one who only looks whether somebody is there.
                let _ = stream.write_all(b"mine").await;
            }
        });
        for bind in ["127.0.0.1", "0.0.0.0", "localhost"] {
            let rule = ForwardRule::Local {
                bind: endpoint(bind, port),
                destination: endpoint(DATABASE, 5432),
            };
            let mut forward = Forward::start(options(&[&machine], rule));
            forward.ends(ForwardEnd::PortInUse).await;
            assert_eq!(rest(&mut connect(port).await).await, b"mine");
        }
        other.abort();
    }
    assert_eq!(machine.record(), [""; 0]);
}

#[tokio::test]
async fn tells_why_a_port_cannot_be_opened() {
    let machine = Machine::start("local-not-allowed").await;
    let ends = async |address: &str, port, end| {
        let rule = ForwardRule::Local {
            bind: endpoint(address, port),
            destination: endpoint(DATABASE, 5432),
        };
        Forward::start(options(&[&machine], rule)).ends(end).await;
    };
    // Reserved for documentation, so it belongs to no device.
    let port = free_port().await;
    ends("192.0.2.1", port, ForwardEnd::AddressNotAvailable).await;
    ends("db.internal", port, ForwardEnd::AddressNotAvailable).await;
    // Some systems, and root, may open every port.
    if let Err(error) = std::net::TcpListener::bind(("127.0.0.1", 81))
        && error.kind() == io::ErrorKind::PermissionDenied
    {
        ends("127.0.0.1", 81, ForwardEnd::PortNotAllowed).await;
    }
    assert_eq!(machine.record(), [""; 0]);
}

#[tokio::test]
async fn listens_on_both_addresses_of_localhost() {
    let machine = Machine::start("local-localhost").await;
    machine.knows(DATABASE, echo().await);
    let port = free_port().await;
    let rule = ForwardRule::Local {
        bind: endpoint("localhost", port),
        destination: endpoint(DATABASE, 5432),
    };
    let _forward = Forward::running(options(&[&machine], rule)).await;
    echoes(&mut connect(port).await, b"IPv4").await;
    if TcpListener::bind("[::1]:0").await.is_ok() {
        let mut program = TcpStream::connect(("::1", port)).await.unwrap();
        echoes(&mut program, b"IPv6").await;
    }
}

#[tokio::test]
async fn goes_on_when_the_host_does_not_get_to_the_destination() {
    let machine = Machine::start("local-failures").await;
    for (destination, reason) in [
        (UNREACHABLE, UnreachableFromHost),
        (FORBIDDEN, ForbiddenByHost),
    ] {
        let port = free_port().await;
        let forward = Forward::running(options(&[&machine], local(port, destination))).await;
        assert!(forward.handle.activity().last_failure.is_none());
        for _ in 0..2 {
            assert_eq!(rest(&mut connect(port).await).await, b"");
            let activity = forward.shows("closed", |activity| activity.open == 0).await;
            let failure = activity.last_failure.unwrap();
            assert_eq!(failure.reason, reason);
            assert!(failure.destination == endpoint(destination, 5432));
            assert!(failure.at.elapsed().unwrap() < Duration::from_secs(20));
        }
    }
}

#[tokio::test]
async fn one_side_goes_on_when_the_other_has_finished() {
    let machine = Machine::start("local-half").await;
    let answers_at_the_end = serve(|mut stream| async move {
        let question = rest(&mut stream).await;
        sleep(Duration::from_millis(100)).await;
        stream.write_all(&question).await.unwrap();
    });
    let (_first, port) = forward_to(&machine, answers_at_the_end.await).await;
    let mut program = connect(port).await;
    let question = numbers(0, 3 * MIB);
    program.write_all(&question).await.unwrap();
    program.shutdown().await.unwrap();
    assert!(rest(&mut program).await == question);

    let (heard, mut hears) = tokio::sync::mpsc::unbounded_channel();
    let finishes_first = serve(move |mut stream| {
        let heard = heard.clone();
        async move {
            stream.write_all(b"bye").await.unwrap();
            stream.shutdown().await.unwrap();
            heard.send(rest(&mut stream).await).unwrap();
        }
    });
    let (second, port) = forward_to(&machine, finishes_first.await).await;
    let mut program = connect(port).await;
    assert_eq!(rest(&mut program).await, b"bye");
    program.write_all(&question).await.unwrap();
    program.shutdown().await.unwrap();
    assert!(hears.recv().await.unwrap() == question);
    second.shows("nobody", |activity| activity.open == 0).await;
}

#[tokio::test]
async fn hangs_up_when_the_destination_does() {
    let machine = Machine::start("local-hangs-up").await;
    let hangs_up = serve(|mut stream| async move {
        let _ = stream.read_u8().await;
    });
    let (forward, port) = forward_to(&machine, hangs_up.await).await;
    let mut program = connect(port).await;
    program.write_all(b"x").await.unwrap();
    assert_eq!(rest(&mut program).await, b"");
    drop(program);
    forward.shows("nobody", |activity| activity.open == 0).await;
}

#[tokio::test]
async fn a_program_that_stops_reading_holds_up_the_others_only_for_a_while() {
    let machine = Machine::start("local-stuck").await;
    let (forward, port) = forward_to(&machine, endless().await).await;
    machine.knows("echo.internal", echo().await);
    let stuck = connect(port).await;
    // Everything that has room somewhere on the way.
    let is_full = |count: u64| count >= 4 * MIB as u64;
    let shows = forward.shows("a full buffer", |activity| is_full(activity.received));
    shows.await;
    sleep(Duration::from_secs(1)).await;

    let started = Instant::now();
    let mut other = connect(port).await;
    let mut bytes = vec![0; MIB];
    let reading = timeout(Duration::from_secs(12), other.read_exact(&mut bytes));
    reading.await.expect("data in time").unwrap();
    assert!(started.elapsed() > Duration::from_secs(5), "too early");
    let activity = forward.handle.activity();
    assert_eq!(activity.last_failure.unwrap().reason, StoppedReading);
    assert_eq!(activity.open, 1);
    drop(stuck);
}

#[tokio::test]
async fn goes_on_after_more_than_one_gibibyte() {
    let machine = Machine::start("local-much").await;
    let (forward, port) = forward_to(&machine, endless().await).await;
    for _ in 0..8 {
        let mut program = connect(port).await;
        tokio::spawn(async move { tokio::io::copy(&mut program, &mut tokio::io::sink()).await });
    }
    let passing = async {
        while forward.handle.activity().received < 1200 * MIB as u64 {
            assert!(!forward.handle.is_ended());
            sleep(Duration::from_millis(50)).await;
        }
    };
    let passed = timeout(Duration::from_secs(90), passing).await;
    passed.expect("it goes on");
}

#[tokio::test]
async fn a_program_that_is_alone_may_pause_for_long() {
    let machine = Machine::start("local-pause").await;
    let size = 24 * MIB;
    let sends_much = serve(move |mut stream| async move {
        stream.write_all(&numbers(0, size)).await.unwrap();
    });
    let (forward, port) = forward_to(&machine, sends_much.await).await;
    let mut program = connect(port).await;
    sleep(Duration::from_secs(12)).await;
    let received = forward.handle.activity().received;
    assert!((received as usize) < size, "nothing had to wait");
    assert!(rest(&mut program).await == numbers(0, size));
    assert!(forward.handle.activity().last_failure.is_none());
}

#[tokio::test]
async fn carries_much_traffic_of_many_programs_over_a_jump_host() {
    const PROGRAMS: usize = 128;
    let first = Machine::start("local-many-first").await;
    let last = Machine::start("local-many-last").await;
    last.knows(DATABASE, echo().await);
    let port = free_port().await;
    let options = options(&[&first, &last], local(port, DATABASE));
    let forward = Forward::running(options).await;
    let size = 512 * 1024;
    let mut programs = JoinSet::new();
    let (finish, finished) = tokio::sync::watch::channel(false);
    for index in 0..PROGRAMS {
        let mut finished = finished.clone();
        programs.spawn(async move {
            let mut program = connect(port).await;
            let bytes = numbers((index * size) as u64, size);
            let (mut from, mut to) = program.split();
            let mut echo = vec![0; size];
            let (sent, received) = tokio::join!(to.write_all(&bytes), from.read_exact(&mut echo));
            sent.unwrap();
            received.unwrap();
            assert!(echo == bytes);
            finished.wait_for(|finished| *finished).await.unwrap();
        });
    }
    let total = (PROGRAMS * size) as u64;
    let all = timeout(Duration::from_secs(60), async {
        while forward.handle.activity().received < total {
            sleep(Duration::from_millis(20)).await;
        }
    });
    all.await.expect("everything arrives in time");
    let activity = forward.handle.activity();
    let counts = (activity.open, activity.sent, activity.received);
    assert_eq!(counts, (PROGRAMS, total, total));

    // One more has to wait until another is done.
    let mut waiting = connect(port).await;
    waiting.write_all(b"hello").await.unwrap();
    let mut echo = [0; 5];
    let early = timeout(Duration::from_millis(500), waiting.read_exact(&mut echo));
    assert!(early.await.is_err());
    assert_eq!(forward.handle.activity().open, PROGRAMS);
    finish.send_replace(true);
    let echoed = timeout(Duration::from_secs(20), waiting.read_exact(&mut echo));
    echoed.await.expect("its turn").unwrap();
    assert_eq!(&echo, b"hello");
    while let Some(result) = programs.join_next().await {
        result.unwrap();
    }
}

#[tokio::test]
async fn counts_what_goes_through() {
    let machine = Machine::start("local-counts").await;
    let (forward, port) = forward_to(&machine, echo().await).await;
    let mut programs = Vec::new();
    for _ in 0..3 {
        let mut program = connect(port).await;
        echoes(&mut program, &[1; 1000]).await;
        programs.push(program);
    }
    let activity = forward.handle.activity();
    let counts = (activity.open, activity.sent, activity.received);
    assert_eq!(counts, (3, 3000, 3000));
    programs.pop();
    let activity = forward.shows("two", |activity| activity.open == 2).await;
    assert_eq!((activity.sent, activity.received), (3000, 3000));
}

#[tokio::test]
async fn frees_the_port_however_it_ends() {
    let machine = Machine::start("local-frees").await;
    machine.knows(DATABASE, echo().await);
    let port = free_port().await;
    let start = async || {
        let options = options(&[&machine], local(port, DATABASE));
        let forward = Forward::running(options).await;
        let mut program = connect(port).await;
        echoes(&mut program, b"hello").await;
        (forward, program)
    };

    let (mut forward, _program) = start().await;
    forward.handle.stop();
    forward.ends(ForwardEnd::Stopped).await;
    assert!(!is_open(port).await);

    let (forward, _program) = start().await;
    let ended = forward.handle.ended();
    drop(forward);
    timeout(Duration::from_secs(5), ended)
        .await
        .expect("the end");
    assert!(!is_open(port).await);

    let (mut forward, mut program) = start().await;
    machine.breaks();
    let reason = EndReason::ConnectionLost;
    let stop = Stop::Target;
    forward.ends(ForwardEnd::Connection { stop, reason }).await;
    assert!(!is_open(port).await);
    // It is told at once instead of waiting.
    let mut rest = Vec::new();
    let _ = program.read_to_end(&mut rest).await;
    assert_eq!(rest, b"");
}

#[tokio::test]
async fn tells_whose_connection_is_lost() {
    for (index, stop) in [Stop::JumpHost(0), Stop::Target].into_iter().enumerate() {
        for is_silent in [false, true] {
            let name = |machine| format!("local-lost-{index}-{is_silent}-{machine}");
            let machines = [
                Machine::start(&name("first")).await,
                Machine::start(&name("last")).await,
            ];
            let rule = local(free_port().await, DATABASE);
            let mut options = options(&machines.each_ref(), rule);
            options.timings.keepalive_interval = Duration::from_millis(200);
            options.timings.keepalive_max = 1;
            let mut forward = Forward::running(options).await;
            match is_silent {
                true => machines[index].goes_silent(),
                false => machines[index].breaks(),
            }
            let reason = EndReason::ConnectionLost;
            forward.ends(ForwardEnd::Connection { stop, reason }).await;
        }
    }
}

#[tokio::test]
async fn tells_why_it_cannot_log_in() {
    let machine = Machine::start("local-login").await;
    let other = Machine::start("local-login-other").await;
    let port = free_port().await;
    let connecting = |change: &dyn Fn(&mut ForwardOptions)| {
        let mut options = options(&[&machine], local(port, DATABASE));
        change(&mut options);
        Forward::start(options)
    };
    let ends = async |mut forward: Forward, reason| {
        let stop = Stop::Target;
        forward.ends(ForwardEnd::Connection { stop, reason }).await;
    };
    let changed = connecting(&|options| options.target.known_host_keys = vec![other.key.clone()]);
    ends(changed, EndReason::HostKeyChanged).await;
    assert_eq!(machine.record(), [""; 0]);
    let unreachable = connecting(&|options| options.target.port = 1);
    ends(unreachable, EndReason::Unreachable).await;
}

#[tokio::test]
async fn turns_away_channels_that_the_host_opens() {
    let machine = Machine::start("local-unrequested").await;
    let (forward, port) = forward_to(&machine, echo().await).await;
    let host = machine.session();
    let opened = host.channel_open_forwarded_tcpip("127.0.0.1", port.into(), "b", 2);
    assert!(opened.await.is_err());
    assert!(host.channel_open_agent().await.is_err());
    echoes(&mut connect(port).await, b"still here").await;
    assert_eq!(forward.handle.activity().sent, 10);
}

#[tokio::test]
async fn logs_neither_addresses_nor_destinations() {
    let log = Log::begin();
    let machine = Machine::start("local-logged").await;
    machine.knows(DATABASE, silent().await);
    let mut shown = String::new();
    let port = free_port().await;
    for destination in [DATABASE, UNREACHABLE, FORBIDDEN] {
        let rule = local(port, destination);
        shown += &format!("{rule:?}");
        let mut forward = Forward::running(options(&[&machine], rule)).await;
        let before = machine.record().len();
        let _program = connect(port).await;
        while machine.record().len() == before {
            sleep(Duration::from_millis(5)).await;
        }
        shown += &format!("{:?}", forward.handle.activity());
        forward.handle.stop();
        forward.ends(ForwardEnd::Stopped).await;
    }
    let taken = TcpListener::bind(("127.0.0.1", port)).await.unwrap();
    let mut forward = Forward::start(options(&[&machine], local(port, DATABASE)));
    forward.ends(ForwardEnd::PortInUse).await;
    drop(taken);

    let log = log.text();
    assert!(log.contains("port forward ended"), "{log}");
    shown += &log;
    for hidden in ["internal", "127.0.0.1", "5432", &port.to_string()] {
        assert!(!shown.contains(hidden), "{shown}");
    }
}
