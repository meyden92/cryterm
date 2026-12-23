//! An SSH session with a Host: a shell in a terminal, and nothing on screen.
//! Also reads and writes the files of OpenSSH: keys, its config and known hosts.
//!
//! The crate knows no user interface. Its owner answers for the host key,
//! shows the output and sends the input.

mod client;
mod file;
mod host_key;
mod key;
mod known_hosts;
mod session;
mod ssh_config;
mod transport;

pub use host_key::{HostKey, HostKeyPrompt, UnusableHostKey};
pub use key::{
    KeyError, PrivateKey, generate_private_key, load_private_key, parse_private_key,
    private_key_fingerprint, private_key_text, read_key_file, write_private_key,
};
pub use known_hosts::{KnownHostsEntry, KnownHostsFile, SkipReason, SkippedLine, read_known_hosts};
pub use session::{
    EndReason, SessionEvent, SessionEvents, SessionHandle, SessionOptions, SessionTimings,
    WindowSize, open,
};
pub use ssh_config::{
    ConfiguredHost, Note, Problem, ProblemKind, SshConfigError, SshConfigHosts, read_ssh_config,
};
