//! What the user can do with the files of a File Pane.

use std::path::Path;

use cryterm_files::{Entry, EntryKind, FileError, FilePath, Files, ModeChange, Problem};
use cryterm_ui::{TruncatedText, tokens};
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Entity, Focusable, Global, Hsla, IntoElement, Role,
    SharedString, Subscription, TestSupportExt, WeakEntity, Window, actions,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        input::{Enter, Escape, Input, InputEvent, InputState},
        menu::{PopupMenu, PopupMenuItem},
    },
    div,
    prelude::*,
    px,
};

use super::{FilePane, FilePaneEvent, drops::obstacle};
use crate::{
    app_window::notice,
    file_list::is_folder,
    file_place::Place,
    file_texts::count,
    form_dialog::open_form,
    permissions_form::PermissionsForm,
    question::{self, Question},
    runtime,
};

actions!(file_pane, [Rename, Delete, CopyToOtherSide]);

/// Where deleted files of this device go instead of the trash of the system, so that a
/// test does not fill the one of the computer that it runs on.
pub struct TrashForTests(pub fn(&Path) -> Result<(), FileError>);

impl Global for TrashForTests {}

/// What the user gives a name to.
#[derive(Clone, PartialEq)]
pub(crate) enum Named {
    NewFolder,
    NewFile,
    Existing(FilePath),
}

/// The field in the list for a name.
pub(crate) struct Naming {
    pub named: Named,
    field: Entity<InputState>,
    /// It is about to get the name.
    is_under_way: bool,
    _events: Subscription,
}

impl Naming {
    pub fn label(&self) -> &'static str {
        match self.named {
            Named::NewFolder => "Name of the new folder",
            Named::NewFile => "Name of the new file",
            Named::Existing(_) => "New name",
        }
    }

    /// Takes the place of the name in its row.
    pub fn row(&self, pane: &WeakEntity<FilePane>) -> impl IntoElement + use<> {
        let pane = pane.clone();
        div()
            .id("new-name")
            .flex_1()
            .min_w_0()
            // A click is for the field and not for the row.
            .occlude()
            // Otherwise the list would open the selected file as well.
            .on_action(|_: &Enter, _, _| {})
            .on_action(move |_: &Escape, window, cx| {
                // Fails when the window is gone.
                let _ = pane.update(cx, |pane, cx| pane.stop_naming(window, cx));
            })
            .test_support()
            .child(
                Input::new(&self.field)
                    .id("name")
                    .xsmall()
                    .aria_label(self.label()),
            )
    }
}

/// Tells above the files what has not worked.
pub(super) struct Notice {
    text: String,
    problems: Vec<Problem>,
    shows_problems: bool,
}

impl FilePane {
    /// All that are selected if this one is, or else only this one.
    pub fn with_selected(&self, entry: &Entry, cx: &App) -> Vec<Entry> {
        let selected = self.selected(cx);
        match selected.iter().any(|other| other.path == entry.path) {
            true => selected,
            false => vec![entry.clone()],
        }
    }

    /// What the user can do with a file, and most of it also with all others that are
    /// selected with it.
    pub fn context_menu(entry: &Entry, menu: PopupMenu, cx: &Context<Self>) -> PopupMenu {
        let pane = cx.entity();
        let item =
            |label: &'static str,
             on_click: fn(&mut Self, Vec<Entry>, &mut Window, &mut Context<Self>)| {
                let (pane, entry) = (pane.clone(), entry.clone());
                PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    pane.update(cx, |pane, cx| {
                        let entries = pane.with_selected(&entry, cx);
                        pane.focus(window, cx);
                        on_click(pane, entries, window, cx);
                    });
                })
            };
        let single =
            |label: &'static str,
             on_click: fn(&mut Self, &Entry, &mut Window, &mut Context<Self>)| {
                let (pane, entry) = (pane.clone(), entry.clone());
                PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    pane.update(cx, |pane, cx| {
                        pane.focus(window, cx);
                        on_click(pane, &entry, window, cx);
                    });
                })
            };
        // The rights there are of another kind.
        let has_rights = !matches!(entry.path, FilePath::Device(_)) || !cfg!(windows);
        let has_rights = has_rights && entry.kind != EntryKind::Link;
        let is_file_of_host = matches!(entry.path, FilePath::Host(_)) && !is_folder(entry);
        menu.item(single("Open", Self::open))
            .when(is_file_of_host, |menu| {
                menu.item(single("Open with…", Self::choose_program))
            })
            .item(item("Copy to other side", |pane, entries, _, cx| {
                pane.copy_to_other_side(&entries, cx);
            }))
            .separator()
            .item(single("Rename", |pane, entry, window, cx| {
                pane.start_naming(Named::Existing(entry.path.clone()), window, cx);
            }))
            .item(item("Copy path", |pane, entries, _, cx| {
                pane.copy_paths(&entries, cx);
            }))
            .when(has_rights, |menu| {
                menu.item(item("Permissions…", |pane, entries, window, cx| {
                    pane.ask_for_rights(entries, window, cx);
                }))
            })
            .separator()
            .item(item("Delete…", |pane, entries, window, cx| {
                pane.ask_to_delete(&entries, window, cx);
            }))
    }

    pub(super) fn copy_to_other_side(&self, entries: &[Entry], cx: &mut Context<Self>) {
        let paths: Vec<_> = entries.iter().map(|entry| entry.path.clone()).collect();
        if !paths.is_empty() {
            cx.emit(FilePaneEvent::CopyToOtherSide(paths));
        }
    }

    /// Puts one path on each line.
    fn copy_paths(&mut self, entries: &[Entry], cx: &mut Context<Self>) {
        let paths = entries.iter().map(|entry| match &entry.path {
            FilePath::Device(path) => path.to_str(),
            FilePath::Host(path) => std::str::from_utf8(path.as_bytes()).ok(),
        });
        // In a shell, the rest of a name behind a line break would be a command of its own.
        let paths = paths.map(|path| path.filter(|path| !path.contains(char::is_control)));
        match paths.collect::<Option<Vec<_>>>() {
            Some(paths) => cx.write_to_clipboard(ClipboardItem::new_string(paths.join("\n"))),
            None => {
                let text = "The path was not copied, because its name is not plain text.";
                self.tell(text.to_owned(), cx);
            }
        }
    }

    /// Shows the field for a name in the list.
    pub(super) fn start_naming(
        &mut self,
        named: Named,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.files(cx).is_none() || self.folder.is_none() {
            return;
        }
        self.notice = None;
        let field = cx.new(|cx| InputState::new(window, cx));
        if let Named::Existing(path) = &named {
            let name = path.name_text();
            field.update(cx, |field, cx| {
                field.set_value(name.clone(), window, cx);
                field.set_selected_range(0..name.len() - extension(&name).len(), cx);
            });
        }
        let events = cx.subscribe_in(
            &field,
            window,
            |pane, field, event, window, cx| match event {
                InputEvent::PressEnter { .. } => pane.finish_naming(window, cx),
                // Another program may only be in front of the window for a while.
                InputEvent::Blur if !field.focus_handle(cx).is_focused(window) => {
                    pane.end_naming(cx);
                }
                InputEvent::Change => {
                    pane.notice = None;
                    cx.notify();
                }
                InputEvent::Blur | InputEvent::Focus => {}
            },
        );
        field.focus_handle(cx).focus(window, cx);
        self.table.update(cx, |table, cx| {
            let list = table.delegate_mut();
            list.naming = Some(Naming {
                named,
                field,
                is_under_way: false,
                _events: events,
            });
            let row = list.naming_row();
            table.refresh(cx);
            if let Some(row) = row
                && !table.visible_range().rows().contains(&row)
            {
                table.scroll_to_row(row, cx);
            }
        });
        cx.notify();
    }

    /// Whether the user is typing a name.
    pub(super) fn is_naming(&self, cx: &App) -> bool {
        self.table.read(cx).delegate().naming.is_some()
    }

    fn end_naming(&mut self, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            table.delegate_mut().naming = None;
            table.refresh(cx);
        });
        cx.notify();
    }

    fn stop_naming(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_naming(cx);
        self.notice = None;
        self.focus(window, cx);
    }

    fn finish_naming(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let naming = self.table.read(cx).delegate().naming.as_ref();
        let naming = naming.filter(|naming| !naming.is_under_way);
        let Some((named, name)) =
            naming.map(|naming| (naming.named.clone(), naming.field.read(cx).value()))
        else {
            return;
        };
        let is_old = matches!(&named, Named::Existing(path) if path.name_text() == *name);
        if name.is_empty() || is_old {
            return self.stop_naming(window, cx);
        }
        let (Some(files), Some(folder)) = (self.files(cx), self.folder.clone()) else {
            return;
        };
        self.set_under_way(true, cx);
        let named_there = runtime::spawn({
            let (folder, named) = (folder.clone(), named.clone());
            async move {
                match named {
                    Named::NewFolder => files.create_folder(&folder, &name).await,
                    Named::NewFile => files.create_file(&folder, &name).await,
                    Named::Existing(path) => files.rename(&path, &name).await,
                }
            }
        });
        let (place, hold) = (self.place.clone(), self.hold.clone());
        cx.spawn_in(window, async move |pane, cx| {
            let result = named_there.await;
            drop(hold);
            // Fails when the window is gone.
            let _ = pane.update_in(cx, |pane, window, cx| {
                // The user may have gone on to something else.
                let naming = pane.table.read(cx).delegate().naming.as_ref();
                let is_open = naming.is_some_and(|naming| naming.named == named)
                    && pane.folder.as_ref() == Some(&folder);
                match result {
                    Ok(path) => {
                        if is_open {
                            pane.stop_naming(window, cx);
                        }
                        pane.changed(place, vec![folder], vec![path], cx);
                    }
                    Err(error) => {
                        if is_open {
                            pane.set_under_way(false, cx);
                        }
                        pane.tell(error.to_string(), cx);
                    }
                }
            });
        })
        .detach();
    }

    fn set_under_way(&self, is_under_way: bool, cx: &mut Context<Self>) {
        self.table.update(cx, |table, _| {
            if let Some(naming) = &mut table.delegate_mut().naming {
                naming.is_under_way = is_under_way;
            }
        });
    }

    fn changed(
        &self,
        place: Option<Place>,
        folders: Vec<FilePath>,
        select: Vec<FilePath>,
        cx: &mut Context<Self>,
    ) {
        if let Some(place) = place {
            cx.emit(FilePaneEvent::Changed {
                place,
                folders,
                select,
            });
        }
    }

    /// Asks before that. On a Host, there is no way back.
    pub(super) fn ask_to_delete(
        &mut self,
        entries: &[Entry],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(place) = self.place.clone().filter(|_| self.files(cx).is_some()) else {
            return;
        };
        let what = match entries {
            [] => return,
            [entry] if is_folder(entry) => format!("the folder “{}”", entry.name),
            [entry] => format!("“{}”", entry.name),
            entries => count(entries.len(), "item"),
        };
        let title = match place {
            Place::Device => format!("Move {what} to the trash of this computer?"),
            Place::Host(_) => {
                format!(
                    "Delete {what} from {}?",
                    place.name(&self.context.hosts, cx)
                )
            }
        };
        let folders = entries.iter().filter(|entry| is_folder(entry)).count();
        let folders = match (folders, entries.len()) {
            (0, _) => None,
            (1, 1) => Some("Everything in it goes as well.".to_owned()),
            (1, _) => Some("One of them is a folder. Everything in it goes as well.".to_owned()),
            (folders, all) => {
                let folders = if folders == all {
                    "All"
                } else {
                    &folders.to_string()
                };
                Some(format!(
                    "{folders} of them are folders. Everything in these goes as well."
                ))
            }
        };
        let forever = matches!(place, Place::Host(_)).then(|| "This cannot be undone.".to_owned());
        let description: Vec<_> = folders.into_iter().chain(forever).collect();
        let is_device = matches!(place, Place::Device);
        let question = Question {
            title: title.into(),
            description: description.join(" ").into(),
            is_production: self.is_production(cx),
            details: None,
            yes: move || {
                let button = Button::new("confirm-delete-files");
                match is_device {
                    true => button.primary().label("Move to trash"),
                    false => button.danger().label("Delete"),
                }
            },
        };
        let paths: Vec<_> = entries.iter().map(|entry| entry.path.clone()).collect();
        let pane = cx.entity();
        let on_yes = move |window: &mut Window, cx: &mut App| {
            let paths = paths.clone();
            pane.update(cx, |pane, cx| {
                pane.focus(window, cx);
                pane.delete(paths, cx);
            });
        };
        question::ask(question, on_yes, self.context.sessions.clone(), window, cx);
    }

    /// Links have no rights of their own.
    fn ask_for_rights(
        &mut self,
        mut entries: Vec<Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        entries.retain(|entry| entry.kind != EntryKind::Link);
        let title = match entries.as_slice() {
            [] => return,
            [entry] => format!("Permissions of “{}”", entry.name),
            entries => format!("Permissions of {}", count(entries.len(), "item")),
        };
        let is_production = self.is_production(cx);
        let paths: Vec<_> = entries.iter().map(|entry| entry.path.clone()).collect();
        let (place, folder) = (self.place.clone(), self.folder.clone());
        let pane = cx.entity();
        let on_change = move |change: ModeChange, window: &mut Window, cx: &mut App| {
            pane.update(cx, |pane, cx| {
                // Of what the user has seen.
                if pane.place == place && pane.folder == folder {
                    pane.change_rights(paths.clone(), change, cx);
                    pane.focus(window, cx);
                }
            });
        };
        let form =
            cx.new(|cx| PermissionsForm::new(&entries, is_production, on_change, window, cx));
        let sessions = self.context.sessions.clone();
        open_form(title, ("Apply", "Cancel"), form, sessions, window, cx);
    }

    fn change_rights(&mut self, paths: Vec<FilePath>, change: ModeChange, cx: &mut Context<Self>) {
        let folders = self.folder.iter().cloned().collect();
        let change_mode = move |files: Files, paths: Vec<_>| async move {
            files.change_mode(&paths, change).await
        };
        self.change(paths, folders, "changed", change_mode, cx);
    }

    /// Whether it shows a production Host.
    fn is_production(&self, cx: &App) -> bool {
        let place = self.place.as_ref();
        place.is_some_and(|place| place.is_production(&self.context.hosts, cx))
    }

    fn delete(&mut self, paths: Vec<FilePath>, cx: &mut Context<Self>) {
        let trash = cx.try_global::<TrashForTests>().map(|trash| trash.0);
        let folders = self.folder.iter().cloned().collect();
        let delete = move |files: Files, paths: Vec<_>| async move {
            match trash {
                Some(trash) => files.delete_with(&paths, trash).await,
                None => files.delete(&paths).await,
            }
        };
        self.change(paths, folders, "deleted", delete, cx);
    }

    /// Into another folder of the same place.
    pub(super) fn move_into(
        &mut self,
        paths: Vec<FilePath>,
        folder: FilePath,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.folder.as_ref() == Some(&folder) {
            // The user has let go of them where they were.
            return;
        }
        if let Some(obstacle) = obstacle(&paths, &folder, "moved") {
            return self.tell(obstacle, cx);
        }
        let folders = self.folder.iter().chain([&folder]).cloned().collect();
        let to_folder = move |files: Files, paths: Vec<_>| async move {
            files.move_into(&paths, &folder).await
        };
        self.change(paths, folders, "moved", to_folder, cx);
    }

    /// Changes the files in the background and mutes them meanwhile. `folders` show
    /// something else after that. `done` says what has happened to those without a problem.
    pub(super) fn change<Changed: Future<Output = Vec<Problem>> + Send + 'static>(
        &mut self,
        paths: Vec<FilePath>,
        folders: Vec<FilePath>,
        done: &'static str,
        change: impl FnOnce(Files, Vec<FilePath>) -> Changed,
        cx: &mut Context<Self>,
    ) {
        let Some(files) = self.files(cx) else {
            return self.tell("There is no connection to the host.".to_owned(), cx);
        };
        self.notice = None;
        self.mute(&paths, true, cx);
        let (place, hold) = (self.place.clone(), self.hold.clone());
        let changed = runtime::spawn(change(files, paths.clone()));
        cx.spawn(async move |pane, cx| {
            let problems = changed.await;
            drop(hold);
            // Fails when the window is gone.
            let _ = pane.update(cx, |pane, cx| {
                pane.mute(&paths, false, cx);
                pane.tell_problems(problems, done, cx);
                pane.changed(place, folders, Vec::new(), cx);
            });
        })
        .detach();
    }

    /// Draws them so that everybody sees that something happens to them.
    fn mute(&mut self, paths: &[FilePath], is_muted: bool, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            let muted = &mut table.delegate_mut().muted;
            match is_muted {
                true => muted.extend(paths.iter().cloned()),
                false => {
                    for path in paths {
                        muted.remove(path);
                    }
                }
            }
            cx.notify();
        });
    }

    pub(super) fn tell_problems(
        &mut self,
        problems: Vec<Problem>,
        done: &str,
        cx: &mut Context<Self>,
    ) {
        let text = match problems.as_slice() {
            [] => return,
            [Problem { path, error }] => {
                format!("“{}” was not {done}. {error}", path.name_text())
            }
            problems => format!("{} were not {done}.", count(problems.len(), "item")),
        };
        self.notice = Some(Notice {
            text,
            problems: if problems.len() == 1 {
                Vec::new()
            } else {
                problems
            },
            shows_problems: false,
        });
        cx.notify();
    }

    /// Tells the user something about this half.
    pub fn tell(&mut self, text: String, cx: &mut Context<Self>) {
        self.notice = Some(Notice {
            text,
            problems: Vec::new(),
            shows_problems: false,
        });
        cx.notify();
    }

    pub(super) fn notice(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let shown = self.notice.as_ref()?;
        let dismiss =
            Button::new("dismiss-files-notice").on_click(cx.listener(|pane, _, window, cx| {
                pane.notice = None;
                if !pane.is_naming(cx) {
                    pane.focus(window, cx);
                }
                cx.notify();
            }));
        let details = (!shown.problems.is_empty()).then(|| {
            details_button(shown.shows_problems).on_click(cx.listener(|pane, _, _, cx| {
                if let Some(notice) = &mut pane.notice {
                    notice.shows_problems = !notice.shows_problems;
                }
                cx.notify();
            }))
        });
        let notice = notice("files-notice", shown.text.clone(), dismiss).children(details);
        let list = shown.shows_problems.then(|| problem_list(&shown.problems));
        Some(div().child(notice).children(list).into_any_element())
    }
}

/// Shows and hides a [`problem_list`].
pub(crate) fn details_button(is_open: bool) -> Button {
    Button::new("problems").small().label(match is_open {
        true => "Hide details",
        false => "Show details",
    })
}

/// More would only slow the window down.
const SHOWN_PROBLEMS: usize = 100;

/// The names of the files that had a problem, and the reasons.
pub(crate) fn problem_list(problems: &[Problem]) -> impl IntoElement + use<> {
    let line = |index: usize, text: String| {
        let text = SharedString::from(text);
        div()
            .id(("problem", index))
            .test_support()
            .role(Role::ListItem)
            .aria_label(text.clone())
            .child(TruncatedText::new("text", text))
    };
    let shown = problems.iter().take(SHOWN_PROBLEMS).enumerate();
    let shown = shown.map(|(index, Problem { path, error })| {
        line(index, format!("{}: {error}", path.name_text()))
    });
    let others = problems.len().saturating_sub(SHOWN_PROBLEMS);
    let others = (others > 0).then(|| line(SHOWN_PROBLEMS, format!("And {others} more.")));
    div()
        .id("problem-list")
        .role(Role::List)
        .max_h(px(160.))
        .overflow_y_scroll()
        .px(tokens::SPACE_S)
        .py(tokens::SPACE_XS)
        .text_size(tokens::FONT_SIZE_S)
        .text_color(Hsla::from(tokens::TEXT_MUTED))
        .children(shown)
        .children(others)
}

/// What comes after the part of a file name that a user usually changes.
fn extension(name: &str) -> &str {
    match name.rfind('.') {
        None | Some(0) => "",
        Some(dot) => &name[dot..],
    }
}
