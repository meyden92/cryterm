//! What happens when the user opens a file.

use std::path::{Path, PathBuf};

use cryterm_files::{Entry, FilePath, is_run_when_opened};
use gpui_kit::{Context, Window};

use super::FilePane;
use crate::{
    file_list::is_folder,
    file_place::Place,
    host_import::one_file,
    programs::{is_shell_script, program_for, remember_program},
    vault_form::NO_FILE_DIALOG,
};

impl FilePane {
    /// Goes to a folder, and shows a file in the program for it. One of a Host never runs.
    pub(super) fn open(&mut self, entry: &Entry, window: &mut Window, cx: &mut Context<Self>) {
        if is_folder(entry) {
            return self.go_to(entry.path.clone(), window, cx);
        }
        if let FilePath::Device(path) = &entry.path {
            return cx.open_with_system(path);
        }
        let Some(contents) = self.context.vault.read(cx).contents() else {
            return;
        };
        let program = program_for(&contents.settings, &entry.name).map(Path::to_owned);
        match program {
            Some(program) if program.exists() => {
                self.open_with(entry, Some(program), window, cx);
            }
            None if !is_run_when_opened(Path::new(&entry.name)) => {
                self.open_with(entry, None, window, cx);
            }
            _ => self.choose_program(entry, window, cx),
        }
    }

    fn open_with(
        &mut self,
        entry: &Entry,
        program: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(Place::Host(host)), FilePath::Host(file)) = (&self.place, &entry.path) else {
            return;
        };
        let opened = self.context.working_copies.update(cx, |copies, cx| {
            copies.open(host, file.clone(), program, window, cx)
        });
        if let Err(error) = opened {
            let text = format!("“{}” was not opened. {error}", entry.name);
            self.tell(text, cx);
        }
    }

    /// Lets the user choose a program, which then opens all files of the same type.
    pub(super) fn choose_program(
        &mut self,
        entry: &Entry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let place = self.place.clone();
        let entry = entry.clone();
        let chosen = cx.prompt_for_paths(one_file());
        cx.spawn_in(window, async move |pane, cx| {
            let chosen = chosen.await;
            // Fails when the window is gone.
            let _ = pane.update_in(cx, |pane, window, cx| {
                // The Vault may have locked, and the user may have gone on to another Host.
                if pane.context.vault.read(cx).contents().is_none() || pane.place != place {
                    return;
                }
                let program = match chosen {
                    Ok(Ok(paths)) => paths.unwrap_or_default().pop(),
                    Ok(Err(_)) | Err(_) => return pane.tell(NO_FILE_DIALOG.to_owned(), cx),
                };
                let Some(program) = program else {
                    return;
                };
                if is_shell_script(&program) {
                    let text = "A “.bat” or “.cmd” file cannot open files of a host.";
                    return pane.tell(text.to_owned(), cx);
                }
                remember_program(&pane.context.vault, &entry.name, program.clone(), cx).detach();
                pane.open_with(&entry, Some(program), window, cx);
            });
        })
        .detach();
    }
}
