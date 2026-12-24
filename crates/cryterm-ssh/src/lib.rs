//! An SSH session with a Host, over Jump Hosts if need be: a shell in a terminal, and
//! nothing on screen. Or a port forward, which needs neither, or the files of a Host over
//! SFTP.
//! Also reads and writes the files of OpenSSH: keys, its config and known hosts.
//!
//! The crate knows no user interface. Its owner answers for the host key, what the
//! login needs and the signatures the Host asks for, shows the output and sends the input.

mod agent;
mod client;
mod connection;
mod file;
mod files;
mod host_key;
mod host_text;
mod key;
mod known_hosts;
mod login;
mod owner;
mod port_forward;
mod remote_files;
mod remote_path;
mod session;
mod ssh_config;
mod transport;

pub use agent::{SignaturePrompt, SignaturePurpose};
pub use files::{FilesEnd, FilesEvent, FilesEvents, FilesHandle, FilesOptions, open_files};
pub use host_key::{HostKey, HostKeyPrompt, UnusableHostKey};
pub use host_text::plain as plain_text;
pub use key::{
    KeyError, PrivateKey, generate_private_key, load_private_key, parse_private_key,
    private_key_fingerprint, private_key_text, read_key_file, write_private_key,
};
pub use known_hosts::{KnownHostsEntry, KnownHostsFile, SkipReason, SkippedLine, read_known_hosts};
pub use login::{HostPrompt, Login, LoginPrompt, LoginQuestion, PasswordReason};
pub use port_forward::{
    Activity, Endpoint, Failure, FailureReason, ForwardEnd, ForwardEvent, ForwardEvents,
    ForwardHandle, ForwardOptions, ForwardRule, open_forward,
};
pub use remote_files::{
    Change, EntryKind, Listing, Names, RemoteEntry, RemoteFileError, RemoteFiles, RemoteReader,
    RemoteWriter, WriteStart,
};
pub use remote_path::RemotePath;
pub use russh::keys::PublicKey;
pub use session::{
    EndReason, Hop, SessionEvent, SessionEvents, SessionHandle, SessionOptions, SessionTimings,
    Stop, WindowSize, open,
};
pub use ssh_config::{
    ConfiguredHost, Note, Problem, ProblemKind, SshConfigError, SshConfigHosts, local_user,
    read_ssh_config,
};
