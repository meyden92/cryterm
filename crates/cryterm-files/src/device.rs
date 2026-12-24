//! The files of this device. Everything here may take a while, so it runs apart.

use std::{
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use cryterm_ssh::{Change, Names, local_user, plain_text};
use tokio::task;

use crate::{
    FileError, FilePath,
    details::{Details, Node},
};

/// Runs `work` where it may block.
pub(crate) async fn apart<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, FileError> + Send + 'static,
) -> Result<T, FileError> {
    match task::spawn_blocking(work).await {
        Ok(result) => result,
        Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        // The runtime ends, and with it whoever waits for this.
        Err(_) => std::future::pending().await,
    }
}

/// Of a link itself.
pub(crate) fn details(path: &Path) -> Result<Details, FileError> {
    if is_top_of_windows(path) {
        return Err(FileError::Unsupported);
    }
    Ok((&fs::symlink_metadata(path)?).into())
}

pub(crate) fn details_behind(path: &Path) -> Result<Details, FileError> {
    Ok((&fs::metadata(path)?).into())
}

/// What is in a folder. Something that vanishes meanwhile is left out.
pub(crate) fn list(folder: &Path) -> Result<Vec<Node>, FileError> {
    if is_top_of_windows(folder) {
        let drives = ('A'..='Z').map(|letter| PathBuf::from(format!("{letter}:\\")));
        return Ok(drives.filter_map(node).collect());
    }
    let mut nodes = Vec::new();
    for entry in fs::read_dir(folder)? {
        nodes.extend(node(entry?.path()));
    }
    Ok(nodes)
}

fn node(path: PathBuf) -> Option<Node> {
    let details = details(&path).ok()?;
    let path = FilePath::Device(path);
    Some(Node { path, details })
}

fn is_top_of_windows(path: &Path) -> bool {
    cfg!(windows) && path.as_os_str().is_empty()
}

/// Never overwrites anything. The system itself would do that without a word.
pub(crate) fn rename(from: &Path, to: &Path) -> Result<(), FileError> {
    match fs::symlink_metadata(to) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
        Ok(_) if differs_only_in_case(from, to)? => {}
        Ok(_) => return Err(FileError::AlreadyExists),
    }
    Ok(fs::rename(from, to)?)
}

/// Whether `to` is only there because the disk finds `from` by that name as well.
fn differs_only_in_case(from: &Path, to: &Path) -> Result<bool, FileError> {
    let (Some(folder), Some(old), Some(new)) = (to.parent(), from.file_name(), to.file_name())
    else {
        return Ok(false);
    };
    let is_similar = |a: &OsStr, b: &OsStr| {
        a != b && a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    };
    if from.parent() != Some(folder) || !is_similar(old, new) {
        return Ok(false);
    }
    for entry in fs::read_dir(folder)? {
        if entry?.file_name() == new {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The names of users and groups. The users of macOS are not in these lists, apart from
/// those of the system.
pub(crate) static NAMES: LazyLock<Names> = LazyLock::new(|| {
    let read = |path| fs::read(path).unwrap_or_default();
    Names::read(&read("/etc/passwd"), &read("/etc/group"))
});

/// The name of the user who runs this, if it is the one with this number.
pub(crate) fn own_name(user: u32) -> Option<String> {
    static OWN: LazyLock<Option<(u32, u32)>> =
        LazyLock::new(|| details_behind(&dirs::home_dir()?).ok()?.owner);
    let name = plain_text(&local_user());
    (OWN.is_some_and(|(own, _)| own == user) && !name.is_empty()).then_some(name)
}

/// The rights come last, because they may forbid the rest.
pub(crate) fn change(path: &Path, change: Change) -> Result<(), FileError> {
    if let Some((user, group)) = change.owner {
        #[cfg(unix)]
        std::os::unix::fs::chown(path, Some(user), Some(group))?;
        #[cfg(not(unix))]
        return Err(FileError::Unsupported);
    }
    if let Some(time) = change.modified {
        to_change_time(path)?.set_modified(time)?;
    }
    if let Some(mode) = change.mode {
        #[cfg(unix)]
        fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(mode))?;
        #[cfg(not(unix))]
        return Err(FileError::Unsupported);
    }
    Ok(())
}

/// A file or a folder. The owner may change its time without writing to it.
#[cfg(unix)]
fn to_change_time(path: &Path) -> io::Result<fs::File> {
    fs::File::open(path)
}

#[cfg(windows)]
fn to_change_time(path: &Path) -> io::Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt as _;

    const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
    /// Without this, a folder cannot be opened.
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    fs::File::options()
        .access_mode(FILE_WRITE_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
}

#[cfg(unix)]
pub(crate) fn make_link(path: &Path, to: Vec<u8>, _to_folder: bool) -> Result<(), FileError> {
    let to: std::ffi::OsString = std::os::unix::ffi::OsStringExt::from_vec(to);
    Ok(std::os::unix::fs::symlink(to, path)?)
}

#[cfg(windows)]
pub(crate) fn make_link(path: &Path, to: Vec<u8>, to_folder: bool) -> Result<(), FileError> {
    use std::os::windows::fs::{symlink_dir, symlink_file};

    let to = String::from_utf8(to).map_err(|_| FileError::InvalidName)?;
    Ok(match to_folder {
        true => symlink_dir(to, path)?,
        false => symlink_file(to, path)?,
    })
}

/// Into the trash of the system. If there is none, the file stays.
pub(crate) fn move_to_trash(path: &Path) -> Result<(), FileError> {
    #[cfg_attr(not(target_os = "macos"), expect(unused_mut))]
    let mut trash = trash::TrashContext::new();
    // The other way asks the Finder, which needs a permission and makes a sound for each.
    #[cfg(target_os = "macos")]
    trash::macos::TrashContextExtMacos::set_delete_method(
        &mut trash,
        trash::macos::DeleteMethod::NsFileManager,
    );
    trash.delete(path).map_err(|error| match error {
        trash::Error::CouldNotAccess { .. } => FileError::NotAllowed,
        #[cfg(all(unix, not(target_os = "macos")))]
        trash::Error::FileSystem { source, .. } => source.into(),
        trash::Error::Os { description, .. } | trash::Error::Unknown { description } => {
            FileError::Refused(plain_text(&description))
        }
        _ => FileError::Unsupported,
    })
}
