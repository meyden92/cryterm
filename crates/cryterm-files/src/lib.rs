//! The files of this device and of a Host behind one interface: showing, changing and
//! copying them. Knows no user interface and no Vault.
//!
//! A Host is not trusted. It may name a file `../x`, or send a link and then files "in" it.

mod content;
mod details;
mod device;
mod error;
mod files;
mod name;
mod path;
mod transfer;
mod tree;
mod working_copy;

pub use cryterm_ssh::EntryKind;
pub use error::{FileError, Problem};
pub use files::{Entry, Files, FolderContents, ModeChange};
pub use path::FilePath;
pub use transfer::{
    ExistsAnswer, ExistsPrompt, Order, Progress, Rest, TransferEvent, TransferEvents,
    TransferHandle, put_file_beside, replace_file, resume, start,
};
pub use working_copy::{CopyState, WorkingCopy, WorkingCopyFolder, is_run_when_opened};
