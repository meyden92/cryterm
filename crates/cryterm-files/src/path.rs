use std::{
    fmt,
    path::{Path, PathBuf},
};

use cryterm_ssh::{RemotePath, plain_text};

use crate::{
    FileError,
    name::{bytes_of_name, device_name, is_name},
};

/// Where a file is: on this device or on a Host.
///
/// On Windows, the empty path of the device stands for all its drives.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum FilePath {
    Device(PathBuf),
    Host(RemotePath),
}

impl FilePath {
    /// The folder of the user on this device.
    pub fn home() -> Option<Self> {
        dirs::home_dir().map(Self::Device)
    }

    /// Something in this folder, or `None` if it cannot have such a name.
    pub fn join(&self, name: &str) -> Option<Self> {
        self.child(name.as_bytes()).ok()
    }

    /// The same for a name in bytes.
    pub(crate) fn child(&self, name: &[u8]) -> Result<Self, FileError> {
        match self {
            Self::Device(path) => Ok(Self::Device(path.join(device_name(name)?))),
            Self::Host(path) if is_name(name) => Ok(Self::Host(path.join(name))),
            Self::Host(_) => Err(FileError::InvalidName),
        }
    }

    /// The name, for something on another system as well.
    pub(crate) fn name(&self) -> Result<Vec<u8>, FileError> {
        match self {
            Self::Device(path) => bytes_of_name(path),
            Self::Host(path) if is_name(path.name()) => Ok(path.name().to_vec()),
            Self::Host(_) => Err(FileError::InvalidName),
        }
    }

    /// The folder it is in, or `None` for the topmost one.
    pub fn parent(&self) -> Option<Self> {
        match self {
            Self::Device(path) => match path.parent() {
                Some(parent) => Some(Self::Device(parent.to_owned())),
                None => (cfg!(windows) && is_drive(path)).then(|| Self::Device(PathBuf::new())),
            },
            Self::Host(path) => path.parent().map(Self::Host),
        }
    }

    /// How many bytes it has.
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Device(path) => path.as_os_str().len(),
            Self::Host(path) => path.as_bytes().len(),
        }
    }

    /// As a single harmless line, for the screen only.
    pub fn text(&self) -> String {
        match self {
            Self::Device(path) => plain_text(&path.to_string_lossy()),
            Self::Host(path) => path.text(),
        }
    }

    /// The last part of [`Self::text`], or all of it for the topmost folder.
    pub fn name_text(&self) -> String {
        let name = match self {
            Self::Device(path) => path.file_name().map(|name| name.to_string_lossy()),
            Self::Host(path) => Some(String::from_utf8_lossy(path.name())),
        };
        match name {
            Some(name) if !name.is_empty() => shown_name(&name),
            _ => self.text(),
        }
    }

    /// All folders from the topmost one down to this one.
    pub fn parts(&self) -> Vec<Self> {
        let mut parts = vec![self.clone()];
        while let Some(parent) = parts.last().and_then(Self::parent) {
            parts.push(parent);
        }
        parts.reverse();
        parts
    }

    /// What the user has typed: a full path, or one that begins with `~` for `home`, which
    /// also tells whose path it is.
    pub fn parse(text: &str, home: &Self) -> Option<Self> {
        if text.contains('\0') {
            return None;
        }
        let is_separator = |character| match home {
            Self::Device(_) => std::path::is_separator(character),
            Self::Host(_) => character == '/',
        };
        if let Some(rest) = text.strip_prefix('~') {
            if !rest.is_empty() && !rest.starts_with(is_separator) {
                return None;
            }
            let rest = rest.trim_matches(is_separator);
            return Some(match home {
                home if rest.is_empty() => home.clone(),
                Self::Device(home) => Self::Device(home.join(rest)),
                Self::Host(home) => Self::Host(home.join(rest.as_bytes())),
            });
        }
        match home {
            Self::Device(_) => {
                // `C:` alone would be a folder in which some program has been.
                let is_bare_drive = cfg!(windows) && text.len() == 2 && text.ends_with(':');
                let path = PathBuf::from(match is_bare_drive {
                    true => format!("{text}\\"),
                    false => text.to_owned(),
                });
                // Without what is of no use, such as a slash at the end.
                let path: PathBuf = path.components().collect();
                path.is_absolute().then_some(Self::Device(path))
            }
            Self::Host(_) => {
                let parts = text.strip_prefix('/')?.split('/');
                let parts = parts.filter(|part| !matches!(*part, "" | "."));
                let root = RemotePath::from("/");
                let path = parts.fold(root, |path, part| path.join(part.as_bytes()));
                Some(Self::Host(path))
            }
        }
    }

    /// Whether it is `other` or somewhere in it, as far as the paths tell.
    pub fn is_within(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Device(path), Self::Device(other)) => path.starts_with(other),
            (Self::Host(_), Self::Host(_)) => self.parts().contains(other),
            _ => false,
        }
    }
}

fn is_drive(path: &Path) -> bool {
    path.as_os_str().to_string_lossy().ends_with([':', '\\']) && !path.starts_with(r"\\")
}

/// A name for the screen, which must not be missing there.
fn shown_name(name: &str) -> String {
    match plain_text(name) {
        shown if shown.is_empty() => "\u{fffd}".to_owned(),
        shown => shown,
    }
}

/// Without the path, which nobody but the user should see.
impl fmt::Debug for FilePath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Device(_) => "Device(..)",
            Self::Host(_) => "Host(..)",
        })
    }
}
