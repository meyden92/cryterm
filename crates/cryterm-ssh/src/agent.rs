//! The SSH agent that a Host with agent forwarding gets. It shows the chosen
//! keys and signs with them, each time after the owner of the session has agreed,
//! and can do nothing else.

use std::{
    convert::Infallible,
    fmt,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use russh::{
    Channel, ChannelMsg, ChannelReadHalf, ChannelWriteHalf,
    client::Msg,
    keys::{
        Algorithm, HashAlg, PublicKey,
        signature::{self, Signer},
        ssh_key::{Signature, private::KeypairData},
    },
};
use tokio::{
    select,
    sync::{Mutex, Semaphore, mpsc, oneshot, watch},
};

use crate::{PrivateKey, SessionEvent, host_text::plain, session::Wishes};

/// How many programs on the Host can use the agent at once.
const MAX_CHANNELS: usize = 16;

/// The largest message, as in OpenSSH.
const MAX_MESSAGE: usize = 256 * 1024;

/// Every message begins with its length in four bytes.
const PREFIX: usize = 4;

// From draft-ietf-sshm-ssh-agent, section 5.
const FAILURE: u8 = 5;
const REQUEST_IDENTITIES: u8 = 11;
const IDENTITIES_ANSWER: u8 = 12;
const SIGN_REQUEST: u8 = 13;
const SIGN_RESPONSE: u8 = 14;
const RSA_SHA2_256: u32 = 2;
const RSA_SHA2_512: u32 = 4;

/// From RFC 4252, section 7.
const USERAUTH_REQUEST: u8 = 50;

/// What a signature is good for.
#[derive(Clone, PartialEq, Eq)]
pub enum SignaturePurpose {
    /// Logging in to another machine. Which one is not known.
    Login {
        user: String,
    },
    /// Signing data, such as a commit for the namespace `git`.
    Data {
        namespace: String,
    },
    Unknown,
}

/// Asks whether the Host may have one signature. Dropping it means no.
pub struct SignaturePrompt {
    key: PublicKey,
    purpose: SignaturePurpose,
    answer: oneshot::Sender<Arc<PrivateKey>>,
    /// Has a sender for as long as the Host waits.
    waiting: watch::Receiver<()>,
}

impl SignaturePrompt {
    pub fn key(&self) -> &PublicKey {
        &self.key
    }

    pub fn purpose(&self) -> &SignaturePurpose {
        &self.purpose
    }

    /// Signs with the private part of [`Self::key`]. Any other key refuses.
    pub fn sign_with(self, key: Arc<PrivateKey>) {
        // Fails when the Host no longer waits.
        let _ = self.answer.send(key);
    }

    /// The same goes for all requests for this key that wait for their turn.
    pub fn refuse(self) {}

    /// Resolves once an answer no longer counts, because the Host has stopped
    /// waiting, forwarding is paused or the session is over.
    pub fn withdrawn(&self) -> impl Future<Output = ()> + use<> {
        let mut waiting = self.waiting.clone();
        async move { while waiting.changed().await.is_ok() {} }
    }
}

/// Without the purpose, so that no log can show it.
impl fmt::Debug for SignaturePrompt {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SignaturePrompt")
            .finish_non_exhaustive()
    }
}

/// The agent of one session.
pub(crate) struct Agent {
    shared: Arc<Shared>,
    channels: Arc<Semaphore>,
}

struct Shared {
    keys: Vec<ForwardedKey>,
    events: mpsc::Sender<SessionEvent>,
    wishes: watch::Receiver<Wishes>,
}

struct ForwardedKey {
    key: PublicKey,
    /// The key as it is sent.
    bytes: Vec<u8>,
    /// Held while the owner is asked about this key, so that there is one
    /// question at a time.
    question: Mutex<()>,
    /// How often the owner has refused. That goes for every request that waits by
    /// then, or else a Host could ask again and again until the owner gives in.
    refusals: AtomicUsize,
}

impl Agent {
    /// `None` without any keys.
    pub(crate) fn new(
        keys: Vec<PublicKey>,
        events: mpsc::Sender<SessionEvent>,
        wishes: watch::Receiver<Wishes>,
    ) -> Option<Self> {
        if keys.is_empty() {
            return None;
        }
        let keys = keys.into_iter().map(|key| ForwardedKey {
            bytes: key
                .to_bytes()
                .expect("a key that has been read can be sent"),
            key,
            question: Mutex::new(()),
            refusals: AtomicUsize::new(0),
        });
        Some(Self {
            shared: Arc::new(Shared {
                keys: keys.collect(),
                events,
                wishes,
            }),
            channels: Arc::new(Semaphore::new(MAX_CHANNELS)),
        })
    }

    /// Answers what comes through the channel, in a task of its own. Returns
    /// whether there is room for one more, and otherwise drops the channel.
    pub(crate) fn serve(&self, channel: Channel<Msg>) -> bool {
        let Ok(permit) = Arc::clone(&self.channels).try_acquire_owned() else {
            return false;
        };
        let shared = Arc::clone(&self.shared);
        tokio::spawn(async move {
            let (input, output) = channel.split();
            let mut input = Input::new(input);
            // Without a connection there is nothing left to tell.
            let _ = shared.serve(&mut input, &output).await;
            // The Host closes the channel then. If this side was first, russh would
            // keep a part of it until the session ends.
            let _ = output.eof().await;
            input.discard().await;
            drop(permit);
        });
        true
    }
}

/// There is nothing more to answer.
struct Done;

impl Shared {
    async fn serve(
        &self,
        input: &mut Input,
        output: &ChannelWriteHalf<Msg>,
    ) -> Result<Infallible, Done> {
        loop {
            let message = input.next().await?;
            let reply = select! {
                reply = self.answer(&message) => reply,
                done = input.read_ahead() => return Err(done),
            };
            select! {
                sent = output.data_bytes(framed(&reply)) => sent.map_err(|_| Done)?,
                done = input.read_ahead() => return Err(done),
            }
        }
    }

    /// Fails every request that arrives while forwarding is paused or once the user
    /// has closed the session, or that is still open then.
    async fn answer(&self, message: &[u8]) -> Vec<u8> {
        let mut wishes = self.wishes.clone();
        let pauses = wishes.borrow().pauses;
        let paused =
            wishes.wait_for(|wishes| wishes.paused || wishes.pauses != pauses || wishes.closed);
        let reply = select! {
            biased;
            // An error means that the handle was dropped.
            _ = paused => None,
            reply = self.reply(message) => reply,
        };
        reply.unwrap_or_else(|| vec![FAILURE])
    }

    /// `None` for everything that the agent does not do.
    async fn reply(&self, message: &[u8]) -> Option<Vec<u8>> {
        let (kind, content) = message.split_first()?;
        match *kind {
            REQUEST_IDENTITIES if content.is_empty() => Some(self.identities()),
            SIGN_REQUEST => self.sign(content).await,
            _ => None,
        }
    }

    fn identities(&self) -> Vec<u8> {
        let mut reply = vec![IDENTITIES_ANSWER];
        put_u32(&mut reply, self.keys.len());
        for key in &self.keys {
            put_string(&mut reply, &key.bytes);
            // The comment would tell the Host the name of the key.
            put_string(&mut reply, b"");
        }
        reply
    }

    async fn sign(&self, mut request: &[u8]) -> Option<Vec<u8>> {
        let bytes = take_string(&mut request)?;
        let data = take_string(&mut request)?;
        let flags = take_u32(&mut request)?;
        let forwarded = self.keys.iter().find(|key| key.bytes == bytes)?;
        let hash = match forwarded.key.algorithm() {
            Algorithm::Rsa { .. } => Some(rsa_hash(flags)?),
            _ => None,
        };
        if !request.is_empty() {
            return None;
        }

        let refusals = forwarded.refusals.load(Ordering::Relaxed);
        let _question = forwarded.question.lock().await;
        if forwarded.refusals.load(Ordering::Relaxed) != refusals {
            return None;
        }
        let (answer, answered) = oneshot::channel();
        // Dropped with this future.
        let (_waiting, waiting) = watch::channel(());
        let prompt = SignaturePrompt {
            key: forwarded.key.clone(),
            purpose: purpose(data, bytes),
            answer,
            waiting,
        };
        let event = SessionEvent::SignatureRequest(prompt);
        self.events.send(event).await.ok()?;
        let Ok(key) = answered.await else {
            forwarded.refusals.fetch_add(1, Ordering::Relaxed);
            return None;
        };
        if key.public_key().key_data() != forwarded.key.key_data() {
            tracing::warn!("another key than the requested one was given for a signature");
            return None;
        }
        let signature = sign(&key, hash, data).ok()?;
        let mut reply = vec![SIGN_RESPONSE];
        put_string(&mut reply, &Vec::try_from(signature).ok()?);
        Some(reply)
    }
}

/// `None` for SHA-1.
fn rsa_hash(flags: u32) -> Option<HashAlg> {
    if flags & RSA_SHA2_256 != 0 {
        Some(HashAlg::Sha256)
    } else if flags & RSA_SHA2_512 != 0 {
        Some(HashAlg::Sha512)
    } else {
        None
    }
}

/// `hash` is only used for RSA.
fn sign(key: &PrivateKey, hash: Option<HashAlg>, data: &[u8]) -> signature::Result<Signature> {
    match key.key_data() {
        KeypairData::Rsa(key) => (key, hash).try_sign(data),
        key => key.try_sign(data),
    }
}

/// Reads from the data itself what its signature is good for, whatever the Host
/// may claim. Anything that is not exactly in one of the known forms is unknown.
fn purpose(data: &[u8], key: &[u8]) -> SignaturePurpose {
    login_purpose(data, key)
        .or_else(|| data_purpose(data))
        .unwrap_or(SignaturePurpose::Unknown)
}

/// From RFC 4252, section 7, and what OpenSSH makes of it since version 8.9.
fn login_purpose(mut data: &[u8], key: &[u8]) -> Option<SignaturePurpose> {
    let _session = take_string(&mut data)?;
    let kind = take_byte(&mut data)?;
    let user = take_string(&mut data)?;
    let service = take_string(&mut data)?;
    let method = take_string(&mut data)?;
    let is_signed = take_byte(&mut data)?;
    let _algorithm = take_string(&mut data)?;
    let is_same_key = take_string(&mut data)? == key;
    match method {
        b"publickey" => {}
        b"publickey-hostbound-v00@openssh.com" => {
            let _host_key = take_string(&mut data)?;
        }
        _ => return None,
    }
    let is_login = kind == USERAUTH_REQUEST
        && service == b"ssh-connection"
        && is_signed == 1
        && is_same_key
        && data.is_empty();
    is_login.then(|| SignaturePurpose::Login {
        user: plain(&String::from_utf8_lossy(user)),
    })
}

/// From PROTOCOL.sshsig of OpenSSH.
fn data_purpose(data: &[u8]) -> Option<SignaturePurpose> {
    let mut data = data.strip_prefix(b"SSHSIG")?;
    let namespace = take_string(&mut data)?;
    let _reserved = take_string(&mut data)?;
    let _hash_algorithm = take_string(&mut data)?;
    let _hash = take_string(&mut data)?;
    data.is_empty().then(|| SignaturePurpose::Data {
        namespace: plain(&String::from_utf8_lossy(namespace)),
    })
}

/// What a channel brings. Has to be read all the time, because russh waits with
/// everything else until a channel takes in what has arrived for it.
struct Input {
    channel: ChannelReadHalf,
    received: Vec<u8>,
    /// How much of it has been taken out as messages.
    taken: usize,
}

impl Input {
    fn new(channel: ChannelReadHalf) -> Self {
        Self {
            channel,
            received: Vec::new(),
            taken: 0,
        }
    }

    /// The next message without its length.
    async fn next(&mut self) -> Result<Vec<u8>, Done> {
        loop {
            let waiting = &self.received[self.taken..];
            if let Some(length) = waiting.first_chunk::<PREFIX>() {
                let length = u32::from_be_bytes(*length) as usize;
                if length > MAX_MESSAGE {
                    return Err(Done);
                }
                if let Some(message) = waiting[PREFIX..].get(..length) {
                    self.taken += PREFIX + length;
                    return Ok(message.to_vec());
                }
            }
            self.read().await?;
        }
    }

    /// Reads until the Host closes the channel, or has sent more than it may have
    /// waiting for an answer.
    async fn read_ahead(&mut self) -> Done {
        while self.received.len() - self.taken <= PREFIX + MAX_MESSAGE {
            if let Err(done) = self.read().await {
                return done;
            }
        }
        Done
    }

    /// Can be cancelled without losing anything.
    async fn read(&mut self) -> Result<(), Done> {
        match self.channel.wait().await {
            Some(ChannelMsg::Data { data }) => {
                self.received.drain(..self.taken);
                self.taken = 0;
                self.received.extend_from_slice(&data);
            }
            // The program that has asked is gone.
            None | Some(ChannelMsg::Eof | ChannelMsg::Close) => return Err(Done),
            Some(_) => {}
        }
        Ok(())
    }

    /// Reads on until the Host has closed the channel.
    async fn discard(mut self) {
        self.received = Vec::new();
        while !matches!(self.channel.wait().await, None | Some(ChannelMsg::Close)) {}
    }
}

fn framed(message: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(PREFIX + message.len());
    put_string(&mut frame, message);
    frame
}

fn put_u32(target: &mut Vec<u8>, number: usize) {
    let number = u32::try_from(number).expect("replies are small");
    target.extend_from_slice(&number.to_be_bytes());
}

fn put_string(target: &mut Vec<u8>, string: &[u8]) {
    put_u32(target, string.len());
    target.extend_from_slice(string);
}

fn take_byte(source: &mut &[u8]) -> Option<u8> {
    let (byte, rest) = source.split_first()?;
    *source = rest;
    Some(*byte)
}

fn take_u32(source: &mut &[u8]) -> Option<u32> {
    let (number, rest) = source.split_first_chunk()?;
    *source = rest;
    Some(u32::from_be_bytes(*number))
}

fn take_string<'a>(source: &mut &'a [u8]) -> Option<&'a [u8]> {
    let mut rest = *source;
    let length = take_u32(&mut rest)? as usize;
    let (string, rest) = rest.split_at_checked(length)?;
    *source = rest;
    Some(string)
}
