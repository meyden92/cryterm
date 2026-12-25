//! russh's own server on this machine, which takes a password but no key or asks
//! questions, carries Port Forwards and writes down what it gets. It needs no Docker, but
//! has no shell either.

use std::{
    borrow::Cow,
    collections::BTreeSet,
    future,
    sync::{Arc, Mutex},
    time::Duration,
};

use cryterm_ssh::load_private_key;
use cryterm_vault::{HostLogin, KnownHost, Login};
use russh::{
    Channel, ChannelId, ChannelOpenFailure, MethodKind, Pty,
    server::{self, Auth, ChannelOpenHandle, Config, Msg, PublicKeyOffer, Response, Session},
};
use tokio::{
    io::AsyncWriteExt,
    net::{TcpListener, TcpStream},
    runtime::Runtime,
    sync::watch,
    task::JoinSet,
};

use super::{
    generate_key,
    vault_host::{VaultHost, VaultKey},
};

/// What the Host asks for after the password.
pub const CODE_PROMPT: &str = "Verification code:";
pub const NEW_PASSWORD_PROMPT: &str = "New password:";
pub const NAME_PROMPT: &str = "Your name:";
pub const INSTRUCTIONS: &str = "Your password expires soon.";

/// The addresses that only this Host reaches, with the ports on this machine behind
/// them.
pub type Neighbours = Vec<(&'static str, u16)>;

/// Runs until it is dropped.
pub struct LoginHost {
    port: u16,
    /// The key of the Vault that the Host does not take.
    key: VaultKey,
    received: Arc<Mutex<Vec<String>>>,
    typed: Arc<Mutex<Vec<u8>>>,
    size: Arc<Mutex<(u32, u32)>>,
    shells: Shells,
    logins: Arc<Mutex<Logins>>,
    /// Whether the Host answers those who want to log in.
    answers: watch::Sender<bool>,
    /// Every new value ends the connections of the moment.
    hang_up: watch::Sender<()>,
    /// Whether it takes connections, or drops them at once.
    is_online: watch::Sender<bool>,
    host_key: String,
    /// The Host lives in it.
    runtime: Runtime,
}

/// The terminals that have been opened.
type Shells = Arc<Mutex<Vec<(server::Handle, ChannelId)>>>;

/// The connections that have come.
#[derive(Default)]
struct Logins {
    count: usize,
    /// How many are open.
    open: usize,
    /// Those that are open and have not logged in yet.
    unfinished: BTreeSet<usize>,
    /// How many of these there were at most.
    most: usize,
}

impl Logins {
    fn begin(&mut self) -> usize {
        self.count += 1;
        self.open += 1;
        self.unfinished.insert(self.count);
        self.most = self.most.max(self.unfinished.len());
        self.count
    }

    fn end(&mut self, connection: usize) {
        self.open -= 1;
        self.unfinished.remove(&connection);
    }
}

#[derive(Clone)]
struct Handler {
    password: &'static str,
    /// What the Host asks for after that, and the right answer to it.
    second: Option<(&'static str, &'static str)>,
    /// `None` if the Host connects nobody to others.
    neighbours: Option<Neighbours>,
    received: Arc<Mutex<Vec<String>>>,
    typed: Arc<Mutex<Vec<u8>>>,
    size: Arc<Mutex<(u32, u32)>>,
    shells: Shells,
    logins: Arc<Mutex<Logins>>,
    /// Which one it is among them.
    connection: usize,
    answers: watch::Receiver<bool>,
    /// The ports that this connection has opened. They close with it.
    listeners: Arc<Mutex<JoinSet<()>>>,
}

impl LoginHost {
    /// Takes every user with this password. For the one test that uses this name.
    pub fn new(name: &str, password: &'static str) -> Self {
        Self::start(name, password, None, None)
    }

    /// A Jump Host for these.
    pub fn leading_to(name: &str, password: &'static str, neighbours: Neighbours) -> Self {
        Self::start(name, password, None, Some(neighbours))
    }

    /// Asks for a code and a name after the password.
    pub fn with_code(name: &str, password: &'static str, code: &'static str) -> Self {
        Self::start(name, password, Some((CODE_PROMPT, code)), None)
    }

    /// Asks for a new password after the old one.
    pub fn with_expired_password(name: &str, old: &'static str, new: &'static str) -> Self {
        Self::start(name, old, Some((NEW_PASSWORD_PROMPT, new)), None)
    }

    fn start(
        name: &str,
        password: &'static str,
        second: Option<(&'static str, &'static str)>,
        neighbours: Option<Neighbours>,
    ) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let listener = runtime.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
        let port = listener.local_addr().unwrap().port();
        let host_key = load_private_key(&generate_key(&format!("{name}-host"), "")).unwrap();
        let public_key = host_key.public_key().to_openssh().unwrap();
        let config = Arc::new(Config {
            keys: vec![host_key],
            auth_rejection_time: Duration::ZERO,
            max_auth_attempts: 100,
            ..Config::default()
        });
        let received = Arc::default();
        let typed = Arc::default();
        let size = Arc::default();
        let shells = Shells::default();
        let logins = Arc::<Mutex<Logins>>::default();
        let answers = watch::Sender::new(true);
        let handler = Handler {
            password,
            second,
            neighbours,
            received: Arc::clone(&received),
            typed: Arc::clone(&typed),
            size: Arc::clone(&size),
            shells: Arc::clone(&shells),
            logins: Arc::clone(&logins),
            connection: 0,
            answers: answers.subscribe(),
            listeners: Arc::default(),
        };
        let hang_up = watch::Sender::new(());
        let sender = hang_up.clone();
        let is_online = watch::Sender::new(true);
        let online = is_online.subscribe();
        runtime.spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let (near, far) = tokio::io::duplex(1024);
                // Before anyone can see the connection and end it.
                let mut hang_up = sender.subscribe();
                let logins = Arc::clone(&handler.logins);
                let connection = logins.lock().unwrap().begin();
                let handler = Handler {
                    connection,
                    listeners: Arc::default(),
                    ..handler.clone()
                };
                if !*online.borrow() {
                    logins.lock().unwrap().end(connection);
                    continue;
                }
                tokio::spawn(server::run_stream(config.clone(), far, handler));
                tokio::spawn(async move {
                    let (mut from_app, mut to_app) = stream.into_split();
                    let (mut from_host, mut to_host) = tokio::io::split(near);
                    let answering = async {
                        let _ = tokio::io::copy(&mut from_host, &mut to_app).await;
                        let _ = to_app.shutdown().await;
                        future::pending::<()>().await;
                    };
                    tokio::select! {
                        // Ends when the app is gone, also while the Host lets it wait.
                        _ = tokio::io::copy(&mut from_app, &mut to_host) => {}
                        _ = hang_up.changed() => {}
                        () = answering => {}
                    }
                    logins.lock().unwrap().end(connection);
                });
            }
        });
        Self {
            port,
            key: VaultKey::generate(&format!("{name}-key")),
            received,
            typed,
            size,
            shells,
            logins,
            answers,
            hang_up,
            runtime,
            is_online,
            host_key: public_key,
        }
    }

    /// A Host of the Vault that logs in here as `alice` and has neither a key nor a
    /// password.
    pub fn target(&self, name: &str) -> VaultHost {
        let mut host = VaultHost::new("127.0.0.1", self.port, "", self.key.clone()).named(name);
        host.login = HostLogin::Own(Login {
            user: "alice".to_owned(),
            key: None,
            password: None,
        });
        host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// What is in the Vault once the user trusts this Host.
    pub fn known(&self) -> KnownHost {
        KnownHost {
            address: "127.0.0.1".to_owned(),
            port: self.port,
            jump_host: None,
            keys: vec![self.host_key.clone()],
        }
    }

    /// Every key, every password with its user, and every answer.
    pub fn received(&self) -> Vec<String> {
        self.received.lock().unwrap().clone()
    }

    /// What has come from the terminals.
    pub fn typed(&self) -> String {
        String::from_utf8(self.typed.lock().unwrap().clone()).unwrap()
    }

    /// Writes this to every terminal.
    pub fn write(&self, output: &str) {
        for (session, channel) in self.shells.lock().unwrap().iter() {
            let output = output.as_bytes().to_vec();
            // Fails when the connection is over.
            let _ = self.runtime.block_on(session.data(*channel, output));
        }
    }

    /// The columns and rows that a terminal has reported last.
    pub fn size(&self) -> (u32, u32) {
        *self.size.lock().unwrap()
    }

    /// How many connections have come so far.
    pub fn connections(&self) -> usize {
        self.logins.lock().unwrap().count
    }

    /// How many connections are open.
    pub fn open_connections(&self) -> usize {
        self.logins.lock().unwrap().open
    }

    /// How many connections are open that have not logged in yet.
    pub fn unfinished_logins(&self) -> usize {
        self.logins.lock().unwrap().unfinished.len()
    }

    /// How many of these there have been at the same time.
    pub fn most_unfinished_logins(&self) -> usize {
        self.logins.lock().unwrap().most
    }

    /// Whether it answers those who want to log in, or lets them wait.
    pub fn set_answers(&self, answers: bool) {
        self.answers.send_replace(answers);
    }

    /// Ends every connection.
    pub fn hang_up(&self) {
        self.hang_up.send_replace(());
    }

    /// Ends every connection and drops new ones, until it is online again.
    pub fn set_online(&self, is_online: bool) {
        self.is_online.send_replace(is_online);
        if !is_online {
            self.hang_up();
        }
    }
}

fn rejects(method: MethodKind, partial_success: bool) -> Auth {
    Auth::Reject {
        proceed_with_methods: Some([method].as_slice().into()),
        partial_success,
    }
}

impl Handler {
    fn accept(&self) -> Auth {
        let mut logins = self.logins.lock().unwrap();
        logins.unfinished.remove(&self.connection);
        Auth::Accept
    }
}

impl server::Handler for Handler {
    type Error = russh::Error;

    async fn auth_none(&mut self, _user: &str) -> Result<Auth, Self::Error> {
        // Fails when the Host is gone.
        let _ = self.answers.wait_for(|answers| *answers).await;
        Ok(rejects(MethodKind::Password, false))
    }

    async fn auth_publickey_offered(
        &mut self,
        _user: &str,
        offer: PublicKeyOffer<'_>,
    ) -> Result<Auth, Self::Error> {
        let key = offer.public_key.fingerprint(Default::default());
        self.received.lock().unwrap().push(key.to_string());
        Ok(rejects(MethodKind::Password, false))
    }

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        let mut received = self.received.lock().unwrap();
        received.push(format!("{user}:{password}"));
        Ok(match (password == self.password, self.second) {
            (true, None) => self.accept(),
            (true, Some(_)) => rejects(MethodKind::KeyboardInteractive, true),
            (false, _) => rejects(MethodKind::Password, false),
        })
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        _user: &str,
        _submethods: &str,
        response: Option<Response<'a>>,
    ) -> Result<Auth, Self::Error> {
        if let Some(answers) = response {
            let answers = answers.map(|it| String::from_utf8(it.to_vec()).unwrap());
            let answers: Vec<_> = answers.collect();
            let is_right =
                answers.first().map(String::as_str) == self.second.map(|(_, answer)| answer);
            self.received.lock().unwrap().extend(answers);
            if is_right {
                return Ok(self.accept());
            }
        }
        Ok(Auth::Partial {
            name: "Two steps".into(),
            instructions: INSTRUCTIONS.into(),
            prompts: vec![
                (
                    Cow::Borrowed(self.second.map(|(prompt, _)| prompt).unwrap_or_default()),
                    false,
                ),
                (Cow::Borrowed(NAME_PROMPT), true),
            ]
            .into(),
        })
    }

    async fn channel_open_session(
        &mut self,
        _channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        _port: u32,
        _origin: &str,
        _origin_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        let Some(neighbours) = &self.neighbours else {
            reply
                .reject(ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return Ok(());
        };
        let Some((_, port)) = neighbours.iter().find(|(address, _)| *address == host) else {
            reply.reject(ChannelOpenFailure::ConnectFailed).await;
            return Ok(());
        };
        let Ok(mut stream) = TcpStream::connect(("127.0.0.1", *port)).await else {
            reply.reject(ChannelOpenFailure::ConnectFailed).await;
            return Ok(());
        };
        reply.accept().await;
        tokio::spawn(async move {
            let mut channel = channel.into_stream();
            // Fails when either side hangs up.
            let _ = tokio::io::copy_bidirectional(&mut channel, &mut stream).await;
        });
        Ok(())
    }

    async fn tcpip_forward(
        &mut self,
        address: &str,
        port: &mut u32,
        session: &mut Session,
    ) -> Result<bool, Self::Error> {
        let port = *port;
        let Ok(listener) = TcpListener::bind((address, port as u16)).await else {
            return Ok(false);
        };
        let (address, handle) = (address.to_owned(), session.handle());
        self.listeners.lock().unwrap().spawn(async move {
            loop {
                let (mut stream, from) = listener.accept().await.unwrap();
                let (origin, origin_port) = (from.ip().to_string(), from.port().into());
                let channel =
                    handle.channel_open_forwarded_tcpip(&address, port, origin, origin_port);
                let Ok(channel) = channel.await else {
                    continue;
                };
                tokio::spawn(async move {
                    let mut channel = channel.into_stream();
                    // Fails when either side hangs up.
                    let _ = tokio::io::copy_bidirectional(&mut channel, &mut stream).await;
                });
            }
        });
        Ok(true)
    }

    async fn cancel_tcpip_forward(
        &mut self,
        _address: &str,
        _port: u32,
        _session: &mut Session,
    ) -> Result<bool, Self::Error> {
        self.listeners.lock().unwrap().abort_all();
        Ok(true)
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _term: &str,
        columns: u32,
        rows: u32,
        _pixel_width: u32,
        _pixel_height: u32,
        _modes: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        *self.size.lock().unwrap() = (columns, rows);
        session.channel_success(channel)
    }

    async fn window_change_request(
        &mut self,
        _channel: ChannelId,
        columns: u32,
        rows: u32,
        _pixel_width: u32,
        _pixel_height: u32,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        *self.size.lock().unwrap() = (columns, rows);
        Ok(())
    }

    async fn data(
        &mut self,
        _channel: ChannelId,
        data: &[u8],
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.typed.lock().unwrap().extend(data);
        Ok(())
    }

    /// Such as SFTP, which it does not have.
    async fn subsystem_request(
        &mut self,
        channel: ChannelId,
        _name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_failure(channel)
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let shell = (session.handle(), channel);
        self.shells.lock().unwrap().push(shell);
        session.channel_success(channel)
    }
}
