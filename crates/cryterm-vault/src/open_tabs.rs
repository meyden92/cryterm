//! What is kept beside the Vault for the next start, encrypted with a key of its own: which
//! tabs are open, and what was written in their terminals.
//!
//! | Bytes | Meaning |
//! | --: | :-- |
//! | 7 | `CRYOPEN` |
//! | 2 | Format version, little-endian |
//! | | JSON of the tabs or the history of one terminal, encrypted |
//!
//! Everything before the content is authenticated with it, together with the ID of the Vault
//! and the name of the file. So none of them opens in the place of another.

use std::{fs, path::Path};

use cryterm_sync_protocol::VaultId;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{
    contents::{Host, HostId, WorkspaceId, WorkspaceView, ids},
    crypto::{self, open_tabs_key},
    file::{not_read, read_bytes, to_padded_json},
    folder,
    layout::Layout,
    secret::VaultKey,
    vault::{Vault, VaultError, not_written},
};

const MAGIC: &[u8; 7] = b"CRYOPEN";
/// There is no conversion: a new one costs the open tabs once.
const VERSION: u16 = 1;

ids!(
    /// Stays the same for as long as the terminal is open, also across a restart.
    OpenTerminalId,
);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenTabs {
    pub tabs: Vec<OpenTab>,
    /// The position of the tab that is shown. `None` when none is.
    pub shown: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenTab {
    pub layout: Layout<OpenTerminal>,
    pub view: WorkspaceView,
    pub active: OpenTerminalId,
    pub saved_as: Option<WorkspaceId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenTerminal {
    pub id: OpenTerminalId,
    pub target: OpenTarget,
    /// Whether it was connected or about to be, and not ended.
    pub goes_on: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OpenTarget {
    Host(HostId),
    /// From Quick Connect.
    Unsaved(Box<Host>),
    LocalShell,
}

impl OpenTerminalId {
    fn file_name(self) -> String {
        let digits = self.0.iter().map(|byte| format!("{byte:02x}"));
        format!("{}{}", folder::HISTORY_PREFIX, digits.collect::<String>())
    }
}

/// Like every way to write beside the Vault, each of these replaces a file as a whole or not
/// at all.
impl Vault {
    pub fn write_open_tabs(&self, tabs: &OpenTabs) -> Result<(), VaultError> {
        self.write_sealed(folder::OPEN_TABS, &to_padded_json(tabs)?)
    }

    /// `None` if there is nothing that this Vault can read.
    pub fn read_open_tabs(&self) -> Result<Option<OpenTabs>, VaultError> {
        let Some(json) = self.read_sealed(folder::OPEN_TABS)? else {
            return Ok(None);
        };
        let tabs = serde_json::from_slice(&json);
        if tabs.is_err() {
            log_unusable("has an unknown form");
        }
        Ok(tabs.ok())
    }

    pub fn write_terminal_history(
        &self,
        id: OpenTerminalId,
        history: &[u8],
    ) -> Result<(), VaultError> {
        self.write_sealed(&id.file_name(), history)
    }

    /// `None` if there is nothing that this Vault can read.
    pub fn read_terminal_history(
        &self,
        id: OpenTerminalId,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, VaultError> {
        self.read_sealed(&id.file_name())
    }

    /// Deletes the history of every other terminal.
    pub fn keep_terminal_histories(&self, of: &[OpenTerminalId]) -> Result<(), VaultError> {
        let kept: Vec<_> = of.iter().map(|id| id.file_name()).collect();
        folder::delete_histories(self.dir(), |name| !kept.iter().any(|kept| kept == name))
            .map_err(not_written)
    }

    /// Encrypts everything again after the Vault has got another key or ID, so that the
    /// former key opens nothing any more. A file for which that fails is deleted.
    pub(crate) fn reseal_open_tabs(&self, former_id: VaultId, former_key: &VaultKey) {
        let histories = folder::histories(self.dir()).unwrap_or_else(|error| {
            tracing::warn!("the terminal histories do not get the new key: {error}");
            Vec::new()
        });
        for name in histories
            .iter()
            .map(String::as_str)
            .chain([folder::OPEN_TABS])
        {
            let content = read_sealed(self.dir(), name, former_id, former_key);
            let written = content.and_then(|content| match content {
                Some(content) => self.write_sealed(name, &content),
                None => Ok(()),
            });
            if let Err(error) = written {
                tracing::warn!("a file of the open tabs does not get the new key: {error}");
                if let Err(error) = fs::remove_file(self.dir().join(name)) {
                    tracing::warn!("it cannot be deleted either: {error}");
                }
            }
        }
    }

    fn write_sealed(&self, name: &str, content: &[u8]) -> Result<(), VaultError> {
        let mut bytes = start_of_file();
        bytes.extend(crypto::encrypt(
            &open_tabs_key(self.key()),
            &context(self.id(), name),
            content,
        ));
        self.write_beside(name, &bytes)
    }

    fn read_sealed(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>, VaultError> {
        read_sealed(self.dir(), name, self.id(), self.key())
    }
}

/// Reads a file that the Vault with this ID has written while it had this key.
fn read_sealed(
    dir: &Path,
    name: &str,
    id: VaultId,
    key: &VaultKey,
) -> Result<Option<Zeroizing<Vec<u8>>>, VaultError> {
    let bytes = match read_bytes(&dir.join(name)).map_err(not_read) {
        Err(VaultError::Missing) => {
            log_unusable("is missing");
            return Ok(None);
        }
        bytes => bytes?,
    };
    let Some(sealed) = bytes.strip_prefix(start_of_file().as_slice()) else {
        log_unusable("is damaged or of another version");
        return Ok(None);
    };
    let content = crypto::decrypt(&open_tabs_key(key), &context(id, name), sealed);
    if content.is_none() {
        log_unusable("is damaged or has another key");
    }
    Ok(content)
}

fn context(id: VaultId, name: &str) -> Vec<u8> {
    [&start_of_file(), &id.0[..], name.as_bytes()].concat()
}

fn start_of_file() -> Vec<u8> {
    [&MAGIC[..], &VERSION.to_le_bytes()].concat()
}

fn log_unusable(reason: &str) {
    tracing::info!(reason, "a file of the open tabs is not used");
}
