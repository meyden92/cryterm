mod changes;
mod drops;
mod opening;

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use cryterm_files::{Entry, FileError, FilePath, Files, FolderContents};
use cryterm_ui::{EmptyState, PathBar, PathBarEvent, tokens};
use cryterm_vault::HostId;
use gpui_kit::{
    AnyElement, App, Context, Entity, EventEmitter, Focusable, IntoElement, KeyBinding,
    KeyDownEvent, Render, Role, SharedString, Subscription, Task, TestSupportExt, Window, actions,
    assets::IconName,
    component::{
        Disableable, ElementExt, Sizable, Size,
        button::{Button, ButtonVariants},
        menu::{DropdownMenu, PopupMenuItem},
        table::{DataTable, TableEvent, TableState},
    },
    div,
    prelude::*,
};

pub use changes::TrashForTests;
use changes::{CopyToOtherSide, Delete, Notice, Rename};
pub(crate) use changes::{Named, Naming, details_button, problem_list};

use crate::{
    AreaContext, FilesState, Hold,
    file_drag::drop_target,
    file_list::{Contents, FileList},
    file_place::{Place, PlaceChosen, PlaceMenu},
    file_texts::count,
    first_click::first_click,
    host_files::ClosedAll,
    hosts_area::production_mark,
    runtime,
    session_pane::show_host_keys,
};

actions!(file_pane, [OpenEntry, GoUp, SwitchPane]);

/// Lies around the table, so that these keys come before those of the window.
const KEY_CONTEXT: &str = "FileList";

/// Binds the keys that work in the list of a File Pane.
pub(crate) fn init(cx: &mut App) {
    let context = Some("FileList > DataTable");
    cx.bind_keys([
        KeyBinding::new("enter", OpenEntry, context),
        KeyBinding::new("backspace", GoUp, context),
        KeyBinding::new("tab", SwitchPane, context),
        KeyBinding::new("f2", Rename, context),
        KeyBinding::new("f5", CopyToOtherSide, context),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-backspace", Delete, context),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("delete", Delete, context),
    ]);
}

/// Something faster would only flicker.
const LOADING_DELAY: Duration = Duration::from_millis(300);

/// After this time, a letter begins a new name.
const TYPING_PAUSE: Duration = Duration::from_secs(1);

/// What both halves have in common.
#[derive(Default)]
pub(crate) struct Browsing {
    shows_hidden: bool,
    /// Where the user was last, as long as the app runs. `None` stands for this device.
    last_folders: HashMap<Option<HostId>, FilePath>,
}

/// Which half of the Area it is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Half {
    Left,
    Right,
}

pub(crate) enum FilePaneEvent {
    /// The keyboard should go to the other half.
    SwitchPane,
    /// These files should be copied to where the other half is.
    CopyToOtherSide(Vec<FilePath>),
    /// Something in these folders has changed. The half with this event then selects
    /// some of it.
    Changed {
        place: Place,
        folders: Vec<FilePath>,
        select: Vec<FilePath>,
    },
}

/// How far the shown folder is.
enum Listing {
    /// Also while there is no connection.
    Loading {
        is_slow: bool,
    },
    /// Counts names that are none.
    Shown {
        skipped: usize,
    },
    Failed(FileError),
}

/// Shows one folder of this device or of a Host.
pub(crate) struct FilePane {
    half: Half,
    context: AreaContext,
    browsing: Entity<Browsing>,
    /// `None` until the user has chosen one.
    place: Option<Place>,
    /// `None` until the Host has told where to begin.
    folder: Option<FilePath>,
    /// Keeps the connection to the Host.
    hold: Option<Hold>,
    /// Whether the files could be reached when that last changed.
    is_reachable: bool,
    /// The channel was broken, and this pane has asked for a new one.
    has_renewed: bool,
    listing: Listing,
    /// Another folder replaces it, so an answer that is too late reaches nobody.
    listing_task: Task<()>,
    /// Finds out whether a typed folder is there.
    typed_task: Task<()>,
    /// What to select once the folder is shown.
    select_next: Vec<FilePath>,
    /// The beginning of a name, and when its last letter came.
    typed_name: Option<(String, Instant)>,
    notice: Option<Notice>,
    table: Entity<TableState<FileList>>,
    path_bar: Entity<PathBar>,
    menu: Entity<PlaceMenu>,
    _subscriptions: [Subscription; 6],
}

impl EventEmitter<FilePaneEvent> for FilePane {}

impl FilePane {
    pub fn new(
        half: Half,
        context: AreaContext,
        browsing: Entity<Browsing>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let pane = cx.weak_entity();
        let list = FileList::new(half, pane.clone(), browsing.read(cx).shows_hidden);
        let table = cx.new(|cx| {
            TableState::new(list, window, cx)
                .multiple(true)
                .loop_selection(false)
                .col_movable(false)
                .col_resizable(false)
                .col_selectable(false)
        });
        let path_bar = cx.new(|cx| {
            let mut bar = PathBar::new(window, cx);
            bar.decorate_parts(move |index, part, _| {
                drop_target(part, &pane, move |pane| {
                    pane.folder.as_ref()?.parts().into_iter().nth(index)
                })
            });
            bar
        });
        let menu = cx.new(|cx| PlaceMenu::new(context.clone(), window, cx));
        let subscriptions = [
            cx.observe(&browsing, |pane, browsing, cx| {
                let shows_hidden = browsing.read(cx).shows_hidden;
                pane.table.update(cx, |table, cx| {
                    table.delegate_mut().show_hidden(shows_hidden);
                    table.refresh(cx);
                });
                cx.notify();
            }),
            cx.observe_in(&context.files, window, |pane, _, window, cx| {
                pane.follow_connection(window, cx);
            }),
            cx.subscribe_in(
                &context.files,
                window,
                |pane, _, _: &ClosedAll, window, cx| {
                    pane.start_again(window, cx);
                },
            ),
            cx.subscribe_in(&table, window, |pane, _, event, window, cx| {
                if let TableEvent::DoubleClickedRow(row) = event {
                    pane.open_row(*row, window, cx);
                }
            }),
            cx.subscribe_in(&path_bar, window, |pane, _, event, window, cx| {
                pane.follow_path_bar(event, window, cx);
            }),
            cx.subscribe_in(&menu, window, |pane, _, PlaceChosen(place), window, cx| {
                pane.show(place.clone(), None, window, cx);
                pane.focus(window, cx);
            }),
        ];
        Self {
            half,
            context,
            browsing,
            place: None,
            folder: None,
            hold: None,
            is_reachable: false,
            has_renewed: false,
            listing: Listing::Loading { is_slow: false },
            listing_task: Task::ready(()),
            typed_task: Task::ready(()),
            select_next: Vec::new(),
            typed_name: None,
            notice: None,
            table,
            path_bar,
            menu,
            _subscriptions: subscriptions,
        }
    }

    /// What it shows as long as the user has chosen nothing. Call it when the user is about
    /// to see it, so that the files are not older than that.
    pub fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.half == Half::Left && self.place.is_none() {
            self.show(Place::Device, None, window, cx);
        }
    }

    /// Forgets the Hosts, which belong to a Vault that is gone.
    fn start_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.browsing.update(cx, |browsing, _| {
            browsing.last_folders.retain(|host, _| host.is_none());
        });
        if self.host().is_none() {
            return;
        }
        self.place = None;
        self.hold = None;
        self.folder = None;
        self.is_reachable = false;
        self.listing_task = Task::ready(());
        self.typed_task = Task::ready(());
        self.menu.update(cx, |menu, cx| menu.show(None, window, cx));
        self.clear(cx);
    }

    pub fn place(&self) -> Option<&Place> {
        self.place.as_ref()
    }

    pub fn shows(&self, place: &Place, folder: &FilePath) -> bool {
        self.place.as_ref() == Some(place) && self.folder.as_ref() == Some(folder)
    }

    pub fn folder(&self) -> Option<&FilePath> {
        self.folder.as_ref()
    }

    /// The Host whose files it shows.
    pub fn host(&self) -> Option<HostId> {
        self.place.as_ref()?.host()
    }

    /// The files of the place, or `None` without a connection.
    pub fn files(&self, cx: &App) -> Option<Files> {
        match self.place.as_ref()? {
            Place::Device => Some(Files::Device),
            Place::Host(host) => self.context.files.read(cx).files(host.id),
        }
    }

    /// In the order of the list.
    pub fn selected(&self, cx: &App) -> Vec<Entry> {
        let table = self.table.read(cx);
        let rows = table.selected_rows(cx).into_iter();
        let entries = rows.filter_map(|row| table.delegate().entry(row));
        entries.cloned().collect()
    }

    /// Without a folder, shows the last one of this place, or else the home folder.
    /// Connects to a Host.
    pub fn show(
        &mut self,
        place: Place,
        folder: Option<FilePath>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_new = self.place.as_ref() != Some(&place);
        if is_new {
            // The new one before the old one goes.
            let hold = place.host().map(|host| {
                let files = self.context.files.clone();
                files.update(cx, |files, _| files.hold(host))
            });
            self.hold = hold;
            self.folder = None;
            self.has_renewed = false;
            self.place = Some(place.clone());
            self.is_reachable = self.files(cx).is_some();
        }
        self.menu
            .update(cx, |menu, cx| menu.show(Some(place), window, cx));
        let folder = folder.or_else(|| match is_new {
            true => self.first_folder(cx),
            false => self.folder.clone(),
        });
        match folder {
            Some(folder) if self.folder.as_ref() != Some(&folder) => {
                self.go_to(folder, window, cx);
            }
            _ if is_new => self.wait_for_folder(cx),
            _ => {}
        }
        self.connect(window, cx);
    }

    /// Where the user was last in this place, or else the home folder.
    fn first_folder(&self, cx: &App) -> Option<FilePath> {
        let host = self.host();
        let last = self.browsing.read(cx).last_folders.get(&host).cloned();
        last.or_else(|| self.home(cx))
    }

    fn home(&self, cx: &App) -> Option<FilePath> {
        match self.place.as_ref()? {
            Place::Device => {
                Some(FilePath::home().unwrap_or_else(|| FilePath::Device(ROOT.into())))
            }
            Place::Host(host) => {
                let home = self.context.files.read(cx).home(host.id)?;
                Some(FilePath::Host(home.clone()))
            }
        }
    }

    /// Until the Host has told where its home folder is.
    fn wait_for_folder(&mut self, cx: &mut Context<Self>) {
        self.listing = Listing::Loading { is_slow: false };
        // What is still on its way is about the old place.
        self.listing_task = Task::ready(());
        self.typed_task = Task::ready(());
        self.path_bar
            .update(cx, |bar, cx| bar.set_path("", Vec::new(), cx));
        self.clear(cx);
    }

    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Place::Host(host)) = &self.place {
            let host = host.clone();
            self.context
                .files
                .update(cx, |files, cx| files.connect(&host, window, cx));
        }
    }

    /// Lists the folder as soon as the Host is connected, and also when it is again.
    fn follow_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.host() else {
            return;
        };
        let was_reachable = self.is_reachable;
        self.is_reachable = self.files(cx).is_some();
        if self.is_reachable && !was_reachable {
            match (self.folder.is_some(), self.first_folder(cx)) {
                (true, _) => self.list(window, cx),
                (false, Some(folder)) => self.go_to(folder, window, cx),
                (false, None) => {}
            }
        } else if self.context.files.read(cx).state(host) != FilesState::Connected {
            self.listing = Listing::Loading { is_slow: false };
            self.listing_task = Task::ready(());
            self.has_renewed = false;
            self.clear(cx);
        } else if let Some(error) = self.context.files.read(cx).channel_error(host) {
            self.listing = Listing::Failed(error.into());
            self.clear(cx);
        }
        self.redraw(cx);
    }

    /// Shows a folder of the same place.
    fn go_to(&mut self, folder: FilePath, window: &mut Window, cx: &mut Context<Self>) {
        // Going up leads back to the folder one comes from.
        let came_from = self.folder.take().and_then(|from| {
            let mut parts = from.parts().into_iter();
            parts.find(|part| part.parent().as_ref() == Some(&folder))
        });
        self.select_next = came_from.into_iter().collect();
        self.listing_task = Task::ready(());
        self.set_folder(folder, cx);
        self.listing = Listing::Loading { is_slow: false };
        self.clear(cx);
        self.list(window, cx);
    }

    fn set_folder(&mut self, folder: FilePath, cx: &mut Context<Self>) {
        let host = self.host();
        self.browsing.update(cx, |browsing, _| {
            browsing.last_folders.insert(host, folder.clone());
        });
        let parts = folder.parts();
        let names = parts.iter().map(|part| match part.name_text() {
            name if name.is_empty() => DRIVES.into(),
            name => name.into(),
        });
        self.path_bar.update(cx, |bar, cx| {
            bar.set_path(folder.text(), names.collect(), cx);
        });
        self.typed_task = Task::ready(());
        self.typed_name = None;
        self.folder = Some(folder);
    }

    /// Takes all rows away.
    fn clear(&mut self, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            table.delegate_mut().clear();
            table.clear_selection(cx);
            table.scroll_to_row(0, cx);
            table.refresh(cx);
        });
        cx.notify();
    }

    /// The table draws what stands in place of its rows, and does not notice a change
    /// of that.
    fn redraw(&self, cx: &mut Context<Self>) {
        self.table.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    /// Asks again for the same folder. What is selected stays selected.
    pub fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.has_renewed = false;
        let has_no_channel = |host| self.context.files.read(cx).channel_error(host).is_some();
        let is_lost = matches!(self.listing, Listing::Failed(FileError::ConnectionLost));
        match self.host().filter(|host| is_lost || has_no_channel(*host)) {
            Some(host) => {
                self.listing = Listing::Loading { is_slow: true };
                self.renew(host, cx);
                self.redraw(cx);
            }
            None => self.list(window, cx),
        }
    }

    /// Selects these files as soon as the folder is read again.
    pub fn select_next(&mut self, paths: Vec<FilePath>) {
        self.select_next = paths;
    }

    fn list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(files), Some(folder)) = (self.files(cx), self.folder.clone()) else {
            return;
        };
        if let Listing::Failed(_) = self.listing {
            self.listing = Listing::Loading { is_slow: false };
            self.redraw(cx);
        }
        let contents = self.read(files, folder, cx);
        self.listing_task = cx.spawn_in(window, async move |pane, cx| {
            let slow = cx.spawn({
                let pane = pane.clone();
                async move |cx| {
                    cx.background_executor().timer(LOADING_DELAY).await;
                    // Fails when the window is gone.
                    let _ = pane.update(cx, |pane, cx| {
                        if let Listing::Loading { is_slow } = &mut pane.listing {
                            *is_slow = true;
                            pane.redraw(cx);
                        }
                    });
                }
            });
            let contents = contents.await;
            drop(slow);
            // The same.
            let _ = pane.update_in(cx, |pane, window, cx| match contents {
                Ok(contents) => pane.show_contents(contents, cx),
                Err(error) => pane.show_error(error, window, cx),
            });
        });
    }

    /// Reads and sorts without keeping the window waiting.
    fn read(
        &self,
        files: Files,
        folder: FilePath,
        cx: &mut Context<Self>,
    ) -> Task<Result<(Contents, usize), FileError>> {
        let list = self.table.read(cx).delegate();
        let (ids, sort) = (list.ids(), list.sort);
        cx.background_spawn(async move {
            let listed = runtime::spawn(async move { files.list(&folder).await });
            let FolderContents { entries, skipped } = listed.await?;
            Ok((Contents::new(entries, ids, sort), skipped))
        })
    }

    fn show_contents(&mut self, (contents, skipped): (Contents, usize), cx: &mut Context<Self>) {
        self.listing = Listing::Shown { skipped };
        self.has_renewed = false;
        let selected = std::mem::take(&mut self.select_next);
        self.table.update(cx, |table, cx| {
            table.delegate_mut().set_contents(contents);
            table.refresh(cx);
            let rows = selected.iter();
            let rows = rows.filter_map(|path| table.delegate().row_of(path));
            let rows: Vec<_> = rows.collect();
            if let Some(first) = rows.first().copied() {
                table.set_selected_rows(rows, cx);
                if !table.visible_range().rows().contains(&first) {
                    table.scroll_to_row(first, cx);
                }
            }
        });
        cx.notify();
    }

    fn show_error(&mut self, error: FileError, _: &mut Window, cx: &mut Context<Self>) {
        // Either the whole connection is over, which it tells itself, or only the channel.
        if let (FileError::ConnectionLost, Some(host), false) =
            (&error, self.host(), self.has_renewed)
        {
            return self.renew(host, cx);
        }
        self.listing = Listing::Failed(error);
        self.clear(cx);
        self.redraw(cx);
    }

    /// Opens a new channel to the Host. The folder follows as soon as it is there.
    fn renew(&mut self, host: HostId, cx: &mut Context<Self>) {
        self.has_renewed = true;
        self.is_reachable = false;
        self.context
            .files
            .update(cx, |files, cx| files.renew(host, cx));
    }

    fn follow_path_bar(
        &mut self,
        event: &PathBarEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            PathBarEvent::Chosen(index) => {
                let parts = self.folder.as_ref().map(FilePath::parts);
                if let Some(part) = parts.and_then(|parts| parts.into_iter().nth(*index)) {
                    self.go_to(part, window, cx);
                }
                self.focus(window, cx);
            }
            PathBarEvent::Typed(text) => self.look_for(text, window, cx),
            PathBarEvent::Cancelled => {
                self.typed_task = Task::ready(());
                self.focus(window, cx);
            }
        }
    }

    /// Goes to the typed folder if there is one.
    fn look_for(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let bar = self.path_bar.clone();
        let (Some(files), Some(home)) = (self.files(cx), self.home(cx)) else {
            let problem = "There is no connection to the host.";
            return bar.update(cx, |bar, cx| bar.set_problem(problem, cx));
        };
        let Some(folder) = FilePath::parse(text, &home) else {
            let problem = "Type the whole path, or one that begins with “~”.";
            return bar.update(cx, |bar, cx| bar.set_problem(problem, cx));
        };
        let found = runtime::spawn({
            let folder = folder.clone();
            async move { files.list(&folder).await.map(|_| ()) }
        });
        self.typed_task = cx.spawn_in(window, async move |pane, cx| {
            let found = found.await;
            // Fails when the window is gone.
            let _ = pane.update_in(cx, |pane, window, cx| match found {
                Ok(()) => {
                    // The user may have gone on to something else.
                    let is_typing = bar.read(cx).is_typing(window, cx);
                    pane.go_to(folder, window, cx);
                    if is_typing {
                        pane.focus(window, cx);
                    }
                }
                Err(error) => bar.update(cx, |bar, cx| bar.set_problem(error.to_string(), cx)),
            });
        });
    }

    fn open_row(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(entry) = self.table.read(cx).delegate().entry(row).cloned() {
            self.open(&entry, window, cx);
        }
    }

    /// Gives the keyboard to the list, or to the menu while there is none.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        match self.place {
            Some(_) => self.table.focus_handle(cx).focus(window, cx),
            None => window.focus_next(cx),
        }
    }

    /// Jumps to a name that begins with what the user types.
    fn handle_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_naming(cx) {
            return;
        }
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        let typed = keystroke.key_char.as_ref();
        let typed = typed.filter(|text| !text.chars().any(char::is_control));
        let Some(typed) = typed.filter(|_| !modifiers.control && !modifiers.platform) else {
            return;
        };
        let now = Instant::now();
        let name = self.typed_name.take();
        let name = name.filter(|(_, last)| now - *last < TYPING_PAUSE);
        let name = name.map_or_else(String::new, |(name, _)| name) + typed;
        let table = self.table.read(cx);
        let (list, current) = (table.delegate(), table.selected_row());
        let next = current.map_or(0, |row| row + 1);
        let is_first = name == *typed;
        // The same letter again leads to the next one.
        let is_repeated = name.replace(typed.as_str(), "").is_empty();
        let row = match is_first {
            true => list.row_with(&name, next),
            false => list
                .row_with(&name, current.unwrap_or(0))
                .or_else(|| is_repeated.then(|| list.row_with(typed, next)).flatten()),
        };
        self.typed_name = Some((name, now));
        if let Some(row) = row {
            self.table.update(cx, |table, cx| {
                table.set_selected_row(row, cx);
                if !table.visible_range().rows().contains(&row) {
                    table.scroll_to_row(row, cx);
                }
            });
        }
        cx.stop_propagation();
    }
}

#[cfg(windows)]
const ROOT: &str = "";
#[cfg(not(windows))]
const ROOT: &str = "/";

/// The topmost folder on Windows, which has no name.
const DRIVES: &str = "Drives";

/// What stands in place of the files.
impl FilePane {
    /// While the table has no rows. `hidden` files are there, but not shown.
    pub fn emptiness(&self, hidden: usize, cx: &mut Context<Self>) -> AnyElement {
        if let Some(state) = self.missing_connection(cx) {
            return state;
        }
        match &self.listing {
            Listing::Loading { is_slow: false } => div().into_any_element(),
            Listing::Loading { is_slow: true } => {
                EmptyState::new("loading-files", "Loading…", "").into_any_element()
            }
            Listing::Shown { .. } => {
                let hint = match hidden {
                    0 => String::new(),
                    1 => "One file is hidden.".to_owned(),
                    hidden => format!("{hidden} files are hidden."),
                };
                EmptyState::new("empty-folder", "This folder is empty", hint).into_any_element()
            }
            Listing::Failed(error) => {
                EmptyState::new("no-files", "This folder cannot be shown", error.to_string())
                    .action(self.button("try-again", "Try again", cx, Self::reload))
                    .into_any_element()
            }
        }
    }

    fn missing_connection(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(Place::Host(host)) = &self.place else {
            return None;
        };
        let state = match self.context.files.read(cx).state(host.id) {
            FilesState::Connected => return None,
            FilesState::Connecting => EmptyState::new("files-connecting", "Connecting…", ""),
            FilesState::AwaitingAnswer => EmptyState::new(
                "files-waiting",
                "Waiting for your answer",
                "",
            )
            .action(self.button("answer", "Answer", cx, |pane, window, cx| {
                pane.context
                    .files
                    .update(cx, |files, cx| files.review_questions(window, cx));
            })),
            FilesState::Closed => EmptyState::new("files-closed", "Not connected", "")
                .action(self.button("connect-files", "Connect", cx, Self::connect)),
            FilesState::Ended { reason, host_keys } => {
                let hosts = self.context.hosts.read(cx);
                // Nobody can connect to one in the Trash.
                let is_there = hosts.get(host.id, cx).is_some() || !hosts.is_known(host.id, cx);
                let again = is_there
                    .then(|| self.button("connect-files", "Connect again", cx, Self::connect));
                let actions = div()
                    .flex()
                    .gap(tokens::SPACE_S)
                    .children(again)
                    .children(host_keys.map(show_host_keys));
                EmptyState::new("files-ended", "Not connected", reason).action(actions)
            }
        };
        Some(state.into_any_element())
    }

    /// It is about to go, so the list gets the keyboard.
    fn button(
        &self,
        id: &'static str,
        label: &'static str,
        cx: &Context<Self>,
        on_click: fn(&mut Self, &mut Window, &mut Context<Self>),
    ) -> Button {
        let pane = cx.entity();
        Button::new(id)
            .label(label)
            .on_click(first_click(move |window, cx| {
                pane.update(cx, |pane, cx| {
                    pane.focus(window, cx);
                    on_click(pane, window, cx);
                });
            }))
    }
}

impl FilePane {
    fn head(&self, place: &Place, cx: &Context<Self>) -> impl IntoElement + use<> {
        let hosts = self.context.hosts.read(cx);
        let production = place
            .host()
            .and_then(|host| production_mark(host, hosts, cx));
        let shows_hidden = self.browsing.read(cx).shows_hidden;
        let browsing = self.browsing.clone();
        let pane = cx.entity();
        let is_reachable = self.files(cx).is_some();
        let create = move |label: &'static str, named: Named| {
            let pane = pane.clone();
            PopupMenuItem::new(label)
                .disabled(!is_reachable)
                .on_click(move |_, window, cx| {
                    let named = named.clone();
                    pane.update(cx, |pane, cx| pane.start_naming(named, window, cx));
                })
        };
        let first = div()
            .flex()
            .items_center()
            .gap(tokens::SPACE_S)
            .child(div().flex_1().min_w_0().child(self.menu.clone()))
            .children(production)
            .child(
                Button::new("reload")
                    .ghost()
                    .small()
                    .icon(IconName::RefreshCw)
                    .accessibility_label("Reload")
                    .tooltip("Reload")
                    .disabled(!is_reachable)
                    .on_click(cx.listener(|pane, _, window, cx| pane.reload(window, cx))),
            )
            .child(
                Button::new("files-menu")
                    .ghost()
                    .small()
                    .icon(IconName::Ellipsis)
                    .accessibility_label("More")
                    .dropdown_menu(move |menu, _, _| {
                        let browsing = browsing.clone();
                        menu.item(create("New folder", Named::NewFolder))
                            .item(create("New file", Named::NewFile))
                            .separator()
                            .item(
                                PopupMenuItem::new("Show hidden files")
                                    .checked(shows_hidden)
                                    .on_click(move |_, _, cx| {
                                        browsing.update(cx, |browsing, cx| {
                                            browsing.shows_hidden = !browsing.shows_hidden;
                                            cx.notify();
                                        });
                                    }),
                            )
                    }),
            );
        div()
            .p(tokens::SPACE_S)
            .flex()
            .flex_col()
            .gap(tokens::SPACE_XS)
            .child(first)
            .child(self.path_bar.clone())
    }

    fn list_of_files(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let folder = self.folder.as_ref().map(FilePath::name_text);
        let label = folder.map_or("Files".to_owned(), |name| format!("Files in {name}"));
        let table = self.table.clone();
        let hide_columns = move |bounds: gpui_kit::Bounds<_>, window: &mut Window, cx: &mut App| {
            let table = table.clone();
            // Not while drawing.
            window.defer(cx, move |_, cx| {
                table.update(cx, |table, cx| {
                    if table.delegate_mut().set_width(bounds.size.width) {
                        table.refresh(cx);
                    }
                });
            });
        };
        let list = div()
            .id("files-of-folder")
            .flex_1()
            .min_h_0()
            .key_context(KEY_CONTEXT);
        let pane = cx.entity().downgrade();
        drop_target(list, &pane, |pane| pane.folder.clone())
            .on_action(cx.listener(|pane, _: &OpenEntry, window, cx| {
                if let Some(row) = pane.table.read(cx).selected_row() {
                    pane.open_row(row, window, cx);
                }
            }))
            .on_action(cx.listener(|pane, _: &GoUp, window, cx| {
                if let Some(parent) = pane.folder.as_ref().and_then(FilePath::parent) {
                    pane.go_to(parent, window, cx);
                }
            }))
            .on_action(cx.listener(|_, _: &SwitchPane, _, cx| cx.emit(FilePaneEvent::SwitchPane)))
            .on_action(cx.listener(|pane, _: &CopyToOtherSide, _, cx| {
                pane.copy_to_other_side(&pane.selected(cx), cx);
            }))
            .on_action(cx.listener(|pane, _: &Rename, window, cx| {
                let table = pane.table.read(cx);
                let row = table.selected_row();
                let entry = row.and_then(|row| table.delegate().entry(row));
                if let Some(path) = entry.map(|entry| entry.path.clone()) {
                    pane.start_naming(Named::Existing(path), window, cx);
                }
            }))
            .on_action(cx.listener(|pane, _: &Delete, window, cx| {
                pane.ask_to_delete(&pane.selected(cx), window, cx);
            }))
            .on_key_down(cx.listener(Self::handle_key))
            .test_support()
            .on_prepaint(hide_columns)
            .child(
                DataTable::new(&self.table)
                    .with_size(Size::Size(tokens::LIST_ROW_HEIGHT))
                    .bordered(false)
                    .accessibility_label(label),
            )
    }

    fn skipped_notice(&self) -> Option<impl IntoElement + use<>> {
        let Listing::Shown {
            skipped: skipped @ 1..,
        } = self.listing
        else {
            return None;
        };
        let verb = if skipped == 1 { "is" } else { "are" };
        let text = format!(
            "{} from the host {verb} left out, because no file can be called that.",
            count(skipped, "name")
        );
        let text = SharedString::from(text);
        let notice = div()
            .id("skipped-names")
            .test_support()
            .role(Role::Status)
            .aria_label(text.clone())
            .p(tokens::SPACE_S)
            .text_size(tokens::FONT_SIZE_S)
            .text_color(tokens::TEXT_MUTED)
            .child(text);
        Some(notice)
    }
}

impl Render for FilePane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (id, label) = match self.half {
            Half::Left => ("left-pane", "Left half"),
            Half::Right => ("right-pane", "Right half"),
        };
        let pane = div()
            .id(id)
            .test_support()
            .role(Role::Group)
            .aria_label(label)
            .size_full()
            .flex()
            .flex_col();
        let Some(place) = &self.place else {
            let menu = div().w(tokens::SIDE_PANEL_WIDTH).child(self.menu.clone());
            return pane.child(
                EmptyState::new("no-place", "Choose a host", "Its files appear here.").action(menu),
            );
        };
        pane.child(self.head(place, cx))
            .children(self.notice(cx))
            .child(self.list_of_files(cx))
            .children(self.skipped_notice())
    }
}
