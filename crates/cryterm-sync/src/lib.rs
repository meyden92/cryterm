//! The app's side of the Sync Server: checks an address, signs a device in
//! through the browser and keeps its Vault in sync. Runs on the Tokio
//! runtime of the caller, and logs neither addresses nor secrets.

mod connection;
mod error;
mod http;
mod sign_in;
mod surroundings;
mod synchronize;

pub use connection::{Connection, Events};
pub use error::{SyncError, Unreachable};
pub use http::probe;
pub use reqwest::Method;
pub use sign_in::{SignIn, SignInFor};
pub use synchronize::{ApprovalRequest, Stopped, SyncStatus, SyncedVault, synchronize};
