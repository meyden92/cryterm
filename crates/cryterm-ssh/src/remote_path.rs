use std::fmt;

use crate::host_text::plain;

/// A path on a Host: bytes, because a Host does not have to use UTF-8.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct RemotePath(Vec<u8>);

impl RemotePath {
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn join(&self, name: &[u8]) -> Self {
        let mut path = self.0.clone();
        if !path.is_empty() && !path.ends_with(b"/") {
            path.push(b'/');
        }
        path.extend_from_slice(name);
        Self(path)
    }

    /// The folder it is in, or `None` for the topmost one and for a lone name.
    pub fn parent(&self) -> Option<Self> {
        let path = without_slashes(&self.0);
        let slash = path.iter().rposition(|&byte| byte == b'/')?;
        let parent = without_slashes(&path[..slash]);
        Some(match parent {
            [] => Self(b"/".to_vec()),
            parent => Self(parent.to_vec()),
        })
    }

    /// The last part, which is empty for the topmost folder.
    pub fn name(&self) -> &[u8] {
        let path = without_slashes(&self.0);
        path.rsplit(|&byte| byte == b'/').next().unwrap_or_default()
    }

    /// As a single harmless line, for the screen only.
    pub fn text(&self) -> String {
        plain(&String::from_utf8_lossy(&self.0))
    }
}

fn without_slashes(mut path: &[u8]) -> &[u8] {
    while let [rest @ .., b'/'] = path {
        path = rest;
    }
    path
}

impl From<Vec<u8>> for RemotePath {
    fn from(path: Vec<u8>) -> Self {
        Self(path)
    }
}

impl From<&str> for RemotePath {
    fn from(path: &str) -> Self {
        Self(path.as_bytes().to_vec())
    }
}

/// Without the path, which nobody but the user should see.
impl fmt::Debug for RemotePath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("RemotePath").finish_non_exhaustive()
    }
}
