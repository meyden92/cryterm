//! Sessions that get to their Host over others: russh's own server for every one of
//! them, which writes down what it gets.

mod support;

use std::{
    future::pending,
    io::{self, Write},
    pin::pin,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use cryterm_ssh::{
    EndReason, Hop, HostKey, Login, PrivateKey, PublicKey, SessionEvent, SessionEvents,
    SessionHandle, SessionOptions, SessionTimings, Stop, WindowSize, load_private_key, open,
};
use russh::{
    Channel, ChannelId, ChannelMsg, ChannelOpenFailure, MethodKind, Pty,
    server::{self, Auth, ChannelOpenHandle, Config, Msg, Session, VerifiedPublicKey},
};
use tokio::{
    io::AsyncWriteExt as _,
    net::{TcpListener, TcpStream},
    runtime::Handle,
    sync::watch,
    task::AbortHandle,
    time::{sleep, timeout},
};
use zeroize::Zeroizing;

use support::generate_key;

/// The name that a Jump Host gets for the Host after it. Nobody else could look it up.
fn name_of(index: usize) -> String {
    format!("machine-{index}.internal")
}

/// What a machine does with those who want to get further.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    Open,
    Forbidden,
    NoRoute,
    Silent,
}

/// What the shell does.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Program {
    /// Sends the input back.
    Echo,
    /// Sends this many MiB while it reads as many, then how many bytes were right.
    Flood(usize),
}

/// How a machine behaves.
#[derive(Clone, Copy)]
struct Behavior {
    way: Way,
    program: Program,
    /// How long it takes to check a password.
    check_time: Duration,
    /// Whether it opens channels of its own once somebody wants to get further.
    opens_channels: bool,
}

impl Default for Behavior {
    fn default() -> Self {
        Self {
            way: Way::Open,
            program: Program::Echo,
            check_time: Duration::ZERO,
            opens_channels: false,
        }
    }
}

/// A Host that lets in who has its password.
struct Machine {
    port: u16,
    key: HostKey,
    /// What it got, in this order.
    record: Arc<Mutex<Vec<String>>>,
    /// Loses the connection when it is aborted.
    connection: AbortHandle,
    /// Whether a connection was there and the client has hung up.
    is_left: watch::Receiver<bool>,
}

impl Machine {
    /// `next` is the port of the machine to which this one leads.
    async fn start(name: &str, next: Option<u16>, behavior: Behavior) -> Self {
        let key = generate_key(name, &["-t", "ed25519", "-N", ""]);
        let key = load_private_key(&key).unwrap();
        let public = HostKey::from_openssh(&key.public_key().to_openssh().unwrap()).unwrap();
        let config = Config {
            keys: vec![key],
            auth_rejection_time: Duration::ZERO,
            ..Config::default()
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let record = Arc::new(Mutex::new(Vec::new()));
        let host = Host {
            next,
            behavior,
            record: Arc::clone(&record),
            shell: None,
        };
        let (left, is_left) = watch::channel(false);
        let running = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            // The server runs in a task that cannot be aborted, but losing its
            // connection ends it.
            let (near, far) = tokio::io::duplex(64 * 1024);
            tokio::spawn(server::run_stream(Arc::new(config), far, host));
            let (mut from_server, mut to_server) = tokio::io::split(near);
            let (mut from_client, mut to_client) = stream.split();
            let mut incoming = pin!(tokio::io::copy(&mut from_client, &mut to_server));
            let outgoing = async {
                let result = tokio::io::copy(&mut from_server, &mut to_client).await;
                // The server has hung up. The client may still be there.
                if result.is_ok() && to_client.shutdown().await.is_ok() {
                    pending::<()>().await;
                }
            };
            tokio::select! {
                _ = &mut incoming => {}
                () = outgoing => {}
            }
            left.send_replace(true);
        });
        Self {
            port,
            key: public,
            record,
            connection: running.abort_handle(),
            is_left,
        }
    }

    fn record(&self) -> Vec<String> {
        self.record.lock().unwrap().clone()
    }
}

struct Host {
    next: Option<u16>,
    behavior: Behavior,
    record: Arc<Mutex<Vec<String>>>,
    shell: Option<Channel<Msg>>,
}

impl Host {
    fn write_down(&self, what: impl Into<String>) {
        self.record.lock().unwrap().push(what.into());
    }
}

impl server::Handler for Host {
    type Error = russh::Error;

    async fn auth_none(&mut self, _user: &str) -> Result<Auth, Self::Error> {
        Ok(Auth::Reject {
            proceed_with_methods: Some([MethodKind::Password].as_slice().into()),
            partial_success: false,
        })
    }

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        self.write_down(format!("login {user} {password}"));
        sleep(self.behavior.check_time).await;
        Ok(Auth::Accept)
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        _key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        self.write_down(format!("login {user} with a key"));
        Ok(Auth::Accept)
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        origin: &str,
        origin_port: u32,
        reply: ChannelOpenHandle,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.write_down(format!("way to {host}:{port} from {origin}:{origin_port}"));
        match self.behavior.way {
            Way::Open => {}
            Way::Forbidden => {
                let reason = ChannelOpenFailure::AdministrativelyProhibited;
                reply.reject(reason).await;
                return Ok(());
            }
            Way::NoRoute => {
                reply.reject(ChannelOpenFailure::ConnectFailed).await;
                return Ok(());
            }
            Way::Silent => {
                // Dropping the reply would be an answer.
                tokio::spawn(async move {
                    sleep(Duration::from_secs(60)).await;
                    drop((channel, reply));
                });
                return Ok(());
            }
        }
        let next = ("127.0.0.1", self.next.expect("a machine to lead to"));
        let mut stream = TcpStream::connect(next).await?;
        reply.accept().await;
        tokio::spawn(async move {
            let mut channel = channel.into_stream();
            // Fails when either side hangs up.
            let _ = tokio::io::copy_bidirectional(&mut channel, &mut stream).await;
        });
        if self.behavior.opens_channels {
            let session = session.handle();
            let record = Arc::clone(&self.record);
            tokio::spawn(async move {
                let agent = session.channel_open_agent().await.is_ok();
                let forwarded = session.channel_open_forwarded_tcpip("a", 1, "b", 2).await;
                let opened = format!("opened: {agent}, {}", forwarded.is_ok());
                record.lock().unwrap().push(opened);
            });
        }
        Ok(())
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.shell = Some(channel);
        reply.accept().await;
        Ok(())
    }

    async fn agent_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<bool, Self::Error> {
        self.write_down("agent");
        session.channel_success(channel)?;
        Ok(true)
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _term: &str,
        _columns: u32,
        _rows: u32,
        _pixel_width: u32,
        _pixel_height: u32,
        _modes: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.write_down("terminal");
        session.channel_success(channel)
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.write_down("shell");
        session.channel_success(channel)?;
        let (mut input, output) = self.shell.take().unwrap().split();
        match self.behavior.program {
            Program::Echo => tokio::spawn(async move {
                while let Some(message) = input.wait().await {
                    if let ChannelMsg::Data { data } = message {
                        let _ = output.data_bytes(data).await;
                    }
                }
            }),
            Program::Flood(size) => tokio::spawn(async move {
                let send = async {
                    for index in 0..size * PIECES_PER_MIB {
                        output.data_bytes(piece(index)).await.unwrap();
                    }
                };
                let receive = async {
                    let mut received = Vec::new();
                    while received.len() < size * MIB {
                        if let ChannelMsg::Data { data } = input.wait().await.unwrap() {
                            received.extend_from_slice(&data);
                        }
                    }
                    is_flood(&received)
                };
                let ((), is_right) = tokio::join!(send, receive);
                let end = format!("input arrived: {is_right}");
                output.data_bytes(end.into_bytes()).await.unwrap();
            }),
        };
        Ok(())
    }
}

const MIB: usize = 1024 * 1024;
const PIECES_PER_MIB: usize = 64;

/// A part of a flood in which nothing can be missing or in another place unnoticed.
fn piece(index: usize) -> Vec<u8> {
    let numbers = 0..MIB / PIECES_PER_MIB / 8;
    let first = index * numbers.len();
    let bytes = numbers.flat_map(|number| ((first + number) as u64).to_be_bytes());
    bytes.collect()
}

fn is_flood(bytes: &[u8]) -> bool {
    let mut pieces = bytes.chunks(MIB / PIECES_PER_MIB).enumerate();
    pieces.all(|(index, bytes)| bytes == piece(index))
}

/// Several machines, of which each leads to the next one, and a session with the last.
struct Path {
    machines: Vec<Machine>,
    options: Option<SessionOptions>,
}

impl Path {
    /// The files of this test begin with `name`.
    async fn new<const N: usize>(name: &str, behaviors: [Behavior; N]) -> Self {
        let mut machines: Vec<Machine> = Vec::new();
        for (index, behavior) in behaviors.into_iter().enumerate().rev() {
            let next = machines.last().map(|machine| machine.port);
            let machine = Machine::start(&format!("{name}-{index}"), next, behavior).await;
            machines.push(machine);
        }
        machines.reverse();
        let hops = machines.iter().enumerate().map(|(index, machine)| Hop {
            host: match index {
                0 => "127.0.0.1".to_owned(),
                _ => name_of(index),
            },
            port: machine.port,
            login: Login {
                user: format!("user-{index}"),
                key: None,
                password: Some(Zeroizing::new(format!("password-{index}"))),
            },
            known_host_keys: vec![machine.key.clone()],
        });
        let mut hops: Vec<_> = hops.collect();
        let target = hops.pop().unwrap();
        let options = SessionOptions {
            jump_hosts: hops,
            target,
            forwarded_keys: Vec::new(),
            size: WindowSize {
                columns: 80,
                rows: 24,
                pixel_width: 0,
                pixel_height: 0,
            },
            erase: 0x7f,
            timings: SessionTimings::default(),
        };
        Self {
            machines,
            options: Some(options),
        }
    }

    fn options(&mut self) -> &mut SessionOptions {
        self.options.as_mut().expect("no session yet")
    }

    fn open(&mut self) -> Running {
        let options = self.options.take().expect("no session yet");
        let (handle, events) = open(options, &Handle::current());
        Running { handle, events }
    }

    fn records(&self) -> Vec<Vec<String>> {
        self.machines.iter().map(Machine::record).collect()
    }

    /// Fails if one of these machines still has a connection after a second.
    async fn wait_until_left(&mut self, count: usize) {
        for (index, machine) in self.machines[..count].iter_mut().enumerate() {
            let left = machine.is_left.wait_for(|is_left| *is_left);
            let left = timeout(Duration::from_secs(1), left).await;
            left.unwrap_or_else(|_| panic!("machine {index} still has a connection"))
                .unwrap();
        }
    }
}

struct Running {
    handle: SessionHandle,
    events: SessionEvents,
}

impl Running {
    async fn next(&mut self) -> SessionEvent {
        timeout(Duration::from_secs(20), self.events.next())
            .await
            .expect("something happens")
            .expect("the session has not ended yet")
    }

    async fn connected(&mut self) {
        let event = self.next().await;
        assert!(matches!(event, SessionEvent::Connected), "{event:?}");
    }

    /// Everything that is shown until there are that many bytes.
    async fn output(&mut self, count: usize) -> Vec<u8> {
        let mut shown = Vec::new();
        while shown.len() < count {
            match self.next().await {
                SessionEvent::Output(output) => shown.extend(output),
                event => panic!("expected output, got {event:?}"),
            }
        }
        shown
    }

    #[track_caller]
    fn assert_end(event: &SessionEvent, expected: (Stop, EndReason)) {
        let &SessionEvent::Ended { stop, reason } = event else {
            panic!("expected the end, got {event:?}");
        };
        assert_eq!((stop, reason), expected);
    }

    async fn ends(&mut self, stop: Stop, reason: EndReason) {
        let event = self.next().await;
        Self::assert_end(&event, (stop, reason));
    }
}

/// The part of a record that a Jump Host always has.
fn jump_record(index: usize, next_port: u16) -> Vec<String> {
    let next = name_of(index + 1);
    vec![
        format!("login user-{index} password-{index}"),
        format!("way to {next}:{next_port} from 127.0.0.1:0"),
    ]
}

#[tokio::test]
async fn runs_a_shell_over_one_or_two_jump_hosts() {
    let mut one = Path::new("one", [Behavior::default(); 2]).await;
    let mut two = Path::new("two", [Behavior::default(); 3]).await;
    for path in [&mut one, &mut two] {
        let mut session = path.open();
        session.connected().await;
        session.handle.send(b"hello".to_vec());
        assert_eq!(session.output(5).await, b"hello");

        let target = path.machines.len() - 1;
        let mut expected: Vec<_> = (0..target)
            .map(|index| jump_record(index, path.machines[index + 1].port))
            .collect();
        expected.push(vec![
            format!("login user-{target} password-{target}"),
            "terminal".to_owned(),
            "shell".to_owned(),
        ]);
        assert_eq!(path.records(), expected);

        session.handle.close();
        session.ends(Stop::Target, EndReason::ClosedByUser).await;
        assert!(session.handle.is_ended());
        path.wait_until_left(target + 1).await;
    }
}

#[tokio::test]
async fn forwards_the_agent_to_the_target_only() {
    let opens_channels = Behavior {
        opens_channels: true,
        ..Behavior::default()
    };
    let mut path = Path::new("agent", [opens_channels, Behavior::default()]).await;
    let key = generate_key("agent-key", &["-t", "ed25519", "-N", ""]);
    let key: PublicKey = load_private_key(&key).unwrap().public_key().clone();
    path.options().forwarded_keys = vec![key];
    let mut session = path.open();
    session.connected().await;
    session.handle.send(b"hello".to_vec());
    session.output(5).await;
    let refused = "opened: false, false".to_owned();
    timeout(Duration::from_secs(5), async {
        while path.machines[0].record().len() < 3 {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("an answer to every channel");
    let [jump_host, target] = &path.records()[..] else {
        unreachable!()
    };
    assert_eq!(jump_host[2], refused);
    assert_eq!(target[1..], ["agent", "terminal", "shell"]);
}

#[tokio::test]
async fn asks_about_every_unknown_host_in_turn() {
    for rejects_first in [false, true] {
        let name = format!("unknown-{rejects_first}");
        let mut path = Path::new(&name, [Behavior::default(); 2]).await;
        path.options().jump_hosts[0].known_host_keys.clear();
        path.options().target.known_host_keys.clear();
        let mut session = path.open();
        let event = session.next().await;
        let SessionEvent::HostKey { stop, prompt } = event else {
            panic!("expected the host key, got {event:?}");
        };
        assert_eq!(stop, Stop::JumpHost(0));
        assert_eq!(prompt.host_key(), &path.machines[0].key);
        assert_eq!(path.records().concat(), [""; 0]);
        if rejects_first {
            prompt.reject();
            let end = EndReason::HostKeyRejected;
            session.ends(Stop::JumpHost(0), end).await;
            assert_eq!(path.records().concat(), [""; 0]);
            path.wait_until_left(1).await;
            continue;
        }
        prompt.accept();
        let event = session.next().await;
        let SessionEvent::HostKey { stop, prompt } = event else {
            panic!("expected the host key, got {event:?}");
        };
        assert_eq!(stop, Stop::Target);
        assert_eq!(prompt.host_key(), &path.machines[1].key);
        assert_eq!(path.machines[1].record(), [""; 0]);
        prompt.accept();
        session.connected().await;
    }
}

#[tokio::test]
async fn asks_for_the_login_of_every_host() {
    let mut path = Path::new("question", [Behavior::default(); 2]).await;
    path.options().jump_hosts[0].login.password = None;
    path.options().target.login.password = None;
    let mut session = path.open();
    for (index, expected) in [Stop::JumpHost(0), Stop::Target].into_iter().enumerate() {
        let event = session.next().await;
        let SessionEvent::LoginQuestion { stop, prompt } = event else {
            panic!("expected a question, got {event:?}");
        };
        assert_eq!(stop, expected);
        prompt.answer(vec![Zeroizing::new(format!("typed-{index}"))]);
    }
    session.connected().await;
    assert_eq!(path.machines[0].record()[0], "login user-0 typed-0");
    assert_eq!(path.machines[1].record()[0], "login user-1 typed-1");
}

#[tokio::test]
async fn closes_the_session_with_the_question_for_a_login() {
    let mut path = Path::new("cancelled", [Behavior::default(); 2]).await;
    path.options().jump_hosts[0].login.password = None;
    let mut session = path.open();
    let event = session.next().await;
    let SessionEvent::LoginQuestion { prompt, .. } = event else {
        panic!("expected a question, got {event:?}");
    };
    prompt.cancel();
    session.ends(Stop::Target, EndReason::ClosedByUser).await;
    path.wait_until_left(1).await;
}

#[tokio::test]
async fn does_not_log_in_to_a_target_with_another_key() {
    let mut path = Path::new("changed", [Behavior::default(); 2]).await;
    let other = path.machines[0].key.clone();
    path.options().target.known_host_keys = vec![other];
    let mut session = path.open();
    session.ends(Stop::Target, EndReason::HostKeyChanged).await;
    assert_eq!(path.machines[1].record(), [""; 0]);
    path.wait_until_left(2).await;
}

#[tokio::test]
async fn tells_which_jump_host_leads_no_further() {
    for (way, reason) in [
        (Way::Forbidden, EndReason::JumpRefused),
        (Way::NoRoute, EndReason::UnreachableFromJumpHost),
    ] {
        for refuses in 0..2 {
            let mut behaviors = [Behavior::default(); 3];
            behaviors[refuses].way = way;
            let mut path = Path::new(&format!("{reason:?}-{refuses}"), behaviors).await;
            let mut session = path.open();
            session.ends(Stop::JumpHost(refuses), reason).await;
            path.wait_until_left(refuses + 1).await;
        }
    }
}

#[tokio::test]
async fn does_not_wait_forever_for_a_silent_jump_host() {
    let silent = Behavior {
        way: Way::Silent,
        ..Behavior::default()
    };
    let mut path = Path::new("silent", [silent, Behavior::default()]).await;
    path.options().timings.connect_timeout = Duration::from_millis(500);
    let mut session = path.open();
    session.ends(Stop::Target, EndReason::TimedOut).await;
    path.wait_until_left(1).await;
}

#[tokio::test]
async fn has_the_time_to_connect_for_every_host() {
    let slow = Behavior {
        check_time: Duration::from_millis(700),
        ..Behavior::default()
    };
    let mut path = Path::new("slow", [slow; 3]).await;
    path.options().timings.connect_timeout = Duration::from_millis(1500);
    let started = Instant::now();
    path.open().connected().await;
    assert!(started.elapsed() > Duration::from_millis(2000));
}

#[tokio::test]
async fn tells_whose_connection_broke() {
    for (index, stop) in [Stop::JumpHost(0), Stop::JumpHost(1), Stop::Target]
        .into_iter()
        .enumerate()
    {
        let mut path = Path::new(&format!("broken-{index}"), [Behavior::default(); 3]).await;
        let mut session = path.open();
        session.connected().await;
        path.machines[index].connection.abort();
        session.ends(stop, EndReason::ConnectionLost).await;
    }
}

/// Nothing tells that the connection is gone but the missing signs of life.
#[tokio::test]
async fn tells_whose_connection_went_silent() {
    let mut path = Path::new("vanished", [Behavior::default(); 2]).await;
    let relay = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = std::mem::replace(
        &mut path.options().jump_hosts[0].port,
        relay.local_addr().unwrap().port(),
    );
    let timings = &mut path.options().timings;
    timings.keepalive_interval = Duration::from_millis(200);
    timings.keepalive_max = 1;
    let (cut, mut is_cut) = watch::channel(false);
    tokio::spawn(async move {
        let (mut near, _) = relay.accept().await.unwrap();
        let mut far = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        tokio::select! {
            _ = tokio::io::copy_bidirectional(&mut near, &mut far) => {}
            _ = is_cut.wait_for(|is_cut| *is_cut) => {}
        }
        // Both stay open.
        sleep(Duration::from_secs(60)).await;
        drop((near, far));
    });
    let mut session = path.open();
    session.connected().await;
    // Longer than a dead connection would last.
    sleep(Duration::from_secs(1)).await;
    session.handle.send(b"hello".to_vec());
    assert_eq!(session.output(5).await, b"hello");
    cut.send_replace(true);
    let end = EndReason::ConnectionLost;
    session.ends(Stop::JumpHost(0), end).await;
}

#[tokio::test]
async fn closes_every_connection_while_it_logs_in() {
    for slow in 0..2 {
        let mut behaviors = [Behavior::default(); 3];
        behaviors[slow].check_time = Duration::from_secs(60);
        let mut path = Path::new(&format!("closed-{slow}"), behaviors).await;
        let mut session = path.open();
        timeout(Duration::from_secs(20), async {
            while path.machines[slow].record().is_empty() {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("a login");
        session.handle.close();
        let started = Instant::now();
        session.ends(Stop::Target, EndReason::ClosedByUser).await;
        assert!(started.elapsed() < Duration::from_secs(1));
        path.wait_until_left(slow + 1).await;
    }
}

#[tokio::test]
async fn lets_go_of_every_login_as_soon_as_it_is_over() {
    let mut path = Path::new("released", [Behavior::default(); 2]).await;
    let key = |name| {
        let key = generate_key(name, &["-t", "ed25519", "-N", ""]);
        Arc::new(load_private_key(&key).unwrap())
    };
    let keys: [Arc<PrivateKey>; 2] = [key("released-key-0"), key("released-key-1")];
    let held = keys.each_ref().map(Arc::downgrade);
    let [first, second] = keys;
    path.options().jump_hosts[0].login.key = Some(first);
    path.options().target.login.key = Some(second);
    path.options().target.known_host_keys.clear();
    let mut session = path.open();
    let event = session.next().await;
    let SessionEvent::HostKey { prompt, .. } = event else {
        panic!("expected the host key, got {event:?}");
    };
    assert_eq!(path.machines[0].record()[0], "login user-0 with a key");
    assert!(held[0].upgrade().is_none());
    assert!(held[1].upgrade().is_some());
    prompt.reject();
    session.ends(Stop::Target, EndReason::HostKeyRejected).await;
    assert!(held[1].upgrade().is_none());
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        Write::write(&mut *self.0.lock().unwrap(), bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn logs_neither_addresses_nor_logins() {
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    // Everything in this test runs on one thread.
    let _guard = tracing::subscriber::set_default(subscriber);
    for way in [Way::Open, Way::Forbidden, Way::NoRoute] {
        let jump_host = Behavior {
            way,
            ..Behavior::default()
        };
        let name = format!("logged-{}", way as usize);
        let mut path = Path::new(&name, [jump_host, Behavior::default()]).await;
        let mut session = path.open();
        let event = session.next().await;
        assert_eq!(matches!(event, SessionEvent::Connected), way == Way::Open);
        session.handle.close();
        session.handle.ended().await;
    }
    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("session ended"), "{log}");
    for hidden in ["internal", "127.0.0.1", "user-", "password-"] {
        assert!(!log.contains(hidden), "{log}");
    }
}

/// Connections inside of others can wait for each other.
#[tokio::test]
async fn goes_on_with_much_traffic_in_both_directions() {
    let size = 8;
    let mut behaviors = [Behavior::default(); 3];
    behaviors[2].program = Program::Flood(size);
    let mut path = Path::new("flood", behaviors).await;
    let mut session = path.open();
    session.connected().await;
    for index in 0..size * PIECES_PER_MIB {
        session.handle.send(piece(index));
    }
    let end = b"input arrived: true";
    let shown = timeout(
        Duration::from_secs(60),
        session.output(size * MIB + end.len()),
    );
    let shown = shown.await.expect("everything arrives in time");
    let (flood, shown_end) = shown.split_at(size * MIB);
    assert!(is_flood(flood));
    assert_eq!(shown_end, end);
}
