//! The programs that the user has chosen for files of a type, on this device alone.

use std::path::{Path, PathBuf};

use cryterm_vault::{Contents, Settings, VaultError};
use gpui_kit::{App, Entity, Task};

use crate::VaultState;

/// The program for a file with this name. `None` if the default one of the system opens
/// it.
pub fn program_for<'a>(settings: &'a Settings, name: &str) -> Option<&'a Path> {
    settings
        .programs
        .get(&file_type(name))
        .map(PathBuf::as_path)
}

/// Opens files of the same type with this program from now on.
pub fn remember_program(
    vault: &Entity<VaultState>,
    name: &str,
    program: PathBuf,
    cx: &mut App,
) -> Task<Result<(), VaultError>> {
    let file_type = file_type(name);
    let change = move |contents: &mut Contents| {
        contents.settings.programs.insert(file_type, program);
    };
    vault.update(cx, |vault, cx| vault.change(change, cx))
}

/// The extension in lower case, or the whole name if there is none, as with `Dockerfile`
/// and `.env`.
fn file_type(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() => {
            extension.to_lowercase()
        }
        _ => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_type_of_a_file_by_its_name() {
        for (name, expected) in [
            ("nginx.CONF", "conf"),
            ("x.conf", "conf"),
            ("backup.tar.gz", "gz"),
            (".bashrc.old", "old"),
            ("Dockerfile", "Dockerfile"),
            (".env", ".env"),
            ("notes.", "notes."),
        ] {
            assert_eq!(file_type(name), expected, "{name}");
        }
    }
}
