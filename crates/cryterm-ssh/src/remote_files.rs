use std::{
    collections::HashMap,
    fmt, io,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, ready},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use russh_sftp::{
    client::{Config, SftpSession, error::Error, fs::File, fs::Metadata},
    protocol::{FileType, OpenFlags, SftpString, StatusCode},
};
use tokio::{
    io::{
        AsyncRead, AsyncReadExt as _, AsyncSeekExt as _, AsyncWrite, AsyncWriteExt as _, ReadBuf,
    },
    sync::OnceCell,
};

use crate::{RemotePath, host_text::plain};

/// How many requests may wait for an answer for each file.
const READS: usize = 16;
const WRITES: usize = 64;

/// How many bytes of a file go into one request.
const WRITE_SIZE: u32 = 32 * 1024;

/// How long the Host may take for an answer. With a slow upload, 64 requests are on
/// their way before it.
pub(crate) const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);

/// How much of the lists of users and groups is read.
const MAX_LIST_OF_NAMES: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Folder,
    Link,
    /// Such as a device or a socket.
    Other,
}

/// Something in a folder of a Host.
#[derive(Clone)]
pub struct RemoteEntry {
    pub name: Vec<u8>,
    pub kind: EntryKind,
    pub size: u64,
    /// To the second.
    pub modified: Option<SystemTime>,
    /// Who may do what with it, without its kind.
    pub mode: Option<u32>,
    pub owner: Option<u32>,
    pub group: Option<u32>,
}

impl RemoteEntry {
    fn new(name: Vec<u8>, metadata: &Metadata) -> Self {
        Self {
            name,
            kind: match metadata.file_type() {
                FileType::File => EntryKind::File,
                FileType::Dir => EntryKind::Folder,
                FileType::Symlink => EntryKind::Link,
                FileType::Other => EntryKind::Other,
            },
            size: metadata.len(),
            modified: metadata.modified().ok(),
            mode: metadata.permissions.map(|mode| mode & 0o7777),
            owner: metadata.uid,
            group: metadata.gid,
        }
    }
}

/// Without the name, which nobody but the user should see.
impl fmt::Debug for RemoteEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut entry = formatter.debug_struct("RemoteEntry");
        entry.field("kind", &self.kind).field("size", &self.size);
        entry.finish_non_exhaustive()
    }
}

/// What is in a folder.
#[derive(Debug)]
pub struct Listing {
    pub entries: Vec<RemoteEntry>,
    /// How many names were left out because they are none, such as `../x`.
    pub skipped: usize,
}

/// What to change about a file. Only what is `Some` changes.
#[derive(Clone, Copy, Debug, Default)]
pub struct Change {
    pub mode: Option<u32>,
    /// Kept to the second.
    pub modified: Option<SystemTime>,
    /// The user and the group.
    pub owner: Option<(u32, u32)>,
}

/// Where in a file to begin to write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteStart {
    /// Fails if the file is there.
    New,
    /// The same, and only the user can read the file.
    NewPrivate,
    /// Goes on behind this many bytes.
    At(u64),
    /// Empties the file first, or creates it.
    Over,
}

/// Why something with the files of a Host did not work.
#[derive(Clone, PartialEq, Eq, thiserror::Error)]
pub enum RemoteFileError {
    #[error("the file does not exist")]
    NotFound,
    #[error("the host does not allow it")]
    NotAllowed,
    #[error("a file with this name exists")]
    AlreadyExists,
    #[error("the host does not support it")]
    Unsupported,
    #[error("the host did not answer in time")]
    TimedOut,
    #[error("the connection is lost")]
    ConnectionLost,
    /// For any other reason, in the words of the Host, as a single harmless line.
    #[error("the host refused: {0}")]
    Refused(String),
}

/// Without the words of the Host, which may name files.
impl fmt::Debug for RemoteFileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NotFound => "NotFound",
            Self::NotAllowed => "NotAllowed",
            Self::AlreadyExists => "AlreadyExists",
            Self::Unsupported => "Unsupported",
            Self::TimedOut => "TimedOut",
            Self::ConnectionLost => "ConnectionLost",
            Self::Refused(_) => "Refused(..)",
        })
    }
}

impl From<Error> for RemoteFileError {
    fn from(error: Error) -> Self {
        match error {
            Error::Status(status) => match status.status_code {
                StatusCode::NoSuchFile => Self::NotFound,
                StatusCode::PermissionDenied => Self::NotAllowed,
                StatusCode::OpUnsupported => Self::Unsupported,
                StatusCode::NoConnection | StatusCode::ConnectionLost => Self::ConnectionLost,
                code => match plain(&status.error_message) {
                    text if text.is_empty() => Self::Refused(code.to_string()),
                    text => Self::Refused(text),
                },
            },
            Error::Timeout => Self::TimedOut,
            // Nobody answers the requests any more, or what the Host says is no SFTP,
            // after which nobody listens to it any more.
            Error::IO(_) | Error::UnexpectedBehavior(_) => Self::ConnectionLost,
            Error::Limited(_) | Error::UnexpectedPacket => Self::Refused(error.to_string()),
        }
    }
}

/// What reading and writing a file fails with. It holds a [`RemoteFileError`].
impl From<RemoteFileError> for io::Error {
    fn from(error: RemoteFileError) -> Self {
        let kind = match error {
            RemoteFileError::NotFound => io::ErrorKind::NotFound,
            RemoteFileError::NotAllowed => io::ErrorKind::PermissionDenied,
            RemoteFileError::AlreadyExists => io::ErrorKind::AlreadyExists,
            RemoteFileError::Unsupported => io::ErrorKind::Unsupported,
            RemoteFileError::TimedOut => io::ErrorKind::TimedOut,
            RemoteFileError::ConnectionLost => io::ErrorKind::ConnectionAborted,
            RemoteFileError::Refused(_) => io::ErrorKind::Other,
        };
        Self::new(kind, error)
    }
}

/// The opposite, for an error of a [`RemoteReader`] or [`RemoteWriter`].
impl From<io::Error> for RemoteFileError {
    fn from(error: io::Error) -> Self {
        let error = match error.downcast::<Self>() {
            Ok(error) => return error,
            Err(error) => error,
        };
        match error.downcast::<Error>() {
            Ok(error) => error.into(),
            // An open file has only the words of the Host, without a code.
            Err(error) => match plain(&error.to_string()) {
                text if text == StatusCode::PermissionDenied.to_string() => Self::NotAllowed,
                text => Self::Refused(text),
            },
        }
    }
}

/// The names of users and groups, for the screen only.
#[derive(Clone, Default)]
pub struct Names(Arc<[HashMap<u32, String>; 2]>);

impl Names {
    /// From the content of `/etc/passwd` and `/etc/group`.
    pub fn read(users: &[u8], groups: &[u8]) -> Self {
        Self(Arc::new([users, groups].map(|list| {
            let lines = String::from_utf8_lossy(list);
            let names = lines.lines().filter_map(|line| {
                let mut fields = line.split(':');
                let name = plain(fields.next()?);
                let id = fields.nth(1)?.parse().ok()?;
                (!name.is_empty()).then_some((id, name))
            });
            // The first one counts, as it does for the system.
            let mut known = HashMap::new();
            for (id, name) in names {
                known.entry(id).or_insert(name);
            }
            known
        })))
    }

    pub fn user(&self, id: u32) -> Option<&str> {
        self.0[0].get(&id).map(String::as_str)
    }

    pub fn group(&self, id: u32) -> Option<&str> {
        self.0[1].get(&id).map(String::as_str)
    }
}

/// The files of a Host over one channel. The only place that knows the library.
#[derive(Clone)]
pub struct RemoteFiles(Arc<Channel>);

struct Channel {
    session: SftpSession,
    names: OnceCell<Names>,
}

impl RemoteFiles {
    /// Speaks SFTP over any stream.
    pub async fn over(
        stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    ) -> Result<Self, RemoteFileError> {
        let config = Config {
            max_concurrent_reads: READS,
            max_concurrent_writes: WRITES,
            max_write_packet_len: WRITE_SIZE,
            request_timeout_secs: ANSWER_TIMEOUT.as_secs(),
            ..Config::default()
        };
        let session = SftpSession::new_with_config(stream, config).await?;
        Ok(Self(Arc::new(Channel {
            session,
            names: OnceCell::new(),
        })))
    }

    /// Whether both are the same channel, and with that the same Host.
    pub fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// The full path without links.
    pub async fn resolve(&self, path: &RemotePath) -> Result<RemotePath, RemoteFileError> {
        let path = self.session().canonicalize(path).await?;
        Ok(path.into_bytes().into())
    }

    /// Leaves out names that are none, see [`Listing::skipped`].
    pub async fn list(&self, folder: &RemotePath) -> Result<Listing, RemoteFileError> {
        // Without `.` and `..`, which every Host names.
        let listed = self.session().read_dir(folder).await?;
        let mut skipped = 0;
        let entries = listed.filter_map(|entry| {
            let name = entry.file_name().into_bytes();
            if name.is_empty() || name.iter().any(|byte| matches!(byte, b'/' | 0)) {
                skipped += 1;
                return None;
            }
            Some(RemoteEntry::new(name, &entry.metadata()))
        });
        let entries = entries.collect();
        Ok(Listing { entries, skipped })
    }

    /// Of a link itself.
    pub async fn details(&self, path: &RemotePath) -> Result<RemoteEntry, RemoteFileError> {
        let metadata = self.session().symlink_metadata(path).await?;
        Ok(RemoteEntry::new(path.name().to_vec(), &metadata))
    }

    /// Of what a link leads to.
    pub async fn details_behind(&self, path: &RemotePath) -> Result<RemoteEntry, RemoteFileError> {
        let metadata = self.session().metadata(path).await?;
        Ok(RemoteEntry::new(path.name().to_vec(), &metadata))
    }

    pub async fn read_link(&self, path: &RemotePath) -> Result<RemotePath, RemoteFileError> {
        let target = self.session().read_link(path).await?;
        Ok(target.into_bytes().into())
    }

    /// Fails if there is something at `path`.
    pub async fn create_link(
        &self,
        path: &RemotePath,
        to: &RemotePath,
    ) -> Result<(), RemoteFileError> {
        // OpenSSH has the two in the wrong order, and everyone follows it.
        let created = self.session().symlink(to, path).await;
        self.check_new(path, created).await
    }

    /// Fails if there is something at `path`.
    pub async fn create_folder(&self, path: &RemotePath) -> Result<(), RemoteFileError> {
        let created = self.session().create_dir(path).await;
        self.check_new(path, created).await
    }

    /// Fails if there is something at `to`.
    pub async fn rename(&self, from: &RemotePath, to: &RemotePath) -> Result<(), RemoteFileError> {
        // Some Hosts would replace it.
        match self.details(to).await {
            Err(RemoteFileError::NotFound) => {}
            Err(error) => return Err(error),
            Ok(_) => return Err(RemoteFileError::AlreadyExists),
        }
        Ok(self.session().rename(from, to).await?)
    }

    /// Takes the place of what is at `to` in one step. False if the Host cannot do that,
    /// and then nothing has changed.
    pub async fn replace(
        &self,
        from: &RemotePath,
        to: &RemotePath,
    ) -> Result<bool, RemoteFileError> {
        Ok(self.session().posix_rename(from, to).await?)
    }

    pub async fn remove_file(&self, path: &RemotePath) -> Result<(), RemoteFileError> {
        Ok(self.session().remove_file(path).await?)
    }

    /// Only works for an empty one.
    pub async fn remove_folder(&self, path: &RemotePath) -> Result<(), RemoteFileError> {
        Ok(self.session().remove_dir(path).await?)
    }

    /// Follows a link.
    pub async fn change(&self, path: &RemotePath, change: Change) -> Result<(), RemoteFileError> {
        let modified = change.modified.map(|time| {
            let seconds = time
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            u32::try_from(seconds).unwrap_or(u32::MAX)
        });
        let metadata = Metadata {
            permissions: change.mode,
            uid: change.owner.map(|(user, _)| user),
            gid: change.owner.map(|(_, group)| group),
            // One does not go without the other.
            atime: modified,
            mtime: modified,
            ..Metadata::default()
        };
        Ok(self.session().set_metadata(path, metadata).await?)
    }

    /// Leaves out this many bytes at the beginning.
    pub async fn read(
        &self,
        path: &RemotePath,
        from: u64,
    ) -> Result<RemoteReader, RemoteFileError> {
        let mut file = self.session().open(path).await?;
        file.seek(io::SeekFrom::Start(from)).await?;
        Ok(RemoteReader(file))
    }

    pub async fn write(
        &self,
        path: &RemotePath,
        start: WriteStart,
    ) -> Result<RemoteWriter, RemoteFileError> {
        let (flags, mode, position) = match start {
            WriteStart::New => (OpenFlags::CREATE | OpenFlags::EXCLUDE, None, 0),
            WriteStart::NewPrivate => (OpenFlags::CREATE | OpenFlags::EXCLUDE, Some(0o600), 0),
            WriteStart::At(position) => (OpenFlags::empty(), None, position),
            WriteStart::Over => (OpenFlags::CREATE | OpenFlags::TRUNCATE, None, 0),
        };
        let metadata = Metadata {
            permissions: mode,
            ..Metadata::default()
        };
        let session = self.session();
        let opened =
            session.open_with_flags_and_attributes(path, OpenFlags::WRITE | flags, metadata);
        let mut file = match opened.await {
            Err(error) if flags.contains(OpenFlags::EXCLUDE) => {
                return Err(self.reason_against_new(path, error).await);
            }
            opened => opened?,
        };
        file.seek(io::SeekFrom::Start(position)).await?;
        Ok(RemoteWriter {
            file,
            start: position,
            position,
        })
    }

    /// Names of users and groups, as far as the Host lets the user read them. It is only
    /// asked once.
    pub async fn names(&self) -> Names {
        let read = async |path: &str| {
            let mut list = Vec::new();
            if let Ok(file) = self.read(&path.into(), 0).await {
                // What has been read until an error is as good as any part of it.
                let _ = file.take(MAX_LIST_OF_NAMES).read_to_end(&mut list).await;
            }
            list
        };
        let names = self.0.names.get_or_init(async || {
            let (users, groups) = tokio::join!(read("/etc/passwd"), read("/etc/group"));
            Names::read(&users, &groups)
        });
        names.await.clone()
    }

    fn session(&self) -> &SftpSession {
        &self.0.session
    }

    async fn check_new(
        &self,
        path: &RemotePath,
        created: Result<(), Error>,
    ) -> Result<(), RemoteFileError> {
        match created {
            Ok(()) => Ok(()),
            Err(error) => Err(self.reason_against_new(path, error).await),
        }
    }

    /// Why nothing could be created at `path`. SFTP has no code for a name that is taken.
    async fn reason_against_new(&self, path: &RemotePath, error: Error) -> RemoteFileError {
        match error.into() {
            RemoteFileError::Refused(_) if self.details(path).await.is_ok() => {
                RemoteFileError::AlreadyExists
            }
            error => error,
        }
    }
}

impl From<&RemotePath> for SftpString {
    fn from(path: &RemotePath) -> Self {
        path.as_bytes().to_vec().into()
    }
}

/// Reads a file of a Host. Fails with a [`RemoteFileError`] inside the [`io::Error`].
pub struct RemoteReader(File);

impl AsyncRead for RemoteReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0)
            .poll_read(cx, buffer)
            .map_err(understood)
    }
}

/// Writes a file of a Host. Fails with a [`RemoteFileError`] inside the [`io::Error`].
pub struct RemoteWriter {
    file: File,
    start: u64,
    position: u64,
}

impl RemoteWriter {
    /// Up to which byte the Host has confirmed everything. Behind that there may be gaps
    /// if the connection breaks.
    pub fn confirmed(&self) -> u64 {
        // The library waits for the oldest answer before it has more requests than that.
        let open = WRITES as u64 * u64::from(WRITE_SIZE);
        self.position.saturating_sub(open).max(self.start)
    }

    /// Waits until the Host has everything.
    pub async fn finish(mut self) -> Result<(), RemoteFileError> {
        Ok(self.file.shutdown().await?)
    }
}

impl AsyncWrite for RemoteWriter {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let written = ready!(Pin::new(&mut self.file).poll_write(cx, bytes)).map_err(understood)?;
        self.position += written as u64;
        Poll::Ready(Ok(written))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.file).poll_flush(cx).map_err(understood)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let closed = Pin::new(&mut self.file).poll_shutdown(cx);
        closed.map_err(understood)
    }
}

fn understood(error: io::Error) -> io::Error {
    RemoteFileError::from(error).into()
}
