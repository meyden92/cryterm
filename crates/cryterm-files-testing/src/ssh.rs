use std::{collections::HashMap, sync::Arc};

use russh::{
    Channel, ChannelId, ChannelOpenFailure, MethodKind,
    server::{Auth, ChannelOpenHandle, Handler, Msg, Response, Session},
};
use tokio::net::TcpStream;

use crate::{Shared, USER, sftp::Sftp};

/// What the server does with one connection.
pub(crate) struct Connection {
    shared: Arc<Shared>,
    /// Those that nobody uses yet.
    channels: HashMap<ChannelId, Channel<Msg>>,
}

impl Connection {
    pub(crate) fn new(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            channels: HashMap::new(),
        }
    }
}

impl Handler for Connection {
    type Error = russh::Error;

    async fn auth_none(&mut self, _user: &str) -> Result<Auth, Self::Error> {
        Ok(rejected())
    }

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        if user != USER || password != self.shared.password {
            return Ok(rejected());
        }
        Ok(match self.shared.behavior().code {
            Some(_) => Auth::Reject {
                proceed_with_methods: Some([MethodKind::KeyboardInteractive].as_slice().into()),
                partial_success: true,
            },
            None => Auth::Accept,
        })
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        _user: &str,
        _submethods: &str,
        response: Option<Response<'a>>,
    ) -> Result<Auth, Self::Error> {
        let Some(code) = self.shared.behavior().code else {
            return Ok(rejected());
        };
        Ok(match response {
            None => Auth::Partial {
                name: "".into(),
                instructions: "".into(),
                prompts: vec![("Verification code: ".into(), false)].into(),
            },
            Some(mut answers) => match answers.next() {
                Some(answer) if answer[..] == *code.as_bytes() => Auth::Accept,
                _ => rejected(),
            },
        })
    }

    async fn auth_succeeded(&mut self, _session: &mut Session) -> Result<(), Self::Error> {
        self.shared.behavior().logins += 1;
        Ok(())
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let is_served = name == "sftp" && !self.shared.behavior().without_sftp;
        match self.channels.remove(&id) {
            Some(channel) if is_served => {
                session.channel_success(id)?;
                let sftp = Sftp::new(Arc::clone(&self.shared));
                russh_sftp::server::run(channel.into_stream(), sftp).await;
                Ok(())
            }
            _ => session.channel_failure(id),
        }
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
        let leads_to = self.shared.behavior().leads_to.clone();
        let next = leads_to.iter().find(|(name, _)| *name == host);
        let Some(&(_, port)) = next else {
            reply.reject(ChannelOpenFailure::ConnectFailed).await;
            return Ok(());
        };
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
        reply.accept().await;
        tokio::spawn(async move {
            let mut channel = channel.into_stream();
            // Fails when either side hangs up.
            let _ = tokio::io::copy_bidirectional(&mut channel, &mut stream).await;
        });
        Ok(())
    }
}

fn rejected() -> Auth {
    Auth::Reject {
        proceed_with_methods: Some([MethodKind::Password].as_slice().into()),
        partial_success: false,
    }
}
