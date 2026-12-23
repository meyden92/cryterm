//! How a session begins and ends with Hosts that the test host is not: russh's
//! own server, which lets everyone in and refuses what a test asks it to.

mod support;

use std::{
    borrow::Cow,
    path::Path,
    sync::{Arc, Weak},
    time::Duration,
};

use cryterm_ssh::{
    EndReason, PrivateKey, SessionEvent, SessionEvents, SessionHandle, load_private_key, open,
};
use russh::{
    Channel, ChannelId, Pty, cipher,
    keys::{Algorithm, HashAlg},
    server::{self, Auth, ChannelOpenHandle, Config, Msg, Session, VerifiedPublicKey},
};
use tokio::{net::TcpListener, runtime::Handle, sync::mpsc, task::AbortHandle, time::timeout};

use support::{generate_key, options};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Login,
    Channel,
    Terminal,
    Shell,
}

struct Host {
    refuses: Option<Step>,
    /// The algorithm of every signature that has let someone in.
    logins: mpsc::UnboundedSender<Algorithm>,
}

impl Host {
    fn answer(
        &self,
        step: Step,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), russh::Error> {
        if self.refuses == Some(step) {
            session.channel_failure(channel)
        } else {
            session.channel_success(channel)
        }
    }
}

impl server::Handler for Host {
    type Error = russh::Error;

    async fn auth_publickey(
        &mut self,
        _user: &str,
        key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        if self.refuses == Some(Step::Login) {
            return Ok(Auth::reject());
        }
        self.logins.send(key.algorithm.clone()).unwrap();
        Ok(Auth::Accept)
    }

    async fn channel_open_session(
        &mut self,
        _channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        // Without an answer the channel is rejected.
        if self.refuses != Some(Step::Channel) {
            reply.accept().await;
        }
        Ok(())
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
        self.answer(Step::Terminal, channel, session)
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.answer(Step::Shell, channel, session)
    }
}

/// A session with a [`Host`].
struct Connection {
    handle: SessionHandle,
    events: SessionEvents,
    logins: mpsc::UnboundedReceiver<Algorithm>,
    host: AbortHandle,
    /// Leads to the private key for as long as anybody has it.
    key: Weak<PrivateKey>,
}

impl Connection {
    /// `name` is for the files of this test.
    async fn open(name: &str, key: &Path, refuses: Option<Step>, mut config: Config) -> Self {
        let host_key = generate_key(&format!("{name}-host"), &["-t", "ed25519", "-N", ""]);
        config.keys = vec![load_private_key(&host_key).unwrap()];
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (login_sender, logins) = mpsc::unbounded_channel();
        let host = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let host = Host {
                refuses,
                logins: login_sender,
            };
            // The server runs in a task that cannot be aborted, but losing its
            // connection ends it.
            let (mut near, far) = tokio::io::duplex(1024);
            tokio::spawn(server::run_stream(Arc::new(config), far, host));
            // Fails when either side hangs up.
            let _ = tokio::io::copy_bidirectional(&mut stream, &mut near).await;
        });
        let options = options(port, key);
        let key = Arc::downgrade(&options.key);
        let (handle, events) = open(options, &Handle::current());
        Self {
            handle,
            events,
            logins,
            host: host.abort_handle(),
            key,
        }
    }

    async fn next(&mut self) -> SessionEvent {
        timeout(Duration::from_secs(20), self.events.next())
            .await
            .expect("something happens")
            .expect("the session has not ended yet")
    }

    /// Accepts the host key and returns what comes next.
    async fn accept(&mut self) -> SessionEvent {
        let event = self.next().await;
        let SessionEvent::HostKey(prompt) = event else {
            panic!("expected the host key, got {event:?}");
        };
        prompt.accept();
        self.next().await
    }
}

#[tokio::test]
async fn logs_in_with_every_supported_key_type() {
    let rsa = |hash| Algorithm::Rsa { hash: Some(hash) };
    let mut only_sha256 = Config::default();
    only_sha256.preferred.key = Cow::Owned(vec![Algorithm::Ed25519, rsa(HashAlg::Sha256)]);
    for (name, arguments, config, algorithm) in [
        (
            "ed25519",
            ["-t", "ed25519"].as_slice(),
            Config::default(),
            "ssh-ed25519",
        ),
        (
            "ecdsa-256",
            &["-t", "ecdsa", "-b", "256"],
            Config::default(),
            "ecdsa-sha2-nistp256",
        ),
        (
            "ecdsa-384",
            &["-t", "ecdsa", "-b", "384"],
            Config::default(),
            "ecdsa-sha2-nistp384",
        ),
        (
            "ecdsa-521",
            &["-t", "ecdsa", "-b", "521"],
            Config::default(),
            "ecdsa-sha2-nistp521",
        ),
        (
            "rsa",
            &["-t", "rsa", "-b", "2048"],
            Config::default(),
            "rsa-sha2-512",
        ),
        (
            "rsa-sha-256",
            &["-t", "rsa", "-b", "2048"],
            only_sha256,
            "rsa-sha2-256",
        ),
    ] {
        let name = format!("login-{name}");
        let key = generate_key(&name, &[arguments, &["-N", ""]].concat());
        let mut connection = Connection::open(&name, &key, None, config).await;
        let event = connection.accept().await;
        assert!(
            matches!(event, SessionEvent::Connected),
            "{name}: {event:?}"
        );
        let used = connection.logins.try_recv().expect("a login");
        assert_eq!(used.as_str(), algorithm);
    }
}

#[tokio::test]
async fn tells_when_the_host_opens_no_shell_after_the_login() {
    let key = generate_key("refused", &["-t", "ed25519", "-N", ""]);
    for step in [Step::Channel, Step::Terminal, Step::Shell] {
        let name = format!("refused-{step:?}");
        let mut connection = Connection::open(&name, &key, Some(step), Config::default()).await;
        let event = connection.accept().await;
        assert!(
            matches!(event, SessionEvent::Ended(EndReason::ShellRefused)),
            "{step:?}: {event:?}"
        );
    }
}

#[tokio::test]
async fn lets_go_of_the_private_key_as_soon_as_the_login_is_over() {
    let key = generate_key("released", &["-t", "ed25519", "-N", ""]);
    for refuses in [None, Some(Step::Login)] {
        let name = format!("released-{refuses:?}");
        let mut connection = Connection::open(&name, &key, refuses, Config::default()).await;
        let event = connection.next().await;
        let SessionEvent::HostKey(prompt) = event else {
            panic!("expected the host key, got {event:?}");
        };
        assert!(connection.key.upgrade().is_some());
        prompt.accept();
        let event = connection.next().await;
        let is_expected = match refuses {
            None => matches!(event, SessionEvent::Connected),
            Some(_) => matches!(
                event,
                SessionEvent::Ended(EndReason::AuthenticationRejected)
            ),
        };
        assert!(is_expected, "{refuses:?}: {event:?}");
        assert!(connection.key.upgrade().is_none(), "{refuses:?}");
    }
}

#[tokio::test]
async fn tells_when_the_host_has_no_algorithm_in_common() {
    let key = generate_key("incompatible", &["-t", "ed25519", "-N", ""]);
    let mut config = Config::default();
    config.preferred.cipher = Cow::Borrowed(&[cipher::AES_128_GCM]);
    let mut connection = Connection::open("incompatible", &key, None, config).await;
    let event = connection.next().await;
    assert!(
        matches!(event, SessionEvent::Ended(EndReason::NegotiationFailed)),
        "{event:?}"
    );
}

/// OpenSSH does so after two minutes.
#[tokio::test]
async fn tells_when_the_host_hangs_up_before_its_key_is_accepted() {
    let key = generate_key("impatient", &["-t", "ed25519", "-N", ""]);
    let mut connection = Connection::open("impatient", &key, None, Config::default()).await;
    let event = connection.next().await;
    let SessionEvent::HostKey(prompt) = event else {
        panic!("expected the host key, got {event:?}");
    };
    connection.host.abort();
    tokio::time::sleep(Duration::from_millis(200)).await;
    prompt.accept();
    let event = connection.next().await;
    assert!(
        matches!(event, SessionEvent::Ended(EndReason::ConnectionLost)),
        "{event:?}"
    );
}

#[tokio::test]
async fn ends_when_the_host_hangs_up_while_the_owner_decides() {
    let key = generate_key("undecided", &["-t", "ed25519", "-N", ""]);
    let mut connection = Connection::open("undecided", &key, None, Config::default()).await;
    let event = connection.next().await;
    let SessionEvent::HostKey(_prompt) = event else {
        panic!("expected the host key, got {event:?}");
    };
    assert!(!connection.handle.is_ended());
    connection.host.abort();
    let event = connection.next().await;
    assert!(
        matches!(event, SessionEvent::Ended(EndReason::ConnectionLost)),
        "{event:?}"
    );
    assert!(connection.handle.is_ended());
}
