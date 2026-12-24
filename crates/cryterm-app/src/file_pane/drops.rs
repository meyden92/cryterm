//! What happens with files that the user drops on a File Pane or copies to it.

use cryterm_files::FilePath;
use gpui_kit::{Context, Window};

use super::FilePane;
use crate::{file_drag::Dropped, file_place::Place, file_texts::count};

impl FilePane {
    /// Whether dropping it on this folder would change something.
    pub fn accepts(&self, dropped: &Dropped, folder: &FilePath) -> bool {
        match dropped {
            Dropped::FromOutside(_) => true,
            Dropped::Files(dragged) => dragged.files().is_some_and(|(place, paths)| {
                self.place.as_ref() != Some(place) || obstacle(paths, folder, "").is_none()
            }),
        }
    }

    /// Moves what comes from this half, and copies everything else.
    pub fn receive(
        &mut self,
        dropped: &Dropped,
        folder: FilePath,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match dropped {
            Dropped::FromOutside(paths) => {
                let paths = paths.paths().iter().cloned().map(FilePath::Device);
                self.copy_here(Place::Device, paths.collect(), folder, window, cx);
            }
            Dropped::Files(dragged) => {
                let Some((place, paths)) = dragged.files().cloned() else {
                    return;
                };
                match dragged.half == self.half && self.place.as_ref() == Some(&place) {
                    true => self.move_into(paths, folder, window, cx),
                    false => self.copy_here(place, paths, folder, window, cx),
                }
            }
        }
    }

    /// Starts a transfer into this folder of the shown place.
    pub fn copy_here(
        &mut self,
        from: Place,
        sources: Vec<FilePath>,
        folder: FilePath,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(to) = self.place.clone() else {
            return;
        };
        if from == to
            && let Some(obstacle) = obstacle(&sources, &folder, "copied")
        {
            return self.tell(obstacle, cx);
        }
        self.context.transfers.update(cx, |transfers, cx| {
            transfers.start(from, sources, to, folder, window, cx);
        });
    }
}

/// Why it makes no sense to bring these files into a folder of the same place. `done` says
/// what would be done with them.
pub(super) fn obstacle(paths: &[FilePath], folder: &FilePath, done: &str) -> Option<String> {
    if let Some(path) = paths.iter().find(|path| folder.is_within(path)) {
        let name = path.name_text();
        return Some(format!("The folder “{name}” cannot be {done} into itself."));
    }
    let is_there = |path: &FilePath| path.parent().as_ref() == Some(folder);
    if !paths.iter().all(is_there) {
        return None;
    }
    Some(match paths {
        [path] => format!("“{}” is already in this folder.", path.name_text()),
        paths => format!("{} are already in this folder.", count(paths.len(), "item")),
    })
}
