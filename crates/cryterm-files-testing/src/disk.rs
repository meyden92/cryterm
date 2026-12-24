use std::{
    collections::HashMap,
    ffi::OsString,
    fs::{self, File, FileTimes, Metadata},
    io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use cryterm_ssh::EntryKind;
use russh_sftp::protocol::{FileAttributes, FileMode, StatusCode};

use crate::{GROUP_ID, USER_ID};

/// How many links lead on until it is a circle.
const MAX_LINKS: usize = 40;

/// What a user needs to be allowed.
#[derive(Clone, Copy)]
pub(crate) enum Access {
    Read = 0o4,
    Write = 0o2,
    /// For a folder: to get to what is in it.
    Enter = 0o1,
}

/// The folder that a Host shows, with rights and owners of its own.
pub(crate) struct Disk {
    folder: PathBuf,
    /// By full path. Whatever is missing has the rights of the real file.
    modes: HashMap<Vec<u8>, u32>,
    owners: HashMap<Vec<u8>, (u32, u32)>,
    pub(crate) refused: Vec<String>,
    /// Folder, name and kind.
    pub(crate) invented: Vec<(String, Vec<u8>, EntryKind)>,
    pub(crate) is_root: bool,
    pub(crate) ignores_case: bool,
    pub(crate) has_no_times: bool,
}

/// Something on the disk, whether it exists or not.
#[derive(Clone)]
pub(crate) struct Place {
    /// The full path without links.
    parts: Vec<Vec<u8>>,
    pub(crate) real: PathBuf,
    /// Of a link itself.
    pub(crate) metadata: Option<Metadata>,
}

impl Place {
    pub(crate) fn path(&self) -> Vec<u8> {
        match self.parts.is_empty() {
            true => b"/".to_vec(),
            false => self
                .parts
                .iter()
                .flat_map(|part| [b"/", &part[..]].concat())
                .collect(),
        }
    }

    pub(crate) fn existing(&self) -> Result<&Metadata, StatusCode> {
        self.metadata.as_ref().ok_or(StatusCode::NoSuchFile)
    }

    pub(crate) fn is_folder(&self) -> bool {
        self.metadata.as_ref().is_some_and(Metadata::is_dir)
    }
}

impl Disk {
    pub(crate) fn new(folder: &Path) -> Self {
        Self {
            folder: folder.to_owned(),
            modes: HashMap::new(),
            owners: HashMap::new(),
            refused: Vec::new(),
            invented: Vec::new(),
            is_root: false,
            ignores_case: false,
            has_no_times: false,
        }
    }

    /// Finds what is at `path`. A link at its end is only followed if `follow` is set.
    pub(crate) fn locate(&self, path: &[u8], follow: bool) -> Result<Place, StatusCode> {
        let mut parts: Vec<Vec<u8>> = Vec::new();
        let split = |path: &[u8]| -> Vec<Vec<u8>> {
            let parts = path.split(|&byte| byte == b'/').rev();
            parts
                .filter(|part| !part.is_empty())
                .map(<[u8]>::to_vec)
                .collect()
        };
        // The next one is the last.
        let mut left = split(path);
        let mut links = 0;
        while let Some(part) = left.pop() {
            match &part[..] {
                b"." => continue,
                b".." => {
                    parts.pop();
                    continue;
                }
                _ => {}
            }
            let folder = self.place(parts.clone())?;
            if !folder.is_folder() {
                return Err(StatusCode::NoSuchFile);
            }
            self.check(&folder, Access::Enter)?;
            parts.push(self.name_on_disk(&folder, part));
            let place = self.place(parts.clone())?;
            let is_link = place.metadata.as_ref().is_some_and(Metadata::is_symlink);
            if is_link && (follow || !left.is_empty()) {
                links += 1;
                if links > MAX_LINKS {
                    return Err(StatusCode::Failure);
                }
                let target = fs::read_link(&place.real).map_err(status)?;
                let target = target.into_os_string().into_encoded_bytes();
                match target.starts_with(b"/") {
                    true => parts.clear(),
                    false => drop(parts.pop()),
                }
                left.extend(split(&target));
            }
        }
        let place = self.place(parts)?;
        let path = place.path();
        let is_refused = self.refused.iter().any(|refused| {
            let rest = path.strip_prefix(refused.trim_end_matches('/').as_bytes());
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(b"/"))
        });
        match is_refused {
            true => Err(StatusCode::PermissionDenied),
            false => Ok(place),
        }
    }

    /// Something in a folder, with the full path that it has there.
    pub(crate) fn listed(&self, path: &[u8]) -> Result<Place, StatusCode> {
        let parts = path.split(|&byte| byte == b'/');
        let parts = parts.filter(|part| !part.is_empty()).map(<[u8]>::to_vec);
        self.place(parts.collect())
    }

    fn place(&self, parts: Vec<Vec<u8>>) -> Result<Place, StatusCode> {
        let mut real = self.folder.clone();
        for part in &parts {
            real.push(os_name(part).ok_or(StatusCode::Failure)?);
        }
        let metadata = fs::symlink_metadata(&real).ok();
        Ok(Place {
            parts,
            real,
            metadata,
        })
    }

    /// How the disk writes the name if it does not care about its case.
    fn name_on_disk(&self, folder: &Place, name: Vec<u8>) -> Vec<u8> {
        if !self.ignores_case {
            return name;
        }
        let wanted = String::from_utf8_lossy(&name).to_lowercase();
        let entries = fs::read_dir(&folder.real).into_iter().flatten().flatten();
        let mut names = entries.map(|entry| entry.file_name().into_encoded_bytes());
        names
            .find(|name| String::from_utf8_lossy(name).to_lowercase() == wanted)
            .unwrap_or(name)
    }

    /// The same place with exactly this name, for one that is about to get it.
    pub(crate) fn named(&self, place: &Place, path: &[u8]) -> Result<Place, StatusCode> {
        let name = path
            .rsplit(|&byte| byte == b'/')
            .find(|part| !part.is_empty());
        let mut parts = place.parts.clone();
        parts.pop();
        parts.push(name.unwrap_or_default().to_vec());
        self.place(parts)
    }

    fn folder_of(&self, place: &Place) -> Result<Place, StatusCode> {
        let mut parts = place.parts.clone();
        // Nothing can be done to the topmost folder.
        parts.pop().ok_or(StatusCode::PermissionDenied)?;
        self.place(parts)
    }

    fn mode(&self, place: &Place) -> u32 {
        self.modes.get(&place.path()).copied().unwrap_or_else(|| {
            #[cfg(unix)]
            if let Some(metadata) = &place.metadata {
                return std::os::unix::fs::PermissionsExt::mode(&metadata.permissions()) & 0o7777;
            }
            if place.is_folder() { 0o755 } else { 0o644 }
        })
    }

    fn owner(&self, place: &Place) -> (u32, u32) {
        let owner = self.owners.get(&place.path());
        owner.copied().unwrap_or((USER_ID, GROUP_ID))
    }

    pub(crate) fn check(&self, place: &Place, access: Access) -> Result<(), StatusCode> {
        let mode = self.mode(place);
        let allowed = match self.owner(place) {
            (USER_ID, _) => mode >> 6,
            (_, GROUP_ID) => mode >> 3,
            _ => mode,
        };
        match self.is_root || allowed & access as u32 != 0 {
            true => Ok(()),
            false => Err(StatusCode::PermissionDenied),
        }
    }

    /// Whether the user may create, remove and rename things beside this one.
    pub(crate) fn check_folder_of(&self, place: &Place) -> Result<(), StatusCode> {
        let folder = self.folder_of(place)?;
        if !folder.is_folder() {
            return Err(StatusCode::NoSuchFile);
        }
        self.check(&folder, Access::Write)?;
        self.check(&folder, Access::Enter)
    }

    pub(crate) fn attributes(&self, place: &Place) -> Result<FileAttributes, StatusCode> {
        let metadata = place.existing()?;
        let kind = match metadata.file_type() {
            kind if kind.is_dir() => EntryKind::Folder,
            kind if kind.is_symlink() => EntryKind::Link,
            kind if kind.is_file() => EntryKind::File,
            _ => EntryKind::Other,
        };
        let mode = match kind {
            EntryKind::Link => 0o777,
            _ => self.mode(place),
        };
        let (user, group) = self.owner(place);
        let modified = metadata.modified().unwrap_or(UNIX_EPOCH);
        let modified = modified.duration_since(UNIX_EPOCH).unwrap_or_default();
        let modified = (!self.has_no_times).then_some(modified.as_secs() as u32);
        Ok(FileAttributes {
            size: Some(metadata.len()),
            uid: Some(user),
            gid: Some(group),
            permissions: Some(mode | bits_of(kind)),
            atime: modified,
            mtime: modified,
            ..FileAttributes::default()
        })
    }

    /// Changes what is `Some`, as far as the user may.
    pub(crate) fn change(&mut self, place: &Place, to: &FileAttributes) -> Result<(), StatusCode> {
        let metadata = place.existing()?;
        let owner = self.owner(place);
        let is_allowed = self.is_root || owner.0 == USER_ID;
        if let Some(size) = to.size {
            self.check(place, Access::Write)?;
            let file = File::options().write(true).open(&place.real);
            file.and_then(|file| file.set_len(size)).map_err(status)?;
        }
        if let Some(mode) = to.permissions {
            is_allowed
                .then_some(())
                .ok_or(StatusCode::PermissionDenied)?;
            self.modes.insert(place.path(), mode & 0o7777);
        }
        if let Some(modified) = to.mtime {
            is_allowed
                .then_some(())
                .ok_or(StatusCode::PermissionDenied)?;
            let modified = UNIX_EPOCH + Duration::from_secs(modified.into());
            set_modified(&place.real, metadata, modified).map_err(status)?;
        }
        if let (Some(user), Some(group)) = (to.uid, to.gid)
            && (user, group) != owner
        {
            self.is_root
                .then_some(())
                .ok_or(StatusCode::PermissionDenied)?;
            self.owners.insert(place.path(), (user, group));
        }
        Ok(())
    }

    /// Something new, whose rights are not those that this device gave it.
    pub(crate) fn created(&mut self, path: Vec<u8>, mode: u32) {
        self.modes.insert(path, mode);
    }

    pub(crate) fn removed(&mut self, path: &[u8]) {
        self.modes.remove(path);
        self.owners.remove(path);
    }

    pub(crate) fn moved(&mut self, from: &[u8], to: &[u8]) {
        self.removed(to);
        move_keys(&mut self.modes, from, to);
        move_keys(&mut self.owners, from, to);
    }

    pub(crate) fn set_owner(&mut self, path: &str, owner: u32, group: u32) {
        let path = self.known(path).path();
        self.owners.insert(path, (owner, group));
    }

    pub(crate) fn owner_of(&self, path: &str) -> (u32, u32) {
        self.owner(&self.known(path))
    }

    pub(crate) fn set_mode(&mut self, path: &str, mode: u32) {
        let path = self.known(path).path();
        self.modes.insert(path, mode);
    }

    pub(crate) fn mode_of(&self, path: &str) -> u32 {
        self.mode(&self.known(path))
    }

    fn known(&self, path: &str) -> Place {
        let place = self.listed(path.as_bytes());
        let place = place.expect("the path fits this system");
        assert!(place.metadata.is_some(), "{path} exists");
        place
    }
}

fn move_keys<T>(map: &mut HashMap<Vec<u8>, T>, from: &[u8], to: &[u8]) {
    let is_moved = |path: &Vec<u8>, _: &mut T| {
        let rest = path.strip_prefix(from);
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(b"/"))
    };
    let moved: Vec<_> = map.extract_if(is_moved).collect();
    for (path, value) in moved {
        map.insert([to, &path[from.len()..]].concat(), value);
    }
}

pub(crate) fn bits_of(kind: EntryKind) -> u32 {
    match kind {
        EntryKind::File => FileMode::REG.bits(),
        EntryKind::Folder => FileMode::DIR.bits(),
        EntryKind::Link => FileMode::LNK.bits(),
        EntryKind::Other => FileMode::FIFO.bits(),
    }
}

/// `None` if this system cannot have such a name.
pub(crate) fn os_name(name: &[u8]) -> Option<OsString> {
    #[cfg(unix)]
    return Some(std::os::unix::ffi::OsStringExt::from_vec(name.to_vec()));
    #[cfg(not(unix))]
    String::from_utf8(name.to_vec()).ok().map(OsString::from)
}

pub(crate) fn status(error: io::Error) -> StatusCode {
    match error.kind() {
        io::ErrorKind::NotFound => StatusCode::NoSuchFile,
        io::ErrorKind::PermissionDenied => StatusCode::PermissionDenied,
        _ => StatusCode::Failure,
    }
}

fn set_modified(path: &Path, metadata: &Metadata, modified: SystemTime) -> io::Result<()> {
    // Windows only lets those change the time who may write, and nobody can write a folder.
    let file = File::options()
        .read(true)
        .write(!metadata.is_dir())
        .open(path)?;
    file.set_times(FileTimes::new().set_modified(modified))
}
