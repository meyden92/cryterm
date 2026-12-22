//! An SSH session with a Host: a shell in a terminal, and nothing on screen.
//!
//! The crate knows no user interface. Its owner answers for the host key,
//! shows the output and sends the input.

mod client;
mod host_key;
mod key;
mod session;
mod transport;

pub use host_key::{HostKey, HostKeyPrompt};
pub use key::{KeyError, PrivateKey, load_private_key};
pub use session::{
    EndReason, SessionEvent, SessionEvents, SessionHandle, SessionOptions, SessionTimings,
    WindowSize, open,
};
