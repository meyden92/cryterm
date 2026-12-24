//! Seals a key so that only the user's finger on this Mac opens it again. Knows
//! neither the Vault nor the user interface.

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
use macos as system;
#[cfg(not(target_os = "macos"))]
use unsupported as system;

use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Availability {
    Available,
    /// There is a sensor, but no finger is set up.
    NotSetUp,
    /// There is no sensor, or it cannot be used now, for example because the lid
    /// is closed.
    Unavailable,
    /// CryTerm cannot do this on this system.
    Unsupported,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum QuickUnlockError {
    #[error("the user or the system has cancelled")]
    Cancelled,
    /// The fingers have changed, or the envelope is damaged or from another
    /// device.
    #[error("this envelope never opens again")]
    Invalidated,
    #[error("it cannot be used now")]
    Unavailable,
    /// With the reason that the system gives.
    #[error("the system has failed: {0}")]
    Failed(String),
}

/// Whether [`seal`] and [`open`] can work now. Shows no dialog.
pub fn availability() -> Availability {
    system::availability()
}

/// Seals the key in an envelope that is no secret. Shows no dialog.
pub fn seal(key: &[u8; 32]) -> Result<Vec<u8>, QuickUnlockError> {
    system::seal(key)
}

/// A single question to the user, whether to open an envelope.
#[derive(Default)]
pub struct Question(system::Question);

impl Question {
    /// Opens an envelope from [`seal`]. The system shows a dialog with the reason, and
    /// this blocks until the user has answered.
    pub fn open(
        &self,
        envelope: &[u8],
        reason: &str,
    ) -> Result<Zeroizing<[u8; 32]>, QuickUnlockError> {
        self.0.open(envelope, reason)
    }

    /// Closes the dialog of [`Self::open`], which then fails with
    /// [`QuickUnlockError::Cancelled`]. Later calls fail like that without a dialog.
    pub fn withdraw(&self) {
        self.0.withdraw();
    }
}

#[cfg(not(target_os = "macos"))]
mod unsupported {
    use super::*;

    pub fn availability() -> Availability {
        Availability::Unsupported
    }

    pub fn seal(_: &[u8; 32]) -> Result<Vec<u8>, QuickUnlockError> {
        Err(QuickUnlockError::Unavailable)
    }

    #[derive(Default)]
    pub struct Question;

    impl Question {
        pub fn open(&self, _: &[u8], _: &str) -> Result<Zeroizing<[u8; 32]>, QuickUnlockError> {
            Err(QuickUnlockError::Unavailable)
        }

        pub fn withdraw(&self) {}
    }
}
