use std::{
    env,
    ffi::OsString,
    fs::{self, DirBuilder, File, TryLockError},
    io,
    path::{Path, PathBuf},
    time::SystemTime,
};

use cryterm_ssh::{EntryKind, RemoteFiles, RemotePath};
use tokio::io::AsyncWriteExt as _;

use crate::{Entry, FileError, FilePath, Files, name::is_name, transfer::Track};

/// The folder of the Working Copies of every CryTerm on this device, which other users
/// cannot look into.
///
/// Each CryTerm that runs has a numbered folder in it, with a lock file beside that. The
/// lock file stays when the lock ends: deleting it could take it away from somebody who has
/// just locked it.
pub struct WorkingCopyFolder {
    path: PathBuf,
    own: PathBuf,
    /// Of the own folder, and of those whose CryTerm does not run any more.
    _locks: Vec<File>,
    leftovers: Vec<PathBuf>,
}

impl WorkingCopyFolder {
    /// Creates it for the user only.
    pub fn open(path: PathBuf) -> io::Result<Self> {
        create_private(&path)?;
        let mut number = 1;
        let (own, own_lock) = loop {
            let folder = path.join(number.to_string());
            if let Some(lock) = lock(&folder)? {
                break (folder, lock);
            }
            number += 1;
        };
        create_private(&own)?;
        let mut leftovers = files_in(&own);
        let mut locks = vec![own_lock];
        for entry in fs::read_dir(&path)? {
            let folder = entry?.path();
            if folder != own
                && folder.is_dir()
                && let Some(lock) = lock(&folder)?
            {
                locks.push(lock);
                leftovers.append(&mut files_in(&folder));
            }
        }
        Ok(Self {
            path,
            own,
            _locks: locks,
            leftovers,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What was there when it was opened.
    pub fn leftovers(&self) -> &[PathBuf] {
        &self.leftovers
    }

    /// What cannot be deleted stays in [`Self::leftovers`].
    pub fn delete_leftovers(&mut self) -> io::Result<()> {
        let mut result = Ok(());
        self.leftovers.retain(|file| {
            let deleted = delete_with_folder(file);
            let is_left = deleted.is_err();
            if is_left {
                result = deleted;
            }
            is_left
        });
        result
    }

    /// Leaves it to the user what becomes of the Working Copy with this path, as with those
    /// that were there before.
    pub fn leave(&mut self, copy: &Path) {
        self.leftovers.push(copy.to_owned());
    }

    /// Deletes the Working Copy with this path and everything that a program has put beside
    /// it.
    pub fn delete(&self, copy: &Path) -> io::Result<()> {
        delete_with_folder(copy)
    }

    /// An empty file with the last part of `name`, as far as this system can have it.
    pub fn create(&self, name: &RemotePath) -> io::Result<WorkingCopy> {
        let folder = tempfile::Builder::new()
            .prefix("")
            .rand_bytes(16)
            .tempdir_in(&self.own)?;
        set_private(folder.path(), 0o700)?;
        let path = folder.path().join(possible_name(name.name()));
        let mut options = File::options();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(&path)?;
        set_private(&path, 0o600)?;
        mark_as_from_internet(&path)?;
        let state = CopyState::of(&path)?;
        // From now on it only goes when it is asked to.
        let _ = folder.keep();
        Ok(WorkingCopy {
            path,
            sent: state,
            polled: state,
            upload: Track::default(),
        })
    }
}

/// A file of a Host on this device, for as long as another program edits it.
pub struct WorkingCopy {
    path: PathBuf,
    sent: CopyState,
    polled: CopyState,
    /// How far the last upload got.
    pub(crate) upload: Track,
}

/// Tells one content of a Working Copy from another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CopyState(Option<(u64, SystemTime)>);

impl CopyState {
    /// Of the file that has this path now, because many programs put a new one in the place
    /// of the old one. It can be missing for a moment then.
    fn of(path: &Path) -> io::Result<Self> {
        match fs::metadata(path) {
            Ok(metadata) => Ok(Self(Some((metadata.len(), metadata.modified()?)))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self(None)),
            Err(error) => Err(error),
        }
    }
}

impl WorkingCopy {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Fills the file that was just created. Returns what the Host has said about its file
    /// before.
    pub async fn fetch(
        &mut self,
        from: &RemoteFiles,
        file: &RemotePath,
    ) -> Result<Entry, FileError> {
        let path = FilePath::Host(file.clone());
        let from = Files::Host(from.clone());
        let there = from.details_behind(&path).await?;
        // Others, such as a device, may never end.
        if there.kind != EntryKind::File {
            return Err(FileError::Unsupported);
        }
        let mut reader = from.read(&path, 0).await?;
        // Keeps the mark for Windows, which a new file would not have.
        let mut options = tokio::fs::File::options();
        let mut writer = options.write(true).truncate(true).open(&self.path).await?;
        tokio::io::copy(&mut reader, &mut writer).await?;
        writer.flush().await?;
        self.sent = self.state()?;
        self.polled = self.sent;
        Ok(there)
    }

    /// Whether something of it is not on the Host. Also if the file is missing, because a
    /// program may just be about to write a new one.
    pub fn has_changes(&self) -> io::Result<bool> {
        Ok(self.state()? != self.sent)
    }

    pub fn state(&self) -> io::Result<CopyState> {
        CopyState::of(&self.path)
    }

    /// Whether it differs from what was last on the Host, and nobody has written to it since
    /// the last call.
    pub fn poll_changed(&mut self) -> io::Result<bool> {
        let now = self.state()?;
        let is_settled = now == self.polled;
        self.polled = now;
        Ok(now.0.is_some() && is_settled && now != self.sent)
    }

    /// What was there in `state` is on the Host. Taken before the upload, so that nothing is
    /// lost that is saved during it.
    pub fn mark_sent(&mut self, state: CopyState) {
        self.sent = state;
    }
}

/// `None` if another CryTerm has it.
fn lock(folder: &Path) -> io::Result<Option<File>> {
    let mut options = File::options();
    options.create(true).truncate(false).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(folder.with_extension("lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// Everything in the folders of the Working Copies in the folder of one CryTerm. Whatever
/// cannot be read stays where it is, but is no reason not to open other files.
fn files_in(folder: &Path) -> Vec<PathBuf> {
    let read = |folder: &Path| match fs::read_dir(folder) {
        Ok(entries) => entries.flatten().map(|entry| entry.path()).collect(),
        Err(error) => {
            tracing::warn!(kind = ?error.kind(), "old working copies could not be read");
            Vec::new()
        }
    };
    let copies = read(folder).into_iter();
    // The system may have put files of its own beside them, such as `.DS_Store`.
    let copies = copies.filter(|copy| copy.is_dir());
    copies.flat_map(|copy| read(&copy)).collect()
}

/// Each Working Copy has a folder of its own.
fn delete_with_folder(file: &Path) -> io::Result<()> {
    let folder = file.parent().expect("a file is in a folder");
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        deleted => deleted,
    }
}

fn create_private(folder: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder)?;
    set_private(folder, 0o700)
}

/// Also if it was there already.
#[cfg(unix)]
fn set_private(path: &Path, mode: u32) -> io::Result<()> {
    let permissions = std::os::unix::fs::PermissionsExt::from_mode(mode);
    fs::set_permissions(path, permissions)
}

/// The folder of the user has the right permissions already.
#[cfg(not(unix))]
fn set_private(_path: &Path, _mode: u32) -> io::Result<()> {
    Ok(())
}

/// So that Windows and its programs treat it with care.
#[cfg(windows)]
fn mark_as_from_internet(path: &Path) -> io::Result<()> {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n")
}

#[cfg(not(windows))]
fn mark_as_from_internet(_path: &Path) -> io::Result<()> {
    Ok(())
}

/// The name of a file of a Host, changed until this system can have it. It never leads out
/// of a folder.
fn possible_name(name: &[u8]) -> OsString {
    if !is_name(name) {
        return "file".into();
    }
    #[cfg(target_os = "linux")]
    return std::os::unix::ffi::OsStringExt::from_vec(name.to_vec());
    #[cfg(not(target_os = "linux"))]
    {
        let name = String::from_utf8_lossy(name).replace('\u{fffd}', "_");
        match cfg!(windows) {
            true => crate::name::windows_name_for(&name).into(),
            false => name.into(),
        }
    }
}

/// Whether the system would run the file instead of showing it.
pub fn is_run_when_opened(path: &Path) -> bool {
    if cfg!(windows) {
        is_one_of(path, WINDOWS) || is_one_of(path, &env::var("PATHEXT").unwrap_or_default())
    } else if cfg!(target_os = "macos") {
        is_one_of(path, MACOS)
    } else {
        is_one_of(path, LINUX)
    }
}

/// The first line is what `PATHEXT` has if nobody changes it.
const WINDOWS: &str = ".com;.exe;.bat;.cmd;.vbs;.vbe;.js;.jse;.wsf;.wsh;.msc;\
    .lnk;.scr;.msi;.ps1;.hta;.reg;.url;.jar;.cpl";
const MACOS: &str = ".command;.tool;.terminal;.app;.pkg;.dmg;.scpt;.workflow;.webloc;\
    .inetloc;.fileloc";
const LINUX: &str = ".desktop;.appimage;.run;.sh";

/// `extensions` are in the form of `PATHEXT`.
fn is_one_of(path: &Path, extensions: &str) -> bool {
    let Some(extension) = path.extension() else {
        return false;
    };
    extensions.split(';').any(|known| {
        let known = known.trim().trim_start_matches('.');
        !known.is_empty() && extension.eq_ignore_ascii_case(known)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_what_each_system_runs() {
        let runs = |name: &str, extensions| is_one_of(Path::new(name), extensions);
        for name in ["SETUP.EXE", "a.b.Lnk", "x.ps1", "x.js"] {
            assert!(runs(name, WINDOWS), "{name}");
        }
        for name in ["x.command", "Tool.APP", "a.webloc"] {
            assert!(runs(name, MACOS), "{name}");
        }
        for name in ["x.desktop", "Editor.AppImage", "install.sh"] {
            assert!(runs(name, LINUX), "{name}");
        }
        for name in ["nginx.conf", "exe", ".sh", "notes.txt", "x."] {
            for extensions in [WINDOWS, MACOS, LINUX, ""] {
                assert!(!runs(name, extensions), "{name}");
            }
        }
    }
}
