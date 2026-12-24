//! The Vault: one encrypted file with the Hosts, Identities and SSH keys of
//! the user, and what is needed to open, change and back it up.
//!
//! The crate knows neither a user interface nor SSH. Keys and host keys are
//! text to it. Of sync, it knows what is stored, but not how it is sent. Every
//! call that touches the file or a password blocks, some for about a second.

mod approval;
mod backup;
mod contents;
mod crypto;
mod device_key;
mod file;
mod folder;
mod hex;
mod history;
mod layout;
mod merge;
mod open_tabs;
mod secret;
mod sync;
mod terminal;
mod trash;
mod vault;

pub use approval::{
    ApprovalError, Approver, ApproverCompared, ComparisonNumber, Newcomer, NewcomerCommitted,
    NewcomerCompared, NewcomerConfirmed,
};
pub use backup::{Backup, PreparedBackup};
pub use contents::{
    AutoLock, Contents, Endpoint, ForwardRule, Host, HostId, HostLogin, Identity, IdentityId,
    KeyId, KnownHost, Login, PortForward, PortForwardId, SavedTerminal, Settings, Snippet,
    SnippetId, SshKey, Workspace, WorkspaceId, WorkspaceView,
};
pub use crypto::{KdfCost, SealedSecret};
pub use cryterm_sync_protocol::{DeviceId, VaultId};
pub use device_key::DevicePrivateKey;
pub use file::{Protection, SealedError};
pub use history::{
    CHANGES_PER_ENTRY, Change, ChangeId, Conflict, ConflictId, Entry, EntryId, EntryValue,
    HostValue, IdentityValue, KeyValue, MissingReference, PortForwardValue, SnippetValue,
    WorkspaceValue,
};
pub use layout::{Layout, LayoutPart, Side, SplitAxis};
pub use merge::{Merged, Resolution};
pub use open_tabs::{OpenTab, OpenTabs, OpenTarget, OpenTerminal, OpenTerminalId};
pub use secret::{Password, PasswordError, RecoveryCode, SecretText, VaultKey};
pub use sync::{
    Base, Device, DeviceKeys, JoinSync, JoinedKey, PendingKey, RecoveryRecord, Removal,
    RemovalKind, Shared, SyncRecord,
};
pub use terminal::{
    Backspace, CursorShape, CursorStyle, FontSize, OwnTerminalSettings, Shortcuts, TerminalFont,
    TerminalSettings, Theme,
};
pub use trash::{DAYS_IN_TRASH, days_left_in_trash};
pub use vault::{OlderState, Relation, Vault, VaultError, VaultStatus, delete, status};

/// Lets `Debug` show the name of a type and nothing of what is in it, because
/// secrets and addresses must not reach a log or a crash report.
macro_rules! hide_in_debug {
    ($($name:ident),+) => {$(
        impl std::fmt::Debug for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(stringify!($name))
            }
        }
    )+};
}
use hide_in_debug;
