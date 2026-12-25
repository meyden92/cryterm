//! Hosts for port forwards: russh's own server, which writes down what it gets.

use std::{
    collections::HashMap,
    future::pending,
    io,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use cryterm_ssh::{
    Activity, Endpoint, ForwardEnd, ForwardEvent, ForwardEvents, ForwardHandle, ForwardOptions,
    ForwardRule, Hop, HostKey, Login, SessionTimings, load_private_key, open_forward,
};
use russh::{
    Channel, ChannelOpenFailure, MethodKind,
    server::{self, Auth, ChannelOpenHandle, Config, Msg, Session},
};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _, copy_bidirectional},
    net::{TcpListener, TcpStream},
    runtime::Handle,
    sync::{mpsc, watch},
    time::{sleep, timeout},
};
use tracing::subscriber::DefaultGuard;
use zeroize::Zeroizing;

use super::generate_key;

/// The Host forbids connections to it.
pub const FORBIDDEN: &str = "forbidden.internal";
/// The Host cannot reach it.
pub const UNREACHABLE: &str = "unreachable.internal";
/// The name of a [`Machine`] for the one before it.
pub const NEXT: &str = "next.internal";

const PASSWORD: &str = "an invented password";

/// What the network between CryTerm and a [`Machine`] does.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Network {
    Works,
    /// Nothing gets through, and nobody is told.
    Silent,
    /// Every connection breaks.
    Broken,
}

/// A Host that lets in who has its password, as often as they come.
pub struct Machine {
    pub port: u16,
    pub key: HostKey,
    host: Host,
    network: watch::Sender<Network>,
}

/// What a machine knows and does.
#[derive(Clone, Default)]
struct Host {
    /// Where the names lead to that only this machine knows.
    names: Arc<Mutex<HashMap<String, u16>>>,
    refuses_ports: bool,
    record: Arc<Mutex<Vec<String>>>,
    /// Of the last one who has logged in.
    session: Arc<Mutex<Option<server::Handle>>>,
}

impl Machine {
    pub async fn start(name: &str) -> Self {
        Self::start_with(name, Host::default()).await
    }

    /// One that opens no port for anyone.
    pub async fn start_without_ports(name: &str) -> Self {
        let host = Host {
            refuses_ports: true,
            ..Host::default()
        };
        Self::start_with(name, host).await
    }

    async fn start_with(name: &str, host: Host) -> Self {
        let key = generate_key(name, &["-t", "ed25519", "-N", ""]);
        let key = load_private_key(&key).unwrap();
        let public = HostKey::from_openssh(&key.public_key().to_openssh().unwrap()).unwrap();
        let config = Arc::new(Config {
            keys: vec![key],
            auth_rejection_time: Duration::ZERO,
            // Like OpenSSH with AES, so that CryTerm's own limits show.
            limits: russh::Limits {
                rekey_write_limit: usize::MAX,
                rekey_read_limit: usize::MAX,
                rekey_time_limit: Duration::MAX,
            },
            ..Config::default()
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (network, is_network) = watch::channel(Network::Works);
        let handler = host.clone();
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut network = is_network.clone();
                let (mut near, far) = tokio::io::duplex(64 * 1024);
                tokio::spawn(server::run_stream(config.clone(), far, handler.clone()));
                tokio::spawn(async move {
                    tokio::select! {
                        _ = copy_bidirectional(&mut stream, &mut near) => {}
                        _ = network.wait_for(|network| *network != Network::Works) => {}
                    }
                    let is_broken = |network: &Network| *network == Network::Broken;
                    if *network.borrow() == Network::Silent {
                        let _ = network.wait_for(is_broken).await;
                    }
                });
            }
        });
        Self {
            port,
            key: public,
            host,
            network,
        }
    }

    /// Lets this machine reach a port of this device by a name.
    pub fn knows(&self, name: &str, port: u16) {
        let mut names = self.host.names.lock().unwrap();
        names.insert(name.to_owned(), port);
    }

    pub fn record(&self) -> Vec<String> {
        self.host.record.lock().unwrap().clone()
    }

    pub fn goes_silent(&self) {
        self.network.send_replace(Network::Silent);
    }

    pub fn breaks(&self) {
        self.network.send_replace(Network::Broken);
    }

    /// To open channels as this machine.
    pub fn session(&self) -> server::Handle {
        let session = self.host.session.lock().unwrap();
        session.clone().expect("somebody has logged in")
    }

    pub fn hop(&self) -> Hop {
        Hop {
            host: "127.0.0.1".to_owned(),
            port: self.port,
            login: Login {
                user: "test".to_owned(),
                key: None,
                password: Some(Zeroizing::new(PASSWORD.to_owned())),
            },
            known_host_keys: vec![self.key.clone()],
        }
    }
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

    async fn auth_password(&mut self, _user: &str, password: &str) -> Result<Auth, Self::Error> {
        self.write_down("login");
        Ok(match password == PASSWORD {
            true => Auth::Accept,
            false => Auth::reject(),
        })
    }

    async fn auth_succeeded(&mut self, session: &mut Session) -> Result<(), Self::Error> {
        *self.session.lock().unwrap() = Some(session.handle());
        Ok(())
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        origin: &str,
        origin_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.write_down(format!("way to {host}:{port} from {origin}:{origin_port}"));
        if host == FORBIDDEN {
            let reason = ChannelOpenFailure::AdministrativelyProhibited;
            reply.reject(reason).await;
            return Ok(());
        }
        let next = self.names.lock().unwrap().get(host).copied();
        let Some(next) = next else {
            reply.reject(ChannelOpenFailure::ConnectFailed).await;
            return Ok(());
        };
        tokio::spawn(async move {
            let stream = TcpStream::connect(("127.0.0.1", next)).await.unwrap();
            reply.accept().await;
            carry(channel, stream).await;
        });
        Ok(())
    }

    async fn tcpip_forward(
        &mut self,
        address: &str,
        port: &mut u32,
        _session: &mut Session,
    ) -> Result<bool, Self::Error> {
        self.write_down(format!("opens {address}:{port}"));
        Ok(!self.refuses_ports)
    }

    async fn cancel_tcpip_forward(
        &mut self,
        address: &str,
        port: u32,
        _session: &mut Session,
    ) -> Result<bool, Self::Error> {
        self.write_down(format!("closes {address}:{port}"));
        Ok(true)
    }
}

/// Until both sides have finished, or one of them has hung up. Keeps everything that
/// CryTerm sends: russh's server writes nothing while a channel has no room, and OpenSSH
/// does not let one channel hold up the others.
async fn carry(channel: Channel<Msg>, stream: TcpStream) {
    let (mut from_channel, mut to_channel) = tokio::io::split(channel.into_stream());
    let (mut from_stream, mut to_stream) = stream.into_split();
    let (keep, mut kept) = mpsc::unbounded_channel();
    let receiving = async {
        let mut bytes = vec![0; 32 * 1024];
        while let Ok(count @ 1..) = from_channel.read(&mut bytes).await {
            keep.send(bytes[..count].to_vec()).unwrap();
        }
        drop(keep);
        pending().await
    };
    let there = async {
        while let Some(bytes) = kept.recv().await {
            to_stream.write_all(&bytes).await?;
        }
        to_stream.shutdown().await
    };
    let back = async {
        tokio::io::copy(&mut from_stream, &mut to_channel).await?;
        to_channel.shutdown().await
    };
    // Fails when either side hangs up.
    tokio::select! {
        () = receiving => {}
        _ = async { tokio::try_join!(there, back) } => {}
    }
}

/// What CryTerm logs on this thread, of every level, as long as this lives. What russh
/// logs is not in it.
pub struct Log {
    text: LogText,
    _guard: DefaultGuard,
}

impl Log {
    pub fn begin() -> Self {
        let text = LogText::default();
        let writer = text.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            // Its digits could be those of a port.
            .without_time()
            .with_writer(move || writer.clone())
            .finish();
        Self {
            text,
            _guard: tracing::subscriber::set_default(subscriber),
        }
    }

    pub fn text(&self) -> String {
        String::from_utf8(self.text.0.lock().unwrap().clone()).unwrap()
    }
}

#[derive(Clone, Default)]
struct LogText(Arc<Mutex<Vec<u8>>>);

impl io::Write for LogText {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        io::Write::write(&mut *self.0.lock().unwrap(), bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn endpoint(address: &str, port: u16) -> Endpoint {
    Endpoint {
        address: address.to_owned(),
        port,
    }
}

/// A port that is free, at least right now.
pub async fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    listener.local_addr().unwrap().port()
}

/// Options for a port forward over all but the last of the machines to that one.
pub fn options(machines: &[&Machine], rule: ForwardRule) -> ForwardOptions {
    let hops = machines.iter().enumerate().map(|(index, machine)| {
        let mut hop = machine.hop();
        if let Some(before) = index.checked_sub(1) {
            machines[before].knows(NEXT, machine.port);
            hop.host = NEXT.to_owned();
        }
        hop
    });
    let mut hops: Vec<_> = hops.collect();
    ForwardOptions {
        target: hops.pop().unwrap(),
        jump_hosts: hops,
        rule,
        timings: SessionTimings::default(),
    }
}

/// How long a program that does not read may hold up the others. After ten seconds it has
/// to make way, but macOS takes a little more of its data after the first five, from when
/// on they count anew.
pub const LONGEST_HOLD_UP: Duration = Duration::from_secs(match cfg!(target_os = "macos") {
    true => 20,
    false => 12,
});

/// A port forward that somebody has started.
pub struct Forward {
    pub handle: ForwardHandle,
    pub events: ForwardEvents,
}

impl Forward {
    pub fn start(options: ForwardOptions) -> Self {
        let (handle, events) = open_forward(options, &Handle::current());
        Self { handle, events }
    }

    /// Starts one and waits until it runs.
    pub async fn running(options: ForwardOptions) -> Self {
        let mut forward = Self::start(options);
        let event = forward.next().await;
        assert!(matches!(event, ForwardEvent::Running), "{event:?}");
        forward
    }

    pub async fn next(&mut self) -> ForwardEvent {
        timeout(Duration::from_secs(20), self.events.next())
            .await
            .expect("something happens")
            .expect("the port forward has not ended yet")
    }

    pub async fn ends(&mut self, expected: ForwardEnd) {
        let event = self.next().await;
        let ForwardEvent::Ended(end) = event else {
            panic!("expected the end, got {event:?}");
        };
        assert_eq!(end, expected);
        assert!(self.handle.is_ended());
        assert!(self.events.next().await.is_none());
    }

    /// Waits until the activity is as expected.
    pub async fn shows(&self, what: &str, is_expected: impl Fn(&Activity) -> bool) -> Activity {
        let expected = async {
            loop {
                let activity = self.handle.activity();
                if is_expected(&activity) {
                    break activity;
                }
                sleep(Duration::from_millis(5)).await;
            }
        };
        let shown = timeout(Duration::from_secs(20), expected).await;
        shown.unwrap_or_else(|_| panic!("{what}, not {:?}", self.handle.activity()))
    }

    /// Waits until a program that does not read holds up everything. How much finds room
    /// on the way until then, and how fast, depends on the system.
    pub async fn stands_still(&self) {
        let is_still = async {
            let mut before = 0;
            let mut since = Instant::now();
            // Windows rests for up to two seconds before it takes more.
            while since.elapsed() < Duration::from_secs(3) {
                sleep(Duration::from_millis(100)).await;
                let received = self.handle.activity().received;
                // The port forward itself keeps that much.
                if received < 4 * 1024 * 1024 || received != before {
                    since = Instant::now();
                }
                before = received;
            }
        };
        let stands_still = timeout(Duration::from_secs(20), is_still).await;
        stands_still.unwrap_or_else(|_| panic!("it goes on: {:?}", self.handle.activity()));
    }
}

/// A server on this device that does the same for everyone. Returns its port.
pub async fn serve<F: Future<Output = ()> + Send + 'static>(
    act: impl Fn(TcpStream) -> F + Send + 'static,
) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            tokio::spawn(act(stream));
        }
    });
    port
}

/// A server that sends back what it gets, until that has ended.
pub async fn echo() -> u16 {
    serve(|mut stream| async move {
        let (mut from, mut to) = stream.split();
        let _ = tokio::io::copy(&mut from, &mut to).await;
        let _ = to.shutdown().await;
    })
    .await
}

/// A server that sends without an end to everyone.
pub async fn endless() -> u16 {
    serve(|mut stream| async move {
        let bytes = vec![7; 64 * 1024];
        while stream.write_all(&bytes).await.is_ok() {}
    })
    .await
}

/// A server that says nothing and keeps everyone.
pub async fn silent() -> u16 {
    serve(|stream| async move {
        pending::<()>().await;
        drop(stream);
    })
    .await
}

pub async fn connect(port: u16) -> TcpStream {
    TcpStream::connect(("127.0.0.1", port)).await.unwrap()
}

/// Sends something and waits until exactly that comes back.
pub async fn echoes(stream: &mut TcpStream, bytes: &[u8]) {
    stream.write_all(bytes).await.unwrap();
    let mut echo = vec![0; bytes.len()];
    let reading = timeout(Duration::from_secs(20), stream.read_exact(&mut echo));
    reading.await.expect("an echo").unwrap();
    assert!(echo == bytes, "the echo is different");
}

/// Everything until the other side has finished.
pub async fn rest(stream: &mut TcpStream) -> Vec<u8> {
    let mut rest = Vec::new();
    let reading = timeout(Duration::from_secs(20), stream.read_to_end(&mut rest));
    reading.await.expect("the end").unwrap();
    rest
}

/// Bytes in which nothing can be missing or in another place unnoticed.
pub fn numbers(first: u64, count: usize) -> Vec<u8> {
    let numbers = first..first + count as u64 / 8;
    numbers.flat_map(u64::to_be_bytes).collect()
}
