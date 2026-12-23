use cryterm_sync_protocol::ErrorCode;
use thiserror::Error;

/// Why a request to the Sync Server has failed. Names neither the address nor
/// anything that was sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum SyncError {
    #[error("there is no sync server at this address")]
    NoSyncServer,
    #[error("the sync server cannot be reached: {0}")]
    Unreachable(Unreachable),
    #[error("the sync server is newer than this app")]
    UpdateApp,
    #[error("this app is newer than the sync server")]
    UpdateServer,
    #[error("the sync server has turned the request down: {0:?}")]
    Refused(ErrorCode),
    #[error("signing in was cancelled or did not work at the sign-in service")]
    Cancelled,
    #[error("signing in took longer than 10 minutes")]
    Expired,
}

/// What stands between the app and the Sync Server. It may work again later
/// without anyone changing something in the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum Unreachable {
    #[error("there is no connection")]
    NoConnection,
    #[error("there was no answer in time")]
    TimedOut,
    #[error("its certificate is not valid")]
    InvalidCertificate,
    /// The system has no root certificates to check any server with.
    #[error("this device has no certificates to check it with")]
    NoRootCertificates,
    /// The server or the proxy in front of it says so itself.
    #[error("it has a problem")]
    ServerProblem,
}
