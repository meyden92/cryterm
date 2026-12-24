//! A Host that opens channels of its own once the shell runs.

mod support;

use std::{sync::Arc, time::Duration};

use cryterm_ssh::{
    FilesEvent, FilesOptions, SessionEvent, SessionTimings, Stop, load_private_key, open,
    open_files,
};
use russh::{
    Channel, ChannelId, Pty,
    server::{self, Auth, ChannelOpenHandle, Msg, Session, VerifiedPublicKey},
};
use tokio::{net::TcpListener, runtime::Handle, sync::mpsc, time::timeout};

use support::{generate_key, options};

/// Lets everyone in and opens a channel of every type for a shell.
struct Host {
    /// Each type with whether the client has accepted the channel.
    answers: mpsc::UnboundedSender<(&'static str, bool)>,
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
        shell: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(shell)?;
        self.open_channels(shell, session);
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        files: ChannelId,
        _name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(files)?;
        self.open_channels(files, session);
        Ok(())
    }
}

impl Host {
    /// Says something on `channel` afterwards.
    fn open_channels(&self, channel: ChannelId, session: &Session) {
        let host = session.handle();
        let answers = self.answers.clone();
        tokio::spawn(async move {
            let answer = |name, accepted| answers.send((name, accepted)).unwrap();
            answer("session", host.channel_open_session().await.is_ok());
            answer("agent", host.channel_open_agent().await.is_ok());
            let opened = host.channel_open_x11("127.0.0.1", 1).await;
            answer("x11", opened.is_ok());
            let opened = host.channel_open_direct_tcpip("a", 1, "b", 2).await;
            answer("direct-tcpip", opened.is_ok());
            let opened = host.channel_open_direct_streamlocal("/a").await;
            answer("direct-streamlocal", opened.is_ok());
            let opened = host.channel_open_forwarded_tcpip("a", 1, "b", 2).await;
            answer("forwarded-tcpip", opened.is_ok());
            let opened = host.channel_open_forwarded_streamlocal("/a").await;
            answer("forwarded-streamlocal", opened.is_ok());
            host.data(channel, "still here").await.unwrap();
        });
    }
}

/// Returns its port, and the answers to it.
async fn start(name: &str) -> (u16, mpsc::UnboundedReceiver<(&'static str, bool)>) {
    let host_key = generate_key(name, &["-t", "ed25519", "-N", ""]);
    let config = Arc::new(server::Config {
        keys: vec![load_private_key(&host_key).unwrap()],
        ..server::Config::default()
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (answers, answered) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let running = server::run_stream(config, stream, Host { answers }).await;
        // Ends with an error when the test is over.
        let _ = running.unwrap().await;
    });
    (port, answered)
}

/// Whether one of the seven types was accepted.
async fn accepted(
    answered: &mut mpsc::UnboundedReceiver<(&'static str, bool)>,
) -> Vec<&'static str> {
    let mut accepted = Vec::new();
    for _ in 0..7 {
        let answer = timeout(Duration::from_secs(20), answered.recv()).await;
        let (name, was_accepted) = answer.unwrap().expect("an answer for every type");
        if was_accepted {
            accepted.push(name);
        }
    }
    accepted
}

#[tokio::test]
async fn rejects_channels_that_the_host_opens() {
    let (port, mut answered) = start("channels-host").await;
    let key = generate_key("channels", &["-t", "ed25519", "-N", ""]);
    let (_session, mut events) = open(options(port, &key), &Handle::current());
    // The shell goes on, and its output comes after all the answers.
    let output = async {
        loop {
            match events.next().await.expect("the session goes on") {
                SessionEvent::HostKey {
                    stop: Stop::Target,
                    prompt,
                } => prompt.accept(),
                SessionEvent::Connected => {}
                SessionEvent::Output(output) => break output,
                event => panic!("expected output, got {event:?}"),
            }
        }
    };
    let output = timeout(Duration::from_secs(20), output).await;
    assert_eq!(output.expect("output of the shell"), b"still here");

    assert_eq!(accepted(&mut answered).await, [""; 0]);
}

#[tokio::test]
async fn rejects_them_on_a_connection_for_files_as_well() {
    let (port, mut answered) = start("files-channels-host").await;
    let key = generate_key("files-channels", &["-t", "ed25519", "-N", ""]);
    let options = FilesOptions {
        jump_hosts: vec![],
        target: options(port, &key).target,
        timings: SessionTimings::default(),
    };
    let (_files, mut events) = open_files(options, &Handle::current());
    let Some(FilesEvent::HostKey { prompt, .. }) = events.next().await else {
        panic!("it asks for the host key");
    };
    prompt.accept();
    assert_eq!(accepted(&mut answered).await, [""; 0]);
}
