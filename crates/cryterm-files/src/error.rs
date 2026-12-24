use std::{fmt, io};

use cryterm_ssh::{RemoteFileError, plain_text};

use crate::FilePath;

/// Why something with a file did not work, as a sentence for the user.
#[derive(Clone, PartialEq, Eq, thiserror::Error)]
pub enum FileError {
    #[error("It does not exist.")]
    NotFound,
    #[error("Permission denied.")]
    NotAllowed,
    #[error("Something with this name exists already.")]
    AlreadyExists,
    #[error("There is no space left.")]
    NoSpace,
    /// The name cannot exist there, or not in this place.
    #[error("This name is not possible here.")]
    InvalidName,
    #[error("This is not possible here.")]
    Unsupported,
    #[error("It was changed while it was copied.")]
    Changed,
    #[error("There are too many files in it.")]
    TooMany,
    #[error("The host did not answer in time.")]
    TimedOut,
    #[error("The connection to the host was lost.")]
    ConnectionLost,
    /// For any other reason, in the words of the system or the Host, as a single harmless
    /// line.
    #[error("It was refused: {0}")]
    Refused(String),
}

/// Without the words of others, which may name files.
impl fmt::Debug for FileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NotFound => "NotFound",
            Self::NotAllowed => "NotAllowed",
            Self::AlreadyExists => "AlreadyExists",
            Self::NoSpace => "NoSpace",
            Self::InvalidName => "InvalidName",
            Self::Unsupported => "Unsupported",
            Self::Changed => "Changed",
            Self::TooMany => "TooMany",
            Self::TimedOut => "TimedOut",
            Self::ConnectionLost => "ConnectionLost",
            Self::Refused(_) => "Refused(..)",
        })
    }
}

impl From<RemoteFileError> for FileError {
    fn from(error: RemoteFileError) -> Self {
        match error {
            RemoteFileError::NotFound => Self::NotFound,
            RemoteFileError::NotAllowed => Self::NotAllowed,
            RemoteFileError::AlreadyExists => Self::AlreadyExists,
            RemoteFileError::Unsupported => Self::Unsupported,
            RemoteFileError::TimedOut => Self::TimedOut,
            RemoteFileError::ConnectionLost => Self::ConnectionLost,
            RemoteFileError::Refused(text) => Self::Refused(text),
        }
    }
}

/// Of this device, or of reading and writing a file of a Host.
impl From<io::Error> for FileError {
    fn from(error: io::Error) -> Self {
        let error = match error.downcast::<RemoteFileError>() {
            Ok(error) => return error.into(),
            Err(error) => error,
        };
        match error.kind() {
            io::ErrorKind::NotFound => Self::NotFound,
            io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => Self::NotAllowed,
            io::ErrorKind::AlreadyExists => Self::AlreadyExists,
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Self::NoSpace,
            io::ErrorKind::InvalidFilename => Self::InvalidName,
            io::ErrorKind::Unsupported => Self::Unsupported,
            _ => Self::Refused(plain_text(&error.to_string())),
        }
    }
}

/// What did not work, while everything else went on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub path: FilePath,
    pub error: FileError,
}
