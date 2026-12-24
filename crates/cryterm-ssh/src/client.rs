use russh::{
    Channel, Preferred,
    client::{self, ChannelOpenHandle, Config, Msg, Session},
    keys::{Algorithm, EcdsaCurve, HashAlg, PublicKeyOrCertificate},
};

use crate::{
    HostKey, HostKeyPrompt, SessionTimings,
    agent::Agent,
    owner::{Owner, Question},
    port_forward::{RemoteChannel, RemotePort},
    transport::SharedConnection,
};

/// Packets of up to 32 KiB that russh keeps for a channel, on top of the
/// window.
const CHANNEL_BUFFER: usize = 1;

/// SHA-2 only: russh would also offer `ssh-rsa`, which signs with SHA-1.
/// Certificates are not offered, so a Host answers with its plain key.
const HOST_KEY_ALGORITHMS: &[Algorithm] = &[
    Algorithm::Ed25519,
    Algorithm::Ecdsa {
        curve: EcdsaCurve::NistP256,
    },
    Algorithm::Ecdsa {
        curve: EcdsaCurve::NistP384,
    },
    Algorithm::Ecdsa {
        curve: EcdsaCurve::NistP521,
    },
    Algorithm::Rsa {
        hash: Some(HashAlg::Sha512),
    },
    Algorithm::Rsa {
        hash: Some(HashAlg::Sha256),
    },
];

/// Asks the Host for one of the known keys first, because it has only one try: if
/// it showed a key of another type, it would seem to be replaced.
pub(crate) fn config(
    timings: SessionTimings,
    receive_window: u32,
    key_limits: russh::Limits,
    known_host_keys: &[HostKey],
) -> Config {
    let is_known = |algorithm: &&Algorithm| {
        let mut known = known_host_keys.iter();
        known.any(|key| key.can_sign_with(algorithm))
    };
    let (mut host_key_algorithms, others): (Vec<_>, Vec<_>) =
        HOST_KEY_ALGORITHMS.iter().partition(is_known);
    host_key_algorithms.extend(others);
    Config {
        window_size: receive_window,
        limits: key_limits,
        channel_buffer_size: CHANNEL_BUFFER,
        keepalive_interval: Some(timings.keepalive_interval),
        keepalive_max: timings.keepalive_max,
        preferred: Preferred {
            key: host_key_algorithms.into_iter().cloned().collect(),
            ..Preferred::DEFAULT
        },
        ..Config::default()
    }
}

/// Answers russh's question about the host key and keeps the Host from opening
/// channels other than those for its guest.
pub(crate) struct Client {
    /// The keys to insist on. Without any, the owner is asked.
    pub(crate) known_host_keys: Vec<HostKey>,
    pub(crate) owner: Owner,
    /// russh reads nothing while it waits for the answer.
    pub(crate) connection: SharedConnection,
    pub(crate) guest: Option<Guest>,
}

/// What the Host may open channels to.
pub(crate) enum Guest {
    /// With agent forwarding.
    Agent(Agent),
    /// For a port that the Host has opened for CryTerm.
    RemotePort(RemotePort),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ClientError {
    #[error("the host key was rejected")]
    HostKeyRejected,
    #[error("the host key has changed")]
    HostKeyChanged,
    #[error("the host hung up before its key was accepted")]
    HungUp,
    #[error(transparent)]
    Ssh(#[from] russh::Error),
}

impl client::Handler for Client {
    type Error = ClientError;

    async fn check_server_key(
        &mut self,
        presented: &PublicKeyOrCertificate,
    ) -> Result<bool, ClientError> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = presented else {
            return Err(ClientError::HostKeyRejected);
        };
        let key = HostKey::new(key.clone());
        if !self.known_host_keys.is_empty() {
            return if self.known_host_keys.contains(&key) {
                Ok(true)
            } else {
                Err(ClientError::HostKeyChanged)
            };
        }

        let (prompt, answer) = HostKeyPrompt::new(key.clone());
        let hung_up = async {
            self.connection.hung_up().await;
            ClientError::HungUp
        };
        // Without an answer the key is not trusted.
        let question = Question::HostKey(prompt);
        let accepted = self.owner.ask(question, answer, hung_up).await?;
        if accepted != Some(true) {
            return Err(ClientError::HostKeyRejected);
        }
        self.known_host_keys.push(key);
        Ok(true)
    }

    // CryTerm asks a Host for no channels but those for its guest. Dropping the
    // reply rejects it, while russh accepts by default and keeps it until the Host closes it.
    // Only channels of an unknown type are rejected by russh itself.

    async fn server_channel_open_session(
        &mut self,
        _channel: Channel<Msg>,
        _reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), ClientError> {
        Ok(())
    }

    async fn server_channel_open_agent_forward(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), ClientError> {
        if let Some(Guest::Agent(agent)) = &self.guest
            && agent.serve(channel)
        {
            reply.accept().await;
        }
        Ok(())
    }

    async fn server_channel_open_x11(
        &mut self,
        _channel: Channel<Msg>,
        _originator_address: &str,
        _originator_port: u32,
        _reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), ClientError> {
        Ok(())
    }

    async fn server_channel_open_direct_tcpip(
        &mut self,
        _channel: Channel<Msg>,
        _address: &str,
        _port: u32,
        _originator_address: &str,
        _originator_port: u32,
        _reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), ClientError> {
        Ok(())
    }

    async fn server_channel_open_direct_streamlocal(
        &mut self,
        _channel: Channel<Msg>,
        _socket_path: &str,
        _reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), ClientError> {
        Ok(())
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<Msg>,
        _address: &str,
        port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), ClientError> {
        if let Some(Guest::RemotePort(remote_port)) = &self.guest {
            remote_port.offer(port, RemoteChannel { channel, reply });
        }
        Ok(())
    }

    async fn server_channel_open_forwarded_streamlocal(
        &mut self,
        _channel: Channel<Msg>,
        _socket_path: &str,
        _reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), ClientError> {
        Ok(())
    }
}
