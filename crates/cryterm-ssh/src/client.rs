use russh::{
    Channel, Preferred,
    client::{self, ChannelOpenHandle, Config, Msg, Session},
    keys::{Algorithm, EcdsaCurve, HashAlg, PublicKeyOrCertificate},
};
use tokio::{
    select,
    sync::{mpsc, watch},
};

use crate::{HostKey, HostKeyPrompt, SessionEvent, SessionTimings, transport::SharedConnection};

/// How much the Host may send before the app has to catch up. All of it is
/// still to be shown after Ctrl+C, so more speed over a slow connection would
/// cost a longer wait there.
const RECEIVE_WINDOW: u32 = 128 * 1024;

/// Packets of up to 32 KiB that russh keeps for the session, on top of the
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

pub(crate) fn config(timings: SessionTimings) -> Config {
    Config {
        window_size: RECEIVE_WINDOW,
        channel_buffer_size: CHANNEL_BUFFER,
        keepalive_interval: Some(timings.keepalive_interval),
        keepalive_max: timings.keepalive_max,
        preferred: Preferred {
            key: HOST_KEY_ALGORITHMS.into(),
            ..Preferred::DEFAULT
        },
        ..Config::default()
    }
}

/// Answers russh's question about the host key and keeps the Host from opening
/// channels.
pub(crate) struct Client {
    /// The key to insist on. Without one, the owner of the session is asked.
    pub(crate) trusted: Option<HostKey>,
    pub(crate) events: mpsc::Sender<SessionEvent>,
    /// Whether an answer is being waited for.
    pub(crate) asking: watch::Sender<bool>,
    /// russh reads nothing while it waits for the answer.
    pub(crate) connection: SharedConnection,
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
        if let Some(trusted) = &self.trusted {
            return if *trusted == key {
                Ok(true)
            } else {
                Err(ClientError::HostKeyChanged)
            };
        }

        let (prompt, answer) = HostKeyPrompt::new(key.clone());
        self.asking.send_replace(true);
        // Without a receiver the prompt is dropped, which means no.
        let _ = self.events.send(SessionEvent::HostKey(prompt)).await;
        let accepted = select! {
            answer = answer => answer.unwrap_or(false),
            () = self.connection.hung_up() => return Err(ClientError::HungUp),
        };
        self.asking.send_replace(false);
        if !accepted {
            return Err(ClientError::HostKeyRejected);
        }
        self.trusted = Some(key);
        Ok(true)
    }

    // CryTerm never asks a Host to open a channel. Dropping the reply rejects
    // it, while russh accepts by default and keeps it until the Host closes it.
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
        _channel: Channel<Msg>,
        _reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), ClientError> {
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
