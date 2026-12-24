//! Dragging files from one folder into another one, also from outside of CryTerm.

use std::cell::OnceCell;

use cryterm_files::{Entry, FilePath};
use cryterm_ui::tokens;
use gpui_kit::{Div, ExternalPaths, Hsla, Stateful, WeakEntity, prelude::*};

use crate::{
    file_pane::{FilePane, Half},
    file_place::Place,
    file_texts::count,
    tab_drag::DragPreview,
};

/// What hangs on the pointer while the user drags files.
pub(crate) struct DraggedFiles {
    /// Where they come from.
    pub half: Half,
    /// Empty until the user begins to drag, because most rows are never dragged.
    files: OnceCell<(Place, Vec<FilePath>)>,
}

impl DraggedFiles {
    /// `None` if the File Pane is gone.
    pub fn files(&self) -> Option<&(Place, Vec<FilePath>)> {
        self.files.get()
    }
}

/// Lets the user drag the file, together with all others that are selected if it is one of
/// them.
pub(crate) fn draggable(
    row: Stateful<Div>,
    entry: &Entry,
    half: Half,
    pane: WeakEntity<FilePane>,
) -> Stateful<Div> {
    let dragged = DraggedFiles {
        half,
        files: OnceCell::new(),
    };
    let entry = entry.clone();
    row.on_drag(dragged, move |dragged, _, _, cx| {
        let pane = pane.upgrade();
        let pane = pane.as_ref().map(|pane| pane.read(cx));
        let entries = pane.map_or(Vec::new(), |pane| pane.with_selected(&entry, cx));
        if let Some(place) = pane.and_then(FilePane::place) {
            let paths = entries.iter().map(|entry| entry.path.clone());
            // Always the first time, because every drag has its own.
            let _ = dragged.files.set((place.clone(), paths.collect()));
        }
        let text = match entries.as_slice() {
            [entry] => entry.name.clone(),
            entries => count(entries.len(), "item"),
        };
        cx.new(|_| DragPreview(text.into()))
    })
}

/// What the user drops on a folder.
pub(crate) enum Dropped<'a> {
    Files(&'a DraggedFiles),
    /// Such as from the Finder or the Explorer.
    FromOutside(&'a ExternalPaths),
}

/// Lets files be dropped on something that stands for a folder of the File Pane.
pub(crate) fn drop_target(
    target: Stateful<Div>,
    pane: &WeakEntity<FilePane>,
    folder: impl Fn(&FilePane) -> Option<FilePath> + Clone + 'static,
) -> Stateful<Div> {
    let target = target_for(target, pane, folder.clone(), |files| Dropped::Files(files));
    target_for(target, pane, folder, |paths| Dropped::FromOutside(paths))
}

fn target_for<T: 'static>(
    target: Stateful<Div>,
    pane: &WeakEntity<FilePane>,
    folder: impl Fn(&FilePane) -> Option<FilePath> + Clone + 'static,
    dropped: fn(&T) -> Dropped<'_>,
) -> Stateful<Div> {
    let (pane, shown, shown_folder) = (pane.clone(), pane.clone(), folder.clone());
    target
        .drag_over::<T>(move |style, dragged, _, cx| {
            let accepts = shown.upgrade().is_some_and(|pane| {
                let pane = pane.read(cx);
                let folder = shown_folder(pane);
                folder.is_some_and(|folder| pane.accepts(&dropped(dragged), &folder))
            });
            match accepts {
                true => style.bg(Hsla::from(tokens::HOVER)),
                false => style,
            }
        })
        .on_drop(move |dragged: &T, window, cx| {
            // Fails when the window is gone.
            let _ = pane.update(cx, |pane, cx| {
                if let Some(folder) = folder(pane) {
                    pane.receive(&dropped(dragged), folder, window, cx);
                }
            });
        })
}
