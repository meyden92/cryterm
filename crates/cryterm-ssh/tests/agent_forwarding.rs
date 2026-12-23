//! The agent that a Host gets, seen from the Host: russh's own server opens the
//! channels and speaks the protocol of the agent.

mod support;

use std::{sync::Arc, time::Duration};

use cryterm_ssh::{
    EndReason, PrivateKey, PublicKey, SessionEvent, SessionEvents, SessionHandle, SignaturePrompt,
    SignaturePurpose, Stop, load_private_key, open,
};
use russh::{
    Channel, ChannelId, ChannelMsg, Pty,
    keys::{
        Algorithm, HashAlg,
        agent::{AgentIdentity, client::AgentClient},
        signature::Verifier,
    },
    server::{self, Auth, ChannelOpenHandle, Msg, Session, VerifiedPublicKey},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    runtime,
    sync::mpsc,
    time::{sleep, timeout},
};

use support::{generate_key, options};

const FAILURE: &[u8] = &[5];
const REQUEST_IDENTITIES: &[u8] = &[11];

/// Lets everyone in and repeats what the shell gets.
struct Host {
    allows_forwarding: bool,
    /// The channel of the shell. The others are for the agent.
    shell: Option<ChannelId>,
    /// Gets what opens channels once the shell runs.
    running: mpsc::UnboundedSender<server::Handle>,
    /// One for each request to forward the agent.
    requests: mpsc::UnboundedSender<()>,
}

impl server::Handler for Host {
    type Error = russh::Error;

    async fn auth_publickey(
        &mut self,
        _user: &str,
        _key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        Ok(Auth::Accept)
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

    async fn agent_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<bool, Self::Error> {
        self.requests.send(()).unwrap();
        if self.allows_forwarding {
            session.channel_success(channel)?;
        } else {
            session.channel_failure(channel)?;
        }
        Ok(self.allows_forwarding)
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
        session.channel_success(channel)
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        self.shell = Some(channel);
        self.running.send(session.handle()).unwrap();
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if self.shell == Some(channel) {
            session.data(channel, data.to_vec())?;
        }
        Ok(())
    }
}

/// A session whose shell runs, and the Host.
struct Connection {
    session: SessionHandle,
    events: SessionEvents,
    host: server::Handle,
    /// How often the session has asked to forward the agent.
    requests: usize,
}

impl Connection {
    /// `name` is for the files of this test.
    async fn open(name: &str, forwarded: &[&PrivateKey], allows_forwarding: bool) -> Self {
        let key = generate_key(&format!("agent-{name}"), &["-t", "ed25519", "-N", ""]);
        let config = Arc::new(server::Config {
            keys: vec![load_private_key(&key).unwrap()],
            ..server::Config::default()
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (running, mut handles) = mpsc::unbounded_channel();
        let (request_sender, mut requests) = mpsc::unbounded_channel();
        let host = Host {
            allows_forwarding,
            shell: None,
            running,
            requests: request_sender,
        };
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let running = server::run_stream(config, stream, host).await;
            // Ends with an error when the test is over.
            let _ = running.unwrap().await;
        });

        let mut options = options(port, &key);
        options.forwarded_keys = forwarded.iter().map(|key| public(key)).collect();
        let (session, mut events) = open(options, &runtime::Handle::current());
        loop {
            match events.next().await.expect("the session begins") {
                SessionEvent::HostKey {
                    stop: Stop::Target,
                    prompt,
                } => prompt.accept(),
                SessionEvent::Connected => break,
                event => panic!("expected the shell, got {event:?}"),
            }
        }
        let host = handles.recv().await.unwrap();
        Self {
            session,
            events,
            host,
            requests: std::iter::from_fn(|| requests.try_recv().ok()).count(),
        }
    }

    async fn agent(&self) -> impl AsyncStream {
        let channel = self.host.channel_open_agent().await;
        channel.expect("a channel for the agent").into_stream()
    }

    /// Asks for a signature in the background.
    async fn request(&self, key: &PrivateKey, hash: Option<HashAlg>, data: &[u8]) -> Requested {
        let mut client = AgentClient::connect(self.agent().await);
        let key = public(key);
        let data = data.to_vec();
        tokio::spawn(async move {
            let signature = client.sign_request_signature(&key, hash, &data).await;
            let signature = signature.ok()?;
            key.key_data()
                .verify(&data, &signature)
                .expect("a valid signature");
            Some(signature.algorithm())
        })
    }

    async fn next(&mut self) -> SessionEvent {
        timeout(Duration::from_secs(20), self.events.next())
            .await
            .expect("something happens")
            .expect("the session has not ended yet")
    }

    async fn asked(&mut self) -> SignaturePrompt {
        match self.next().await {
            SessionEvent::SignatureRequest(prompt) => prompt,
            event => panic!("expected a request, got {event:?}"),
        }
    }

    async fn asks_nothing(&mut self) {
        let next = timeout(Duration::from_millis(300), self.events.next()).await;
        assert!(next.is_err(), "{next:?}");
    }

    /// The shell takes input, and its output arrives.
    async fn shell_answers(&mut self) {
        self.session.send(b"still here".to_vec());
        let event = self.next().await;
        let SessionEvent::Output(output) = event else {
            panic!("expected output, got {event:?}");
        };
        assert_eq!(output, b"still here");
    }
}

/// The algorithm of the signature that the Host gets, or `None` after a failure.
type Requested = tokio::task::JoinHandle<Option<Algorithm>>;

async fn result(requested: Requested) -> Option<Algorithm> {
    let result = timeout(Duration::from_secs(20), requested).await;
    result.expect("an answer").unwrap()
}

trait AsyncStream: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin + 'static {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin + 'static> AsyncStream for T {}

fn key(name: &str, arguments: &[&str]) -> Arc<PrivateKey> {
    let name = format!("agent-{name}");
    let path = generate_key(&name, &[arguments, &["-N", ""]].concat());
    Arc::new(load_private_key(&path).unwrap())
}

fn ed25519(name: &str) -> Arc<PrivateKey> {
    key(name, &["-t", "ed25519"])
}

/// With the comment, which is not meant for the Host.
fn public(key: &PrivateKey) -> PublicKey {
    key.public_key().clone()
}

fn string(bytes: impl AsRef<[u8]>) -> Vec<u8> {
    let bytes = bytes.as_ref();
    let length = u32::try_from(bytes.len()).unwrap();
    [&length.to_be_bytes(), bytes].concat()
}

fn sign_request(key: &PrivateKey, data: &[u8], flags: u32) -> Vec<u8> {
    let key = string(public(key).to_bytes().unwrap());
    [&[13], key.as_slice(), &string(data), &flags.to_be_bytes()].concat()
}

/// Sends a message and returns the answer, or `None` when the channel is closed.
async fn exchange(agent: &mut impl AsyncStream, message: &[u8]) -> Option<Vec<u8>> {
    agent.write_all(&string(message)).await.ok()?;
    answer(agent).await
}

async fn answer(agent: &mut impl AsyncStream) -> Option<Vec<u8>> {
    let answer = async {
        let length = agent.read_u32().await.ok()?;
        let mut answer = vec![0; length as usize];
        agent.read_exact(&mut answer).await.ok()?;
        Some(answer)
    };
    let answer = timeout(Duration::from_secs(20), answer).await;
    answer.expect("an answer or the end")
}

#[tokio::test]
async fn asks_for_no_forwarding_and_takes_no_channel_without_keys() {
    let mut connection = Connection::open("off", &[], true).await;
    assert_eq!(connection.requests, 0);
    assert!(connection.host.channel_open_agent().await.is_err());
    connection.shell_answers().await;
}

#[tokio::test]
async fn shows_exactly_the_forwarded_keys_without_their_comments() {
    let (one, two, other) = (ed25519("shown-1"), ed25519("shown-2"), ed25519("hidden"));
    let mut connection = Connection::open("shown", &[&one, &two], true).await;
    assert_eq!(connection.requests, 1);
    let mut agent = AgentClient::connect(connection.agent().await);
    let shown = agent.request_identities().await.unwrap();
    let shown: Vec<_> = shown
        .iter()
        .map(|identity| match identity {
            AgentIdentity::PublicKey { key, comment } => (key.key_data().clone(), comment.as_str()),
            AgentIdentity::Certificate { .. } => panic!("expected a key"),
        })
        .collect();
    let expected = [&one, &two].map(|key| (public(key).key_data().clone(), ""));
    assert_eq!(shown, expected);

    let requested = connection.request(&other, None, b"data").await;
    assert_eq!(result(requested).await, None);
    connection.asks_nothing().await;
}

#[tokio::test]
async fn signs_with_every_supported_key_type_after_it_was_allowed() {
    let rsa = |hash| Algorithm::Rsa { hash: Some(hash) };
    for (arguments, hash, algorithm) in [
        (
            ["-t", "ed25519", "-b", "256"],
            None,
            Some(Algorithm::Ed25519),
        ),
        (["-t", "ecdsa", "-b", "256"], None, None),
        (["-t", "ecdsa", "-b", "384"], None, None),
        (["-t", "ecdsa", "-b", "521"], None, None),
        (
            ["-t", "rsa", "-b", "2048"],
            Some(HashAlg::Sha256),
            Some(rsa(HashAlg::Sha256)),
        ),
        (
            ["-t", "rsa", "-b", "2048"],
            Some(HashAlg::Sha512),
            Some(rsa(HashAlg::Sha512)),
        ),
    ] {
        let key = key("signs", &arguments);
        let mut connection = Connection::open("signs-host", &[&key], true).await;
        let requested = connection.request(&key, hash, b"data").await;
        let prompt = connection.asked().await;
        assert_eq!(prompt.key().key_data(), public(&key).key_data());
        sleep(Duration::from_millis(100)).await;
        assert!(!requested.is_finished(), "{arguments:?}");
        prompt.sign_with(Arc::clone(&key));
        let expected = algorithm.unwrap_or_else(|| key.algorithm());
        assert_eq!(result(requested).await, Some(expected));
    }
}

#[tokio::test]
async fn does_not_sign_without_consent_or_with_another_key() {
    let (key, other) = (ed25519("refused"), ed25519("refused-other"));
    let mut connection = Connection::open("refused-host", &[&key, &other], true).await;
    let answers: [fn(SignaturePrompt, Arc<PrivateKey>); 3] = [
        |prompt, _| prompt.refuse(),
        |prompt, _| drop(prompt),
        SignaturePrompt::sign_with,
    ];
    for answer in answers {
        let requested = connection.request(&key, None, b"data").await;
        answer(connection.asked().await, Arc::clone(&other));
        assert_eq!(result(requested).await, None);
    }
    // The next one asks again.
    let requested = connection.request(&key, None, b"data").await;
    connection.asked().await.sign_with(Arc::clone(&key));
    assert!(result(requested).await.is_some());
}

#[tokio::test]
async fn does_not_sign_with_sha_1() {
    let key = key("sha-1", &["-t", "rsa", "-b", "2048"]);
    let mut connection = Connection::open("sha-1-host", &[&key], true).await;
    let mut agent = connection.agent().await;
    let request = sign_request(&key, b"data", 0);
    assert_eq!(exchange(&mut agent, &request).await.unwrap(), FAILURE);
    connection.asks_nothing().await;
}

#[tokio::test]
async fn does_nothing_but_list_and_sign() {
    let key = ed25519("only");
    let mut connection = Connection::open("only-host", &[&key], true).await;
    let mut agent = connection.agent().await;
    let keys = exchange(&mut agent, REQUEST_IDENTITIES).await.unwrap();

    let mut client = AgentClient::connect(connection.agent().await);
    assert!(client.add_identity(&key, &[]).await.is_err());
    assert!(client.remove_identity(&public(&key)).await.is_err());
    assert!(client.remove_all_identities().await.is_err());
    assert!(client.lock(b"passphrase").await.is_err());
    assert!(client.unlock(b"passphrase").await.is_err());
    // Everything there is or may be one day, with and without content.
    for kind in (0..=u8::MAX).filter(|kind| ![11, 13].contains(kind)) {
        for content in [[].as_slice(), &string("query")] {
            let answer = exchange(&mut agent, &[&[kind], content].concat()).await;
            assert_eq!(answer.unwrap(), FAILURE, "{kind}");
        }
    }

    assert_eq!(
        exchange(&mut agent, REQUEST_IDENTITIES).await.unwrap(),
        keys
    );
    connection.asks_nothing().await;
}

#[tokio::test]
async fn fails_for_messages_that_make_no_sense() {
    let key = ed25519("nonsense");
    let mut connection = Connection::open("nonsense-host", &[&key], true).await;
    let mut agent = connection.agent().await;
    let request = sign_request(&key, b"data", 0);
    let mut messages: Vec<_> = (0..request.len())
        .map(|end| request[..end].to_vec())
        .collect();
    messages.push([request.as_slice(), &[0]].concat());
    messages.push([&[13], [0xff; 40].as_slice()].concat());
    messages.push(vec![11, 0]);
    for message in messages {
        assert_eq!(
            exchange(&mut agent, &message).await.unwrap(),
            FAILURE,
            "{message:?}"
        );
    }
    connection.asks_nothing().await;
    assert!(exchange(&mut agent, REQUEST_IDENTITIES).await.is_some());
}

#[tokio::test]
async fn closes_the_channel_after_a_message_that_is_too_large() {
    let key = ed25519("large");
    let mut connection = Connection::open("large-host", &[&key], true).await;
    let largest = 256 * 1024;

    // Exactly the largest.
    let mut agent = connection.agent().await;
    let overhead = sign_request(&key, b"", 0).len();
    let request = sign_request(&key, &vec![0; largest - overhead], 0);
    assert_eq!(request.len(), largest);
    let writing = tokio::spawn(async move {
        let answer = exchange(&mut agent, &request).await;
        (agent, answer)
    });
    connection.asked().await.sign_with(Arc::clone(&key));
    let (_agent, signed) = writing.await.unwrap();
    assert_ne!(signed.unwrap(), FAILURE);

    // The length alone is enough.
    for length in [largest as u32 + 1, u32::MAX] {
        let mut agent = connection.agent().await;
        agent.write_u32(length).await.unwrap();
        assert_eq!(answer(&mut agent).await, None);
    }

    // Many small ones behind a request that waits for the owner.
    let mut agent = connection.agent().await;
    agent
        .write_all(&string(sign_request(&key, b"data", 0)))
        .await
        .unwrap();
    let prompt = connection.asked().await;
    let (mut output, mut input) = tokio::io::split(agent);
    let flood = tokio::spawn(async move {
        let requests = string(REQUEST_IDENTITIES).repeat(100_000);
        // May wait forever, because russh does not tell a writer about the end.
        input.write_all(&requests).await
    });
    let mut answers = Vec::new();
    let end = timeout(Duration::from_secs(20), output.read_to_end(&mut answers)).await;
    end.expect("the end").unwrap();
    assert_eq!(answers, [0; 0]);
    flood.abort();
    withdrawn(prompt).await;
    connection.shell_answers().await;
}

#[tokio::test]
async fn counts_a_channel_until_the_host_has_closed_it() {
    let key = ed25519("places");
    let mut connection = Connection::open("places-host", &[&key], true).await;
    let mut channels = Vec::new();
    for _ in 0..16 {
        let mut channel = connection.host.channel_open_agent().await.unwrap();
        // Too large, so that the agent is done with the channel.
        channel.data_bytes(vec![0xff; 4]).await.unwrap();
        while !matches!(channel.wait().await.expect("the end"), ChannelMsg::Eof) {}
        channels.push(channel);
    }
    assert!(connection.host.channel_open_agent().await.is_err());

    channels.pop().unwrap().close().await.unwrap();
    let opened = timeout(Duration::from_secs(20), async {
        while connection.host.channel_open_agent().await.is_err() {}
    });
    opened.await.expect("a place that is free again");
    connection.shell_answers().await;
}

async fn withdrawn(prompt: SignaturePrompt) {
    let withdrawn = timeout(Duration::from_secs(20), prompt.withdrawn()).await;
    withdrawn.expect("the request is withdrawn");
}

/// The data that a login signs, as OpenSSH puts it together.
fn login_data(key: &PrivateKey, user: &str, host_key: Option<&PrivateKey>) -> Vec<u8> {
    let bytes = |key: &PrivateKey| string(public(key).to_bytes().unwrap());
    let method = match host_key {
        None => "publickey",
        Some(_) => "publickey-hostbound-v00@openssh.com",
    };
    [
        string([7; 32]),
        vec![50],
        string(user),
        string("ssh-connection"),
        string(method),
        vec![1],
        string("ssh-ed25519"),
        bytes(key),
        host_key.map(bytes).unwrap_or_default(),
    ]
    .concat()
}

fn signature_data(namespace: &str) -> Vec<u8> {
    [
        b"SSHSIG".to_vec(),
        string(namespace),
        string(""),
        string("sha512"),
        string([7; 64]),
    ]
    .concat()
}

#[tokio::test]
async fn tells_what_the_signature_is_for() {
    let (key, other) = (ed25519("purpose"), ed25519("purpose-other"));
    let mut connection = Connection::open("purpose-host", &[&key], true).await;
    let login = |user: &str| SignaturePurpose::Login {
        user: user.to_owned(),
    };
    let data = |namespace: &str| SignaturePurpose::Data {
        namespace: namespace.to_owned(),
    };
    let with_more = |mut data: Vec<u8>| {
        data.push(0);
        data
    };
    let unsigned = {
        let mut data = login_data(&key, "git", None);
        // Behind the session, the kind, and three strings.
        let position = 36 + 1 + 7 + 18 + 13;
        assert_eq!(data[position], 1);
        data[position] = 0;
        data
    };
    for (name, signed, expected) in [
        ("login", login_data(&key, "git", None), login("git")),
        (
            "bound login",
            login_data(&key, "git", Some(&other)),
            login("git"),
        ),
        (
            "odd user",
            login_data(&key, "\u{202e}ro\not\u{1b}", None),
            login("ro ot"),
        ),
        (
            "login with another key",
            login_data(&other, "git", None),
            SignaturePurpose::Unknown,
        ),
        ("not signed", unsigned, SignaturePurpose::Unknown),
        (
            "login with more",
            with_more(login_data(&key, "git", None)),
            SignaturePurpose::Unknown,
        ),
        ("commit", signature_data("git"), data("git")),
        (
            "long namespace",
            signature_data(&"n".repeat(5000)),
            data(&"n".repeat(1000)),
        ),
        (
            "data with more",
            with_more(signature_data("git")),
            SignaturePurpose::Unknown,
        ),
        ("nothing", Vec::new(), SignaturePurpose::Unknown),
        ("text", b"SSHSIG".to_vec(), SignaturePurpose::Unknown),
    ] {
        let requested = connection.request(&key, None, &signed).await;
        let prompt = connection.asked().await;
        assert!(*prompt.purpose() == expected, "{name}");
        assert!(!format!("{prompt:?}").contains("git"));
        prompt.refuse();
        assert_eq!(result(requested).await, None);
    }
}

/// What ssh-keygen really signs, so that the test above does not only repeat what
/// the code expects.
#[tokio::test]
async fn recognizes_the_signatures_of_openssh() {
    let path = generate_key("agent-real", &["-t", "ed25519", "-N", ""]);
    let file = path.with_extension("txt");
    std::fs::write(&file, "content").unwrap();
    let signed = file.with_extension("txt.sig");
    let _ = std::fs::remove_file(&signed);
    let status = std::process::Command::new("ssh-keygen")
        .args(["-q", "-Y", "sign", "-n", "file", "-f"])
        .args([&path, &file])
        .status();
    assert!(status.unwrap().success());
    let signature = std::fs::read_to_string(&signed).unwrap();
    let signature: russh::keys::ssh_key::SshSig = signature.parse().unwrap();
    let data = russh::keys::ssh_key::SshSig::signed_data("file", HashAlg::Sha512, b"content");
    let data = data.unwrap();
    let key = Arc::new(load_private_key(&path).unwrap());
    public(&key)
        .key_data()
        .verify(&data, signature.signature())
        .unwrap();

    let mut connection = Connection::open("real-host", &[&key], true).await;
    let requested = connection.request(&key, None, &data).await;
    let prompt = connection.asked().await;
    let expected = SignaturePurpose::Data {
        namespace: "file".to_owned(),
    };
    assert!(*prompt.purpose() == expected);
    prompt.sign_with(key);
    assert!(result(requested).await.is_some());
}

#[tokio::test]
async fn asks_once_for_each_key_at_a_time_while_the_shell_goes_on() {
    let (one, two) = (ed25519("flood-1"), ed25519("flood-2"));
    let mut connection = Connection::open("flood", &[&one, &two], true).await;
    let mut agents = Vec::new();
    for index in 0..16 {
        let key = if index % 2 == 0 { &one } else { &two };
        let mut agent = connection.agent().await;
        let requests = string(sign_request(key, b"data", 0)).repeat(20);
        agent.write_all(&requests).await.unwrap();
        agents.push(agent);
    }
    // No more at the same time.
    assert!(connection.host.channel_open_agent().await.is_err());

    let mut prompts = vec![connection.asked().await, connection.asked().await];
    let asked: Vec<_> = prompts
        .iter()
        .map(|it| it.key().key_data().clone())
        .collect();
    assert_ne!(asked[0], asked[1]);
    connection.asks_nothing().await;
    connection.shell_answers().await;

    // Every answer lets the next one ask.
    for _ in 0..16 * 20 - 2 {
        let prompt = prompts.remove(0);
        let is_one = prompt.key().key_data() == public(&one).key_data();
        prompt.sign_with(Arc::clone(if is_one { &one } else { &two }));
        prompts.push(connection.asked().await);
    }
    prompts.into_iter().for_each(SignaturePrompt::refuse);
    connection.shell_answers().await;
    for agent in &mut agents {
        for _ in 0..20 {
            assert!(answer(agent).await.is_some());
        }
    }

    // There is room again when a channel is closed.
    agents.pop();
    let opened = async {
        while connection.host.channel_open_agent().await.is_err() {
            sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(Duration::from_secs(20), opened).await.unwrap();
}

#[tokio::test]
async fn refuses_what_waits_together_with_the_request_that_is_refused() {
    let (one, two) = (ed25519("waiting-1"), ed25519("waiting-2"));
    let mut connection = Connection::open("waiting", &[&one, &two], true).await;
    let mut waiting = Vec::new();
    for _ in 0..8 {
        waiting.push(connection.request(&one, None, b"data").await);
    }
    let prompt = connection.asked().await;
    let other = connection.request(&two, None, b"data").await;
    let other_prompt = connection.asked().await;
    // All have arrived by now.
    connection.asks_nothing().await;
    prompt.refuse();
    for requested in waiting {
        assert_eq!(result(requested).await, None);
    }
    connection.asks_nothing().await;
    other_prompt.sign_with(Arc::clone(&two));
    assert!(result(other).await.is_some());

    let requested = connection.request(&one, None, b"data").await;
    connection.asked().await.sign_with(Arc::clone(&one));
    assert!(result(requested).await.is_some());
}

#[tokio::test]
async fn withdraws_the_request_when_the_host_closes_the_channel() {
    let key = ed25519("withdrawn");
    let mut connection = Connection::open("withdrawn-host", &[&key], true).await;
    let requested = connection.request(&key, None, b"data").await;
    let first = connection.asked().await;
    let still_open = timeout(Duration::from_millis(200), first.withdrawn()).await;
    assert!(still_open.is_err());
    // Drops the channel, which closes it.
    requested.abort();
    withdrawn(first).await;

    // The next one does not have to wait for an answer to the first.
    let requested = connection.request(&key, None, b"data").await;
    connection.asked().await.sign_with(Arc::clone(&key));
    assert!(result(requested).await.is_some());
}

#[tokio::test]
async fn refuses_everything_while_forwarding_is_paused() {
    let key = ed25519("paused");
    let mut connection = Connection::open("paused-host", &[&key], true).await;
    let mut agent = connection.agent().await;
    let keys = exchange(&mut agent, REQUEST_IDENTITIES).await.unwrap();

    let asked = connection.request(&key, None, b"data").await;
    let waiting = connection.request(&key, None, b"data").await;
    let prompt = connection.asked().await;
    connection.session.pause_forwarding(true);
    assert_eq!(result(asked).await, None);
    assert_eq!(result(waiting).await, None);
    // Too late.
    prompt.sign_with(Arc::clone(&key));
    let answer = exchange(&mut agent, REQUEST_IDENTITIES).await;
    assert_eq!(answer.unwrap(), FAILURE);
    let requested = connection.request(&key, None, b"data").await;
    assert_eq!(result(requested).await, None);
    connection.asks_nothing().await;
    connection.shell_answers().await;

    connection.session.pause_forwarding(false);
    let answer = exchange(&mut agent, REQUEST_IDENTITIES).await;
    assert_eq!(answer.unwrap(), keys);
    let requested = connection.request(&key, None, b"data").await;
    let prompt = connection.asked().await;
    // However short the pause is.
    connection.session.pause_forwarding(true);
    connection.session.pause_forwarding(false);
    withdrawn(prompt).await;
    assert_eq!(result(requested).await, None);
}

#[tokio::test]
async fn tells_when_the_host_does_not_allow_forwarding() {
    let key = ed25519("disallowed");
    let mut connection = Connection::open("disallowed-host", &[&key], false).await;
    assert_eq!(connection.requests, 1);
    let event = connection.next().await;
    assert!(
        matches!(event, SessionEvent::ForwardingRefused),
        "{event:?}"
    );
    connection.shell_answers().await;
}

#[tokio::test]
async fn ends_with_an_open_request() {
    let key = ed25519("ending");
    let mut connection = Connection::open("ending-host", &[&key], true).await;
    let _requested = connection.request(&key, None, b"data").await;
    let prompt = connection.asked().await;
    connection.session.close();
    let event = connection.next().await;
    assert!(
        matches!(
            event,
            SessionEvent::Ended {
                stop: Stop::Target,
                reason: EndReason::ClosedByUser
            }
        ),
        "{event:?}"
    );
    withdrawn(prompt).await;
}
