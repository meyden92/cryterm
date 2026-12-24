//! What a transfer needs of the files of both sides: reading and writing contents, links,
//! and the details of a file.

use std::{fs, io, time::SystemTime};

use cryterm_ssh::{Change, RemoteWriter, WriteStart};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncSeekExt as _, AsyncWriteExt as _};

use crate::{
    FileError, FilePath, Files,
    details::Details,
    device::{self, apart},
    files::Place,
    transfer::is_the_end,
};

pub(crate) type Reader = Box<dyn AsyncRead + Send + Unpin>;

pub(crate) enum Writer {
    Device {
        file: tokio::fs::File,
        position: u64,
        /// Whether to wait until it has reached the disk.
        is_synced: bool,
    },
    Host(Box<RemoteWriter>),
}

impl Writer {
    pub(crate) async fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        match self {
            Self::Device { file, position, .. } => {
                file.write_all(bytes).await?;
                file.flush().await?;
                *position += bytes.len() as u64;
                Ok(())
            }
            Self::Host(writer) => writer.write_all(bytes).await,
        }
    }

    /// Up to which byte everything is there for sure, even if the connection breaks now.
    pub(crate) fn confirmed(&self) -> u64 {
        match self {
            Self::Device { position, .. } => *position,
            Self::Host(writer) => writer.confirmed(),
        }
    }

    /// For a file that takes the place of another. Without that, a power cut could leave
    /// neither of them.
    pub(crate) fn synced(mut self) -> Self {
        if let Self::Device { is_synced, .. } = &mut self {
            *is_synced = true;
        }
        self
    }

    /// Waits until everything is there.
    pub(crate) async fn finish(self) -> Result<(), FileError> {
        match self {
            Self::Device {
                file,
                is_synced: true,
                ..
            } => Ok(file.sync_all().await?),
            Self::Device { .. } => Ok(()),
            Self::Host(writer) => Ok(writer.finish().await?),
        }
    }
}

impl Files {
    /// The full path without links, for something that exists.
    pub(crate) async fn resolve(&self, path: &FilePath) -> Result<FilePath, FileError> {
        match self.place(path)? {
            Place::Device(path) => {
                let path = path.to_owned();
                apart(move || Ok(FilePath::Device(fs::canonicalize(path)?))).await
            }
            Place::Host(files, path) => Ok(FilePath::Host(files.resolve(path).await?)),
        }
    }

    /// Leaves out this many bytes at the beginning.
    pub(crate) async fn read(&self, path: &FilePath, from: u64) -> Result<Reader, FileError> {
        Ok(match self.place(path)? {
            Place::Device(path) => {
                let mut file = tokio::fs::File::open(path).await?;
                file.seek(io::SeekFrom::Start(from)).await?;
                Box::new(file)
            }
            Place::Host(files, path) => Box::new(files.read(path, from).await?),
        })
    }

    pub(crate) async fn write(
        &self,
        path: &FilePath,
        start: WriteStart,
    ) -> Result<Writer, FileError> {
        let path = match self.place(path)? {
            Place::Device(path) => path,
            Place::Host(files, path) => {
                return Ok(Writer::Host(Box::new(files.write(path, start).await?)));
            }
        };
        let mut options = fs::File::options();
        options.write(true);
        let position = match start {
            WriteStart::New => {
                options.create_new(true);
                0
            }
            WriteStart::NewPrivate => {
                options.create_new(true);
                #[cfg(unix)]
                std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
                0
            }
            WriteStart::At(position) => position,
            WriteStart::Over => {
                options.create(true).truncate(true);
                0
            }
        };
        // Not apart: whoever stops waiting for this could not remove a file that is only
        // created after that.
        let mut file = tokio::fs::File::from_std(options.open(path)?);
        file.seek(io::SeekFrom::Start(position)).await?;
        Ok(Writer::Device {
            file,
            position,
            is_synced: false,
        })
    }

    pub(crate) async fn change(&self, path: &FilePath, change: Change) -> Result<(), FileError> {
        match self.place(path)? {
            Place::Device(path) => {
                let path = path.to_owned();
                apart(move || device::change(&path, change)).await
            }
            Place::Host(files, path) => Ok(files.change(path, change).await?),
        }
    }

    /// The same for a new copy. Windows has no such rights.
    pub(crate) async fn change_copy(
        &self,
        path: &FilePath,
        mut change: Change,
    ) -> Result<(), FileError> {
        if cfg!(windows) && matches!(self, Self::Device) {
            change.mode = None;
        }
        self.change(path, change).await
    }

    /// The same, but a file system may not have rights or times. That is no reason not to
    /// have the file.
    pub(crate) async fn make_like(&self, path: &FilePath, change: Change) -> Result<(), FileError> {
        match self.change_copy(path, change).await {
            Err(error) if !is_the_end(&error) => {
                tracing::debug!(?error, "a copy could not get its rights or its time");
                Ok(())
            }
            changed => changed,
        }
    }

    pub(crate) async fn exists(&self, path: &FilePath) -> Result<Option<Details>, FileError> {
        match self.stat(path).await {
            Ok(details) => Ok(Some(details)),
            Err(FileError::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn is_host(&self) -> bool {
        matches!(self, Self::Host(_))
    }

    /// Whether the same path is the same file in both.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Device, Self::Device) => true,
            (Self::Host(files), Self::Host(others)) => files.is_same(others),
            _ => false,
        }
    }

    /// Takes the place of the file at `to` in one step. False if that is not possible, and
    /// then nothing has changed.
    pub(crate) async fn replace(&self, from: &FilePath, to: &FilePath) -> Result<bool, FileError> {
        match (self.place(from)?, self.place(to)?) {
            (Place::Device(from), Place::Device(to)) => {
                let (from, to) = (from.to_owned(), to.to_owned());
                apart(move || Ok(fs::rename(from, to)?)).await?;
                Ok(true)
            }
            (Place::Host(files, from), Place::Host(_, to)) => Ok(files.replace(from, to).await?),
            _ => Err(FileError::Unsupported),
        }
    }

    /// Fails if there is something at `path`.
    pub(crate) async fn make_folder(&self, path: &FilePath) -> Result<(), FileError> {
        match self.place(path)? {
            Place::Device(path) => {
                let path = path.to_owned();
                apart(move || Ok(fs::create_dir(path)?)).await
            }
            Place::Host(files, path) => Ok(files.create_folder(path).await?),
        }
    }

    /// Where a link leads to, in its own words.
    pub(crate) async fn read_link(&self, path: &FilePath) -> Result<Vec<u8>, FileError> {
        match self.place(path)? {
            Place::Device(path) => {
                let path = path.to_owned();
                apart(move || Ok(fs::read_link(path)?.into_os_string().into_encoded_bytes())).await
            }
            Place::Host(files, path) => Ok(files.read_link(path).await?.as_bytes().to_vec()),
        }
    }

    /// Fails if there is something at `path`.
    pub(crate) async fn make_link(
        &self,
        path: &FilePath,
        to: Vec<u8>,
        leads_to_folder: bool,
    ) -> Result<(), FileError> {
        match self.place(path)? {
            Place::Device(path) => {
                let path = path.to_owned();
                apart(move || device::make_link(&path, to, leads_to_folder)).await
            }
            Place::Host(files, path) => Ok(files.create_link(path, &to.into()).await?),
        }
    }

    /// For good. Not a folder.
    pub(crate) async fn remove_file(&self, path: &FilePath) -> Result<(), FileError> {
        match self.place(path)? {
            Place::Device(path) => {
                let path = path.to_owned();
                apart(move || Ok(fs::remove_file(path)?)).await
            }
            Place::Host(files, path) => Ok(files.remove_file(path).await?),
        }
    }
}

/// How much of a file is in memory at a time.
const CHUNK: usize = 256 * 1024;

/// Copies everything that is left, and tells after each piece how much more it is now and
/// up to where it is there for sure.
pub(crate) async fn pour(
    mut from: Reader,
    mut to: Writer,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<(), FileError> {
    let mut chunk = vec![0; CHUNK];
    loop {
        let length = from.read(&mut chunk).await?;
        if length == 0 {
            return to.finish().await;
        }
        to.write(&chunk[..length]).await?;
        on_progress(length as u64, to.confirmed());
    }
}

/// The rights and the time that a copy has from its source. The bits that give somebody the
/// rights of the owner never come along.
pub(crate) fn copied(mode: Option<u32>, modified: Option<SystemTime>) -> Change {
    Change {
        mode: mode.map(|mode| mode & 0o777),
        modified,
        owner: None,
    }
}
