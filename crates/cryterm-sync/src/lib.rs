//! The app's side of the Sync Server: checks an address, signs a device in
//! through the browser and keeps its Vault in sync. Runs on the Tokio
//! runtime of the caller, and logs neither addresses nor secrets.

mod approval;
mod backoff;
mod connection;
mod devices;
mod error;
mod http;
mod recovery;
mod sign_in;
mod surroundings;
mod synchronize;

pub use approval::{
    APPROVAL_LIFETIME, ApprovalQuestion, ApprovalRequest, EndOfApproval, JoinQuestion, approve,
    is_open, join,
};
pub use backoff::Backoff;
pub use connection::{Connection, Events};
pub use devices::{list_devices, remove_unknown_device, sign_off};
pub use error::{SyncError, Unreachable};
pub use http::probe;
pub use recovery::{recover, start_over};
pub use reqwest::Method;
pub use sign_in::{SignIn, SignInFor};
pub use synchronize::{Stopped, SyncStatus, SyncedVault, synchronize};
