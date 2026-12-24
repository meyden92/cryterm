//! A port on the Host.

use russh::{
    Channel,
    client::{ChannelOpenHandle, Msg},
};
use tokio::sync::mpsc;

use super::MAX_CONNECTIONS;

/// Somebody has connected to the port, and waits.
pub(crate) struct RemoteChannel {
    pub(crate) channel: Channel<Msg>,
    /// Dropping it turns them away.
    pub(crate) reply: ChannelOpenHandle,
}

/// The port that the Host is to open, and the only one from which it may open channels.
pub(crate) struct RemotePort {
    port: u16,
    channels: mpsc::Sender<RemoteChannel>,
}

impl RemotePort {
    pub(super) fn new(port: u16) -> (Self, mpsc::Receiver<RemoteChannel>) {
        let (channels, receiver) = mpsc::channel(MAX_CONNECTIONS);
        (Self { port, channels }, receiver)
    }

    /// Takes a channel if it comes from the port. Not every Host names the address that it
    /// was asked for.
    pub(crate) fn offer(&self, port: u32, channel: RemoteChannel) {
        if port == u32::from(self.port) {
            // Fails when nobody takes any more, or when thousands come at once.
            let _ = self.channels.try_send(channel);
        }
    }
}
