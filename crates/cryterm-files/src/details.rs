use std::{fs, time::SystemTime};

use cryterm_ssh::{EntryKind, RemoteEntry};

use crate::FilePath;

/// What both a Host and this device tell about a file.
#[derive(Clone, Copy)]
pub(crate) struct Details {
    pub(crate) kind: EntryKind,
    pub(crate) size: u64,
    pub(crate) modified: Option<SystemTime>,
    pub(crate) mode: Option<u32>,
    /// The user and the group.
    pub(crate) owner: Option<(u32, u32)>,
}

impl From<&RemoteEntry> for Details {
    fn from(entry: &RemoteEntry) -> Self {
        Self {
            kind: entry.kind,
            size: entry.size,
            modified: entry.modified,
            mode: entry.mode,
            owner: entry.owner.zip(entry.group),
        }
    }
}

impl From<&fs::Metadata> for Details {
    fn from(metadata: &fs::Metadata) -> Self {
        let kind = match metadata.file_type() {
            kind if kind.is_symlink() => EntryKind::Link,
            kind if kind.is_dir() => EntryKind::Folder,
            kind if kind.is_file() => EntryKind::File,
            _ => EntryKind::Other,
        };
        #[cfg(unix)]
        let (mode, owner) = {
            use std::os::unix::fs::MetadataExt as _;
            (
                Some(metadata.mode() & 0o7777),
                Some((metadata.uid(), metadata.gid())),
            )
        };
        #[cfg(not(unix))]
        let (mode, owner) = (None, None);
        Self {
            kind,
            size: metadata.len(),
            modified: metadata.modified().ok(),
            mode,
            owner,
        }
    }
}

/// Something with its place.
#[derive(Clone)]
pub(crate) struct Node {
    pub(crate) path: FilePath,
    pub(crate) details: Details,
}

impl Node {
    pub(crate) fn is_folder(&self) -> bool {
        self.details.kind == EntryKind::Folder
    }
}
