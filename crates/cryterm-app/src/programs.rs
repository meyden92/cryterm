//! The programs that the user has chosen for files of a type, on this device alone.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use cryterm_vault::{Contents, Settings, VaultError};
use gpui_kit::{App, Entity, Task};
use tokio::{process::Command, time::timeout};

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

/// Whether Windows would run it with a shell, which could take parts of a file name for
/// commands.
pub(crate) fn is_shell_script(program: &Path) -> bool {
    let extension = program.extension().unwrap_or_default();
    cfg!(windows)
        && ["bat", "cmd"]
            .iter()
            .any(|it| extension.eq_ignore_ascii_case(it))
}

/// A program that ends with an error so soon has not shown the file.
const START_LIMIT: Duration = Duration::from_secs(2);

/// Starts the program with the file as its only argument. Fails with a reason for the user.
pub(crate) async fn start_program(program: PathBuf, file: PathBuf) -> Result<(), String> {
    let mut command = match cfg!(target_os = "macos") {
        true => {
            let mut open = Command::new("/usr/bin/open");
            open.arg("-a").arg(program);
            open
        }
        false => Command::new(program),
    };
    command
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut running = command
        .spawn()
        .map_err(|error| format!("The program cannot be started: {error}."))?;
    match timeout(START_LIMIT, running.wait()).await {
        Ok(Ok(status)) if !status.success() => {
            Err("The program has ended with an error at once.".to_owned())
        }
        _ => Ok(()),
    }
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
