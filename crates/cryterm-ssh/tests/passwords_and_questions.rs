//! Logins that take more than a key: russh's own server, which answers every
//! attempt as a test tells it to and writes down what it gets.

mod support;

use std::{
    borrow::Cow,
    collections::VecDeque,
    io::{self, Write},
    sync::{Arc, Mutex},
    time::Duration,
};

use cryterm_ssh::{
    EndReason, HostPrompt, LoginPrompt, LoginQuestion, PasswordReason, SessionEvent, SessionEvents,
    SessionHandle, Stop, load_private_key, open,
};
use russh::{
    Channel, ChannelId,
    MethodKind::{self, KeyboardInteractive, Password, PublicKey},
    Pty,
    server::{self, Auth, ChannelOpenHandle, Config, Msg, Response, Session, VerifiedPublicKey},
};
use tokio::{
    net::TcpListener,
    runtime::Handle,
    sync::mpsc,
    task::AbortHandle,
    time::{sleep, timeout},
};
use zeroize::Zeroizing;

use support::{generate_key, options};

/// What the Host gets from the session.
#[derive(Debug, PartialEq, Eq)]
enum Received {
    /// The question which methods there are.
    Nothing,
    Key,
    Password(String),
    /// The session lets the Host ask its questions.
    Conversation,
    Answers(Vec<String>),
}

use Received::{Answers, Conversation, Key, Nothing};

fn password(text: &str) -> Received {
    Received::Password(text.to_owned())
}

fn answer(text: &str) -> Received {
    Answers(vec![text.to_owned()])
}

fn rejects(methods: &[MethodKind]) -> Auth {
    Auth::Reject {
        proceed_with_methods: Some(methods.into()),
        partial_success: false,
    }
}

fn wants_more(methods: &[MethodKind]) -> Auth {
    Auth::Reject {
        proceed_with_methods: Some(methods.into()),
        partial_success: true,
    }
}

/// Prompts with whether the answer may be seen.
fn asks(prompts: &[(&str, bool)]) -> Auth {
    asks_as("", "", prompts)
}

fn asks_as(name: &str, instructions: &str, prompts: &[(&str, bool)]) -> Auth {
    let prompts = prompts
        .iter()
        .map(|&(text, echo)| (Cow::Owned(text.to_owned()), echo));
    Auth::Partial {
        name: name.to_owned().into(),
        instructions: instructions.to_owned().into(),
        prompts: prompts.collect(),
    }
}

struct Host {
    /// The answers to the attempts, in this order.
    script: VecDeque<Auth>,
    received: mpsc::UnboundedSender<Received>,
    /// How long the Host takes to check a password or an answer.
    check_time: Duration,
    /// Ends the connection at an attempt for which the script has no answer.
    hangs_up: bool,
}

impl Host {
    async fn answer(&mut self, received: Received) -> Result<Auth, russh::Error> {
        if matches!(received, Received::Password(_) | Answers(_)) {
            sleep(self.check_time).await;
        }
        // Fails when the test is over.
        let _ = self.received.send(received);
        match self.script.pop_front() {
            Some(answer) => Ok(answer),
            None if self.hangs_up => Err(russh::Error::Disconnect),
            None => panic!("an attempt too many"),
        }
    }
}

impl server::Handler for Host {
    type Error = russh::Error;

    async fn auth_none(&mut self, _user: &str) -> Result<Auth, Self::Error> {
        self.answer(Nothing).await
    }

    async fn auth_publickey(
        &mut self,
        _user: &str,
        _key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        self.answer(Key).await
    }

    async fn auth_password(&mut self, _user: &str, password: &str) -> Result<Auth, Self::Error> {
        self.answer(Received::Password(password.to_owned())).await
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        _user: &str,
        _submethods: &str,
        response: Option<Response<'a>>,
    ) -> Result<Auth, Self::Error> {
        let received = match response {
            None => Conversation,
            Some(answers) => Answers(
                answers
                    .map(|it| String::from_utf8(it.to_vec()).unwrap())
                    .collect(),
            ),
        };
        self.answer(received).await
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
        session.channel_success(channel)
    }
}

/// How a session logs in, and the Host it does so to.
struct Setup {
    /// For the files of this test.
    name: &'static str,
    has_key: bool,
    password: Option<&'static str>,
    connect_timeout: Duration,
    max_auth_attempts: usize,
    check_time: Duration,
    hangs_up: bool,
    script: Vec<Auth>,
}

impl Setup {
    fn new(name: &'static str, script: Vec<Auth>) -> Self {
        Self {
            name,
            has_key: false,
            password: None,
            connect_timeout: Duration::from_secs(10),
            max_auth_attempts: 100,
            check_time: Duration::ZERO,
            hangs_up: false,
            script,
        }
    }

    fn with_key(self) -> Self {
        Self {
            has_key: true,
            ..self
        }
    }

    fn with_password(self, password: &'static str) -> Self {
        Self {
            password: Some(password),
            ..self
        }
    }

    /// Opens the session and stops at the host key.
    async fn connect(self) -> Login {
        let key = generate_key(self.name, &["-t", "ed25519", "-N", ""]);
        let config = Config {
            // The same key for the Host is good enough here.
            keys: vec![load_private_key(&key).unwrap()],
            auth_rejection_time: Duration::ZERO,
            max_auth_attempts: self.max_auth_attempts,
            ..Config::default()
        };
        let (sender, received) = mpsc::unbounded_channel();
        let host = Host {
            script: self.script.into(),
            received: sender,
            check_time: self.check_time,
            hangs_up: self.hangs_up,
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let running = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            // The server runs in a task that cannot be aborted, but losing its
            // connection ends it.
            let (mut near, far) = tokio::io::duplex(1024);
            tokio::spawn(server::run_stream(Arc::new(config), far, host));
            // Fails when either side hangs up.
            let _ = tokio::io::copy_bidirectional(&mut stream, &mut near).await;
        });

        let mut options = options(port, &key);
        if !self.has_key {
            options.target.login.key = None;
        }
        options.target.login.password = self.password.map(|it| Zeroizing::new(it.to_owned()));
        options.timings.connect_timeout = self.connect_timeout;
        let (handle, events) = open(options, &Handle::current());
        Login {
            handle,
            events,
            received,
            host: running.abort_handle(),
        }
    }

    /// Opens the session and confirms the host key.
    async fn log_in(self) -> Login {
        let mut login = self.connect().await;
        match login.next().await {
            SessionEvent::HostKey {
                stop: Stop::Target,
                prompt,
            } => prompt.accept(),
            event => panic!("expected the host key, got {event:?}"),
        }
        login
    }
}

/// A session that logs in to a [`Host`].
struct Login {
    handle: SessionHandle,
    events: SessionEvents,
    received: mpsc::UnboundedReceiver<Received>,
    host: AbortHandle,
}

impl Login {
    async fn next(&mut self) -> SessionEvent {
        timeout(Duration::from_secs(20), self.events.next())
            .await
            .expect("something happens")
            .expect("the session has not ended yet")
    }

    async fn asked(&mut self) -> LoginPrompt {
        match self.next().await {
            SessionEvent::LoginQuestion {
                stop: Stop::Target,
                prompt,
            } => prompt,
            event => panic!("expected a question, got {event:?}"),
        }
    }

    async fn asked_for_password(&mut self, reason: PasswordReason) -> LoginPrompt {
        let prompt = self.asked().await;
        let LoginQuestion::Password(actual) = *prompt.question() else {
            panic!("expected the question for the password");
        };
        assert_eq!(actual, reason);
        prompt
    }

    /// The texts of the Host: name, instructions, prompts.
    async fn asked_by_host(&mut self) -> (LoginPrompt, String, String, Vec<HostPrompt>) {
        let prompt = self.asked().await;
        let LoginQuestion::FromHost {
            name,
            instructions,
            prompts,
        } = prompt.question().clone()
        else {
            panic!("expected a question of the host");
        };
        (prompt, name, instructions, prompts)
    }

    async fn connected(&mut self) {
        let event = self.next().await;
        assert!(matches!(event, SessionEvent::Connected), "{event:?}");
    }

    async fn ended(&mut self, reason: EndReason) {
        match self.next().await {
            SessionEvent::Ended {
                stop,
                reason: actual,
            } => {
                assert_eq!((stop, actual), (Stop::Target, reason));
            }
            event => panic!("expected the end, got {event:?}"),
        }
    }

    /// Everything that the Host has got so far.
    fn received(&mut self) -> Vec<Received> {
        std::iter::from_fn(|| self.received.try_recv().ok()).collect()
    }
}

fn give(prompt: LoginPrompt, answers: &[&str]) {
    let answers = answers.iter().map(|it| Zeroizing::new((*it).to_owned()));
    prompt.answer(answers.collect());
}

#[tokio::test]
async fn logs_in_with_a_password_only() {
    let script = vec![rejects(&[PublicKey, Password]), Auth::Accept];
    let setup = Setup::new("password-only", script).with_password("secret");
    let mut login = setup.log_in().await;
    login.connected().await;
    assert_eq!(login.received(), [Nothing, password("secret")]);
}

#[tokio::test]
async fn answers_the_question_for_the_password_with_the_saved_one() {
    for text in ["Password:", "password for test: ", " PASSWORD "] {
        let script = vec![
            rejects(&[Password, KeyboardInteractive]),
            asks(&[(text, false)]),
            Auth::Accept,
        ];
        let setup = Setup::new("saved-answer", script).with_password("secret");
        let mut login = setup.log_in().await;
        login.connected().await;
        assert_eq!(
            login.received(),
            [Nothing, Conversation, answer("secret")],
            "{text}"
        );
    }
}

#[tokio::test]
async fn logs_in_with_the_key_and_the_password_one_after_the_other() {
    let script = vec![wants_more(&[Password]), Auth::Accept];
    let setup = Setup::new("key-then-password", script);
    let mut login = setup.with_key().with_password("secret").log_in().await;
    login.connected().await;
    assert_eq!(login.received(), [Key, password("secret")]);
}

/// The Host refuses the key first only because it wants the password before it.
#[tokio::test]
async fn logs_in_with_the_password_and_then_the_key() {
    let script = vec![rejects(&[Password]), wants_more(&[PublicKey]), Auth::Accept];
    let setup = Setup::new("password-then-key", script);
    let mut login = setup.with_key().with_password("secret").log_in().await;
    login.connected().await;
    assert_eq!(login.received(), [Key, password("secret"), Key]);
}

#[tokio::test]
async fn does_not_send_the_saved_password_for_other_hidden_questions() {
    for text in ["New password:", "One-time password:", "Verification code:"] {
        let script = vec![
            rejects(&[KeyboardInteractive]),
            asks(&[(text, false)]),
            Auth::Accept,
        ];
        let setup = Setup::new("other-question", script).with_password("secret");
        let mut login = setup.log_in().await;
        let (prompt, _, _, prompts) = login.asked_by_host().await;
        assert_eq!(prompts.len(), 1);
        assert_eq!(prompts[0].text, text);
        assert!(!prompts[0].echo);
        give(prompt, &["other"]);
        login.connected().await;
        assert_eq!(login.received(), [Nothing, Conversation, answer("other")]);
    }
}

/// Seen while it is typed, or beside another one, it is not the usual question.
#[tokio::test]
async fn leaves_unusual_questions_for_the_password_to_the_owner() {
    for prompts in [
        [("Password:", true)].as_slice(),
        &[("Password:", false), ("Code:", true)],
    ] {
        let script = vec![rejects(&[KeyboardInteractive]), asks(prompts)];
        let setup = Setup::new("unusual-question", script).with_password("secret");
        let mut login = setup.log_in().await;
        let (_, _, _, asked) = login.asked_by_host().await;
        let asked: Vec<_> = asked.iter().map(|it| (it.text.as_str(), it.echo)).collect();
        assert_eq!(asked, prompts);
    }
}

#[tokio::test]
async fn takes_a_one_time_code_after_the_password() {
    let script = vec![
        rejects(&[KeyboardInteractive]),
        asks(&[("Password: ", false)]),
        asks_as("Two factors", "See your app.", &[("Code: ", true)]),
        // PAM ends like this.
        asks(&[]),
        Auth::Accept,
    ];
    let setup = Setup::new("one-time-code", script).with_password("secret");
    let mut login = setup.log_in().await;
    let (prompt, name, instructions, prompts) = login.asked_by_host().await;
    assert_eq!(name, "Two factors");
    assert_eq!(instructions, "See your app.");
    assert_eq!(prompts[0].text, "Code:");
    assert!(prompts[0].echo);
    give(prompt, &["123456"]);
    login.connected().await;
    assert_eq!(
        login.received(),
        [
            Nothing,
            Conversation,
            answer("secret"),
            answer("123456"),
            Answers(Vec::new())
        ]
    );
}

#[tokio::test]
async fn tells_why_it_asks_for_the_password() {
    let script = vec![rejects(&[Password]), Auth::Accept];
    let mut login = Setup::new("none-saved", script).log_in().await;
    let prompt = login.asked_for_password(PasswordReason::NoneSaved).await;
    give(prompt, &["typed"]);
    login.connected().await;
    assert_eq!(login.received(), [Nothing, password("typed")]);

    let script = vec![
        rejects(&[PublicKey, Password]),
        rejects(&[PublicKey, Password]),
        Auth::Accept,
    ];
    let setup = Setup::new("key-rejected", script).with_key();
    let mut login = setup.log_in().await;
    let prompt = login.asked_for_password(PasswordReason::KeyRejected).await;
    give(prompt, &["wrong"]);
    let prompt = login.asked_for_password(PasswordReason::Rejected).await;
    give(prompt, &["typed"]);
    login.connected().await;
    assert_eq!(
        login.received(),
        [Key, password("wrong"), password("typed")]
    );

    // The Host wants a password on top of the key, which was fine.
    let script = vec![wants_more(&[Password]), Auth::Accept];
    let setup = Setup::new("key-accepted", script).with_key();
    let mut login = setup.log_in().await;
    login.asked_for_password(PasswordReason::NoneSaved).await;
}

/// The Host wants two factors and is told off for neither.
#[tokio::test]
async fn starts_over_after_a_part_of_the_login_is_accepted() {
    let script = vec![
        rejects(&[PublicKey, Password]),
        rejects(&[PublicKey, Password]),
        // Now the Host takes the key as well, and wants the password again.
        wants_more(&[PublicKey, Password]),
        wants_more(&[PublicKey, Password]),
        Auth::Accept,
    ];
    let setup = Setup::new("starts-over", script).with_key();
    let mut login = setup.with_password("saved").log_in().await;
    let prompt = login.asked_for_password(PasswordReason::Rejected).await;
    give(prompt, &["1"]);
    // Not with the same key again.
    let prompt = login.asked_for_password(PasswordReason::NoneSaved).await;
    give(prompt, &["2"]);
    login.connected().await;
    assert_eq!(
        login.received(),
        [Key, password("saved"), password("1"), Key, password("2")]
    );
}

#[tokio::test]
async fn asks_the_questions_of_the_host_again_after_a_part_of_the_login_is_accepted() {
    let both = &[KeyboardInteractive, Password];
    let script = vec![
        // The Host has no questions yet.
        rejects(both),
        rejects(both),
        wants_more(&[KeyboardInteractive]),
        asks(&[("Code:", false)]),
        Auth::Accept,
    ];
    let setup = Setup::new("questions-later", script).with_password("secret");
    let mut login = setup.log_in().await;
    let (prompt, ..) = login.asked_by_host().await;
    give(prompt, &["123456"]);
    login.connected().await;
    assert_eq!(
        login.received(),
        [
            Nothing,
            Conversation,
            password("secret"),
            Conversation,
            answer("123456")
        ]
    );
}

/// The password is what the user can do something about.
#[tokio::test]
async fn tells_about_the_password_when_the_key_is_rejected_after_it() {
    let script = vec![
        rejects(&[Password]),
        rejects(&[PublicKey, Password]),
        rejects(&[Password]),
    ];
    let setup = Setup::new("key-later", script).with_key();
    let mut login = setup.with_password("saved").log_in().await;
    login.asked_for_password(PasswordReason::Rejected).await;
}

/// Whichever way the Host asks for it.
#[tokio::test]
async fn sends_the_saved_password_only_once() {
    let both = &[KeyboardInteractive, Password];
    let script = vec![
        rejects(both),
        asks(&[("Password:", false)]),
        rejects(&[Password]),
        Auth::Accept,
    ];
    let setup = Setup::new("only-once", script).with_password("saved");
    let mut login = setup.log_in().await;
    let prompt = login.asked_for_password(PasswordReason::Rejected).await;
    give(prompt, &["typed"]);
    login.connected().await;
    assert_eq!(
        login.received(),
        [Nothing, Conversation, answer("saved"), password("typed")]
    );
}

/// A Host without a module for its questions rejects them at once.
#[tokio::test]
async fn keeps_the_password_when_the_host_asks_nothing() {
    let both = &[KeyboardInteractive, Password];
    let script = vec![rejects(both), rejects(both), Auth::Accept];
    let setup = Setup::new("asks-nothing", script).with_password("secret");
    let mut login = setup.log_in().await;
    login.connected().await;
    assert_eq!(
        login.received(),
        [Nothing, Conversation, password("secret")]
    );
}

#[tokio::test]
async fn gives_up_after_three_rejected_passwords() {
    // In attempts of their own, as OpenSSH does it.
    let mut script = vec![rejects(&[Password])];
    script.extend((0..9).map(|_| rejects(&[Password])));
    let setup = Setup::new("three-attempts", script).with_password("1");
    let mut login = setup.log_in().await;
    for text in ["2", "3"] {
        let prompt = login.asked_for_password(PasswordReason::Rejected).await;
        give(prompt, &[text]);
    }
    login.ended(EndReason::AuthenticationRejected).await;
    assert_eq!(
        login.received(),
        [Nothing, password("1"), password("2"), password("3")]
    );

    // In a single conversation.
    let mut script = vec![rejects(&[KeyboardInteractive])];
    script.extend((0..9).map(|_| asks(&[("Password:", false)])));
    let mut login = Setup::new("three-answers", script).log_in().await;
    let prompt = login.asked_for_password(PasswordReason::NoneSaved).await;
    give(prompt, &["1"]);
    for text in ["2", "3"] {
        let prompt = login.asked_for_password(PasswordReason::Rejected).await;
        give(prompt, &[text]);
    }
    login.ended(EndReason::AuthenticationRejected).await;
    assert_eq!(
        login.received(),
        [Nothing, Conversation, answer("1"), answer("2"), answer("3")]
    );
}

/// After three conversations, the password is next, and then nothing.
#[tokio::test]
async fn does_not_answer_wrong_codes_forever() {
    let both = &[KeyboardInteractive, Password];
    let mut script = vec![rejects(both)];
    for _ in 0..3 {
        script.extend([asks(&[("Code:", false)]), rejects(both)]);
    }
    script.push(rejects(&[KeyboardInteractive]));
    let setup = Setup::new("wrong-codes", script).with_password("secret");
    let mut login = setup.log_in().await;
    for _ in 0..3 {
        let (prompt, ..) = login.asked_by_host().await;
        give(prompt, &["0"]);
    }
    login.ended(EndReason::AuthenticationRejected).await;
    assert_eq!(login.received().last(), Some(&password("secret")));
}

#[tokio::test]
async fn ends_when_the_owner_cancels_or_does_not_answer() {
    for (method, question) in [
        (Password, None),
        (KeyboardInteractive, Some(asks(&[("Password:", false)]))),
        (KeyboardInteractive, Some(asks(&[("Code:", false)]))),
    ] {
        for cancels in [true, false] {
            let mut script = vec![rejects(&[method])];
            script.extend(question.as_ref().map(|question| match question {
                Auth::Partial { prompts, .. } => Auth::Partial {
                    name: "".into(),
                    instructions: "".into(),
                    prompts: prompts.clone(),
                },
                _ => unreachable!(),
            }));
            let mut login = Setup::new("unanswered", script).log_in().await;
            let prompt = login.asked().await;
            if cancels {
                prompt.cancel();
                login.ended(EndReason::ClosedByUser).await;
            } else {
                drop(prompt);
                login.ended(EndReason::AuthenticationRejected).await;
            }
            assert!(
                !login
                    .received()
                    .iter()
                    .any(|it| matches!(it, Received::Password(_) | Answers(_)))
            );
        }
    }
}

#[tokio::test]
async fn closes_while_a_question_is_open() {
    let script = vec![rejects(&[Password])];
    let mut login = Setup::new("closed", script).log_in().await;
    let _prompt = login.asked().await;
    login.handle.close();
    login.ended(EndReason::ClosedByUser).await;
}

#[tokio::test]
async fn does_nothing_before_the_host_key_is_confirmed() {
    let setup = Setup::new("unconfirmed", Vec::new());
    let mut login = setup.with_key().with_password("secret").connect().await;
    let event = login.next().await;
    let SessionEvent::HostKey {
        stop: Stop::Target,
        prompt,
    } = event
    else {
        panic!("expected the host key, got {event:?}");
    };
    let too_early = timeout(Duration::from_millis(300), login.events.next()).await;
    assert!(too_early.is_err());
    assert_eq!(login.received(), []);
    prompt.reject();
    login.ended(EndReason::HostKeyRejected).await;
    assert_eq!(login.received(), []);
}

#[tokio::test]
async fn sends_passwords_and_answers_as_they_are() {
    const ODD: &str = "  Pässwörd\u{301} \u{202e}🗝️\t ";
    let script = vec![
        rejects(&[Password]),
        rejects(&[Password]),
        rejects(&[KeyboardInteractive]),
        asks(&[("Code:", true), ("Other:", true)]),
        Auth::Accept,
    ];
    let setup = Setup::new("odd", script).with_password(ODD);
    let mut login = setup.log_in().await;
    let prompt = login.asked_for_password(PasswordReason::Rejected).await;
    give(prompt, &[ODD]);
    let (prompt, ..) = login.asked_by_host().await;
    give(prompt, &[ODD, ""]);
    login.connected().await;
    assert_eq!(
        login.received(),
        [
            Nothing,
            password(ODD),
            password(ODD),
            Conversation,
            Answers(vec![ODD.to_owned(), String::new()])
        ]
    );
}

#[tokio::test]
async fn cleans_and_shortens_the_texts_of_the_host() {
    let long = "ä".repeat(5000);
    let script = vec![
        rejects(&[KeyboardInteractive]),
        asks_as(
            "\u{202e}atl\u{1b}[31mas\u{2066}\0",
            "one\ntwo\u{2028}three\u{85}four\u{b}five\u{c}six",
            &[("\u{200f}Co\u{7}de\r", false), (&long, true)],
        ),
    ];
    let mut login = Setup::new("cleaned", script).log_in().await;
    let (_, name, instructions, prompts) = login.asked_by_host().await;
    assert_eq!(name, "atl[31mas");
    assert_eq!(instructions, "one two three four five six");
    assert_eq!(prompts[0].text, "Code");
    assert_eq!(prompts[1].text, "ä".repeat(1000));
}

#[tokio::test]
async fn ends_when_the_host_asks_too_much_at_once() {
    for (count, is_too_much) in [(10, false), (11, true)] {
        let script = vec![
            rejects(&[KeyboardInteractive]),
            asks(&vec![("Code:", false); count]),
        ];
        let mut login = Setup::new("too-much", script).log_in().await;
        if is_too_much {
            login.ended(EndReason::AuthenticationRejected).await;
        } else {
            let (_, _, _, prompts) = login.asked_by_host().await;
            assert_eq!(prompts.len(), count);
        }
    }
}

#[tokio::test]
async fn a_long_open_question_does_not_count_as_time_for_connecting() {
    for script in [
        vec![rejects(&[Password]), Auth::Accept],
        vec![
            rejects(&[KeyboardInteractive]),
            asks(&[("Code:", false)]),
            Auth::Accept,
        ],
    ] {
        let mut setup = Setup::new("patient", script);
        setup.connect_timeout = Duration::from_secs(2);
        let mut login = setup.log_in().await;
        let prompt = login.asked().await;
        sleep(Duration::from_secs(3)).await;
        give(prompt, &["late"]);
        login.connected().await;
    }
}

/// The Host may wait for a tap on a phone.
#[tokio::test]
async fn time_for_checking_an_answer_does_not_count_as_time_for_connecting() {
    for script in [
        vec![rejects(&[Password]), Auth::Accept],
        vec![
            rejects(&[KeyboardInteractive]),
            asks(&[("Code:", false)]),
            Auth::Accept,
        ],
    ] {
        let mut setup = Setup::new("checking", script);
        setup.connect_timeout = Duration::from_secs(2);
        setup.check_time = Duration::from_secs(3);
        let mut login = setup.log_in().await;
        give(login.asked().await, &["1"]);
        login.connected().await;
    }

    // Nobody is there who could be waiting for it.
    let mut setup = Setup::new("silent", vec![rejects(&[Password]), Auth::Accept]);
    setup.connect_timeout = Duration::from_secs(1);
    setup.check_time = Duration::from_secs(3);
    let mut login = setup.with_password("saved").log_in().await;
    login.ended(EndReason::TimedOut).await;
}

#[tokio::test]
async fn tells_a_lost_connection_from_a_third_rejected_password() {
    for (method, mut script) in [
        (Password, vec![rejects(&[Password])]),
        (KeyboardInteractive, vec![rejects(&[KeyboardInteractive])]),
    ] {
        for _ in 0..2 {
            if method == KeyboardInteractive {
                script.push(asks(&[("Password:", false)]));
            }
            script.push(rejects(&[method]));
        }
        if method == KeyboardInteractive {
            script.push(asks(&[("Password:", false)]));
        }
        let mut setup = Setup::new("third-lost", script);
        setup.hangs_up = true;
        let mut login = setup.log_in().await;
        for text in ["1", "2", "3"] {
            give(login.asked().await, &[text]);
        }
        login.ended(EndReason::ConnectionLost).await;
    }
}

#[tokio::test]
async fn ends_when_the_host_hangs_up_while_a_question_is_open() {
    for script in [
        vec![rejects(&[Password])],
        vec![rejects(&[KeyboardInteractive]), asks(&[("Code:", false)])],
    ] {
        let mut login = Setup::new("hung-up", script).log_in().await;
        let _prompt = login.asked().await;
        login.host.abort();
        login.ended(EndReason::ConnectionLost).await;
    }
}

#[tokio::test]
async fn tells_a_goodbye_after_too_many_attempts_from_a_lost_connection() {
    // The Host hangs up instead of answering the second attempt.
    for method in [Password, KeyboardInteractive] {
        let mut setup = Setup::new("goodbye", vec![rejects(&[method])]);
        setup.max_auth_attempts = 1;
        let mut login = setup.with_password("secret").log_in().await;
        login.ended(EndReason::AuthenticationRejected).await;
        assert_eq!(login.received(), [Nothing]);
    }

    // Nothing is left to try, after which russh hangs up by itself.
    let script = vec![rejects(&[])];
    let mut login = Setup::new("nothing-left", script).with_key().log_in().await;
    login.ended(EndReason::AuthenticationRejected).await;
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Including the way to every end that the login logs something about.
#[tokio::test]
async fn logs_no_secrets_and_no_questions() {
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    // Everything in this test runs on one thread.
    let _guard = tracing::subscriber::set_default(subscriber);

    let conversation = |end| {
        vec![
            rejects(&[KeyboardInteractive]),
            asks(&[("Password:", false)]),
            asks_as("hidden", "hidden", &[("hidden", false)]),
            end,
        ]
    };
    for (end, hangs_up) in [
        (Auth::Accept, false),
        (asks(&vec![("hidden", false); 11]), false),
        (rejects(&[]), false),
        (asks(&[]), true),
    ] {
        let mut setup = Setup::new("logged", conversation(end));
        setup.hangs_up = hangs_up;
        let mut login = setup.with_password("hidden").log_in().await;
        let (prompt, ..) = login.asked_by_host().await;
        give(prompt, &["hidden"]);
        login.next().await;
        login.handle.close();
        login.handle.ended().await;
    }
    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("session ended"), "{log}");
    assert!(!log.contains("hidden"), "{log}");
}

#[tokio::test]
async fn shows_no_secrets_and_no_questions_for_debugging() {
    let script = vec![
        rejects(&[KeyboardInteractive]),
        asks_as("hidden", "hidden", &[("hidden", false)]),
    ];
    let mut login = Setup::new("debugging", script).log_in().await;
    let event = login.next().await;
    assert!(
        matches!(event, SessionEvent::LoginQuestion { .. }),
        "{event:?}"
    );
    let shown = format!("{event:?}");
    assert!(!shown.contains("hidden"), "{shown}");

    let login = cryterm_ssh::Login {
        user: "hidden".to_owned(),
        key: None,
        password: Some(Zeroizing::new("hidden".to_owned())),
    };
    let shown = format!("{login:?}");
    assert!(!shown.contains("hidden"), "{shown}");
}
