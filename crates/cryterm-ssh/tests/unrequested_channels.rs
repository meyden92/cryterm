//! A Host that opens channels of its own once the shell runs.

mod support;

use std::{sync::Arc, time::Duration};

use cryterm_ssh::{SessionEvent, Stop, load_private_key, open};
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
        let host = session.handle();
        let answers = self.answers.clone();
        tokio::spawn(async move {
            let answer = |name, accepted| answers.send((name, accepted)).unwrap();
            answer("session", host.channel_open_session().await.is_ok());
            answer("agent", host.channel_open_agent().await.is_ok());
            let channel = host.channel_open_x11("127.0.0.1", 1).await;
            answer("x11", channel.is_ok());
            let channel = host.channel_open_direct_tcpip("a", 1, "b", 2).await;
            answer("direct-tcpip", channel.is_ok());
            let channel = host.channel_open_direct_streamlocal("/a").await;
            answer("direct-streamlocal", channel.is_ok());
            let channel = host.channel_open_forwarded_tcpip("a", 1, "b", 2).await;
            answer("forwarded-tcpip", channel.is_ok());
            let channel = host.channel_open_forwarded_streamlocal("/a").await;
            answer("forwarded-streamlocal", channel.is_ok());
            host.data(shell, "still here").await.unwrap();
        });
        Ok(())
    }
}

#[tokio::test]
async fn rejects_channels_that_the_host_opens() {
    let host_key = generate_key("channels-host", &["-t", "ed25519", "-N", ""]);
    let key = generate_key("channels", &["-t", "ed25519", "-N", ""]);
    let config = Arc::new(server::Config {
        keys: vec![load_private_key(&host_key).unwrap()],
        ..server::Config::default()
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (answers, mut answered) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let running = server::run_stream(config, stream, Host { answers }).await;
        // Ends with an error when the test is over.
        let _ = running.unwrap().await;
    });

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

    let mut accepted = Vec::new();
    for _ in 0..7 {
        let (name, was_accepted) = answered.try_recv().expect("an answer for every type");
        if was_accepted {
            accepted.push(name);
        }
    }
    assert_eq!(accepted, [""; 0]);
}
