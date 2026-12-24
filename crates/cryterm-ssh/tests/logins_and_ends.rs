//! How a session begins and ends with Hosts that the test host is not: russh's
//! own server, which lets everyone in and refuses what a test asks it to.

mod support;

use std::{
    borrow::Cow,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Weak},
    time::Duration,
};

use cryterm_ssh::{
    EndReason, HostKey, PrivateKey, SessionEvent, SessionEvents, SessionHandle, Stop,
    load_private_key, open,
};
use russh::{
    Channel, ChannelId, MethodKind, Pty, cipher,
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
    /// What every terminal is to be like.
    modes: mpsc::UnboundedSender<Vec<(Pty, u32)>>,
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
            // Nothing else either.
            return Ok(Auth::Reject {
                proceed_with_methods: Some([MethodKind::PublicKey].as_slice().into()),
                partial_success: false,
            });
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
        modes: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.modes.send(modes.to_vec()).unwrap();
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
    modes: mpsc::UnboundedReceiver<Vec<(Pty, u32)>>,
    host: AbortHandle,
    /// Leads to the private key for as long as anybody has it.
    key: Weak<PrivateKey>,
}

impl Connection {
    /// `name` is for the files of this test.
    async fn open(name: &str, key: &Path, refuses: Option<Step>, mut config: Config) -> Self {
        let host_key = generate_key(&format!("{name}-host"), &["-t", "ed25519", "-N", ""]);
        config.keys = vec![load_private_key(&host_key).unwrap()];
        Self::open_with(key, refuses, config, Vec::new()).await
    }

    /// The Host has the keys in `config`, of which `known` are confirmed.
    async fn open_with(
        key: &Path,
        refuses: Option<Step>,
        config: Config,
        known: Vec<HostKey>,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (login_sender, logins) = mpsc::unbounded_channel();
        let (mode_sender, modes) = mpsc::unbounded_channel();
        let host = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let host = Host {
                refuses,
                logins: login_sender,
                modes: mode_sender,
            };
            // The server runs in a task that cannot be aborted, but losing its
            // connection ends it.
            let (mut near, far) = tokio::io::duplex(1024);
            tokio::spawn(server::run_stream(Arc::new(config), far, host));
            // Fails when either side hangs up.
            let _ = tokio::io::copy_bidirectional(&mut stream, &mut near).await;
        });
        let mut options = options(port, key);
        options.target.known_host_keys = known;
        let key = Arc::downgrade(options.target.login.key.as_ref().unwrap());
        let (handle, events) = open(options, &Handle::current());
        Self {
            handle,
            events,
            logins,
            modes,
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
        let SessionEvent::HostKey {
            stop: Stop::Target,
            prompt,
        } = event
        else {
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
async fn tells_the_host_what_backspace_sends() {
    let key = generate_key("erase", &["-t", "ed25519", "-N", ""]);
    let mut connection = Connection::open("erase", &key, None, Config::default()).await;
    assert!(matches!(connection.accept().await, SessionEvent::Connected));
    let modes = connection.modes.try_recv().expect("a terminal");
    assert!(modes.contains(&(Pty::VERASE, 0x08)), "{modes:?}");
    assert!(modes.contains(&(Pty::IUTF8, 1)), "{modes:?}");
}

#[tokio::test]
async fn tells_when_the_host_opens_no_shell_after_the_login() {
    let key = generate_key("refused", &["-t", "ed25519", "-N", ""]);
    for step in [Step::Channel, Step::Terminal, Step::Shell] {
        let name = format!("refused-{step:?}");
        let mut connection = Connection::open(&name, &key, Some(step), Config::default()).await;
        let event = connection.accept().await;
        assert!(
            matches!(
                event,
                SessionEvent::Ended {
                    stop: Stop::Target,
                    reason: EndReason::ShellRefused
                }
            ),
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
        let SessionEvent::HostKey {
            stop: Stop::Target,
            prompt,
        } = event
        else {
            panic!("expected the host key, got {event:?}");
        };
        assert!(connection.key.upgrade().is_some());
        prompt.accept();
        let event = connection.next().await;
        let is_expected = match refuses {
            None => matches!(event, SessionEvent::Connected),
            Some(_) => matches!(
                event,
                SessionEvent::Ended {
                    stop: Stop::Target,
                    reason: EndReason::AuthenticationRejected
                }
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
        matches!(
            event,
            SessionEvent::Ended {
                stop: Stop::Target,
                reason: EndReason::NegotiationFailed
            }
        ),
        "{event:?}"
    );
}

/// OpenSSH does so after two minutes.
#[tokio::test]
async fn tells_when_the_host_hangs_up_before_its_key_is_accepted() {
    let key = generate_key("impatient", &["-t", "ed25519", "-N", ""]);
    let mut connection = Connection::open("impatient", &key, None, Config::default()).await;
    let event = connection.next().await;
    let SessionEvent::HostKey {
        stop: Stop::Target,
        prompt,
    } = event
    else {
        panic!("expected the host key, got {event:?}");
    };
    connection.host.abort();
    tokio::time::sleep(Duration::from_millis(200)).await;
    prompt.accept();
    let event = connection.next().await;
    assert!(
        matches!(
            event,
            SessionEvent::Ended {
                stop: Stop::Target,
                reason: EndReason::ConnectionLost
            }
        ),
        "{event:?}"
    );
}

#[tokio::test]
async fn ends_when_the_host_hangs_up_while_the_owner_decides() {
    let key = generate_key("undecided", &["-t", "ed25519", "-N", ""]);
    let mut connection = Connection::open("undecided", &key, None, Config::default()).await;
    let event = connection.next().await;
    let SessionEvent::HostKey {
        stop: Stop::Target,
        prompt: _prompt,
    } = event
    else {
        panic!("expected the host key, got {event:?}");
    };
    assert!(!connection.handle.is_ended());
    connection.host.abort();
    let event = connection.next().await;
    assert!(
        matches!(
            event,
            SessionEvent::Ended {
                stop: Stop::Target,
                reason: EndReason::ConnectionLost
            }
        ),
        "{event:?}"
    );
    assert!(connection.handle.is_ended());
}

/// The keys of a Host, one of each type.
fn host_keys(name: &str) -> [PathBuf; 3] {
    [
        ["-t", "ed25519", "-b", "256"],
        ["-t", "ecdsa", "-b", "256"],
        ["-t", "rsa", "-b", "2048"],
    ]
    .map(|kind| {
        let name = format!("{name}-{}", kind[1]);
        generate_key(&name, &[kind.as_slice(), &["-N", ""]].concat())
    })
}

fn known(key: &Path) -> HostKey {
    HostKey::from_openssh(&fs::read_to_string(key.with_extension("pub")).unwrap()).unwrap()
}

fn config_with(keys: &[PathBuf]) -> Config {
    Config {
        keys: keys
            .iter()
            .map(|key| load_private_key(key).unwrap())
            .collect(),
        ..Config::default()
    }
}

#[tokio::test]
async fn recognizes_a_host_by_any_of_its_keys() {
    let key = generate_key("recognized", &["-t", "ed25519", "-N", ""]);
    let host_keys = host_keys("recognized-host");
    let all = host_keys.each_ref().map(|key| known(key));
    let [ed25519, ecdsa, rsa] = all.clone();
    for known in [vec![ed25519], vec![ecdsa], vec![rsa], all.to_vec()] {
        let types: Vec<_> = known.iter().map(|key| key.key_type().to_owned()).collect();
        let config = config_with(&host_keys);
        let mut connection = Connection::open_with(&key, None, config, known).await;
        let event = connection.next().await;
        assert!(
            matches!(event, SessionEvent::Connected),
            "{types:?}: {event:?}"
        );
    }
}

/// Whichever type it is of: a Host that has none of the known keys any more is not
/// asked about.
#[tokio::test]
async fn does_not_log_in_to_a_host_without_a_known_key() {
    let key = generate_key("replaced", &["-t", "ed25519", "-N", ""]);
    let old = host_keys("replaced-old").map(|key| known(&key));
    let new = host_keys("replaced-new");
    let [old_ed25519, ..] = old.clone();
    for (known, host_keys) in [
        (old.to_vec(), new.as_slice()),
        (vec![old_ed25519.clone()], &new[..1]),
        // Another type only.
        (vec![old_ed25519], &new[2..]),
    ] {
        let config = config_with(host_keys);
        let mut connection = Connection::open_with(&key, None, config, known).await;
        let event = connection.next().await;
        assert!(
            matches!(
                event,
                SessionEvent::Ended {
                    stop: Stop::Target,
                    reason: EndReason::HostKeyChanged
                }
            ),
            "{event:?}"
        );
        assert!(connection.logins.try_recv().is_err());
    }
}
