use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use cryterm_ssh::{ConfiguredHost, HostKey, Note, SshConfigError};
use cryterm_ui::{
    EmptyState, ListColumn, ListHeader, ListRow, SectionHeading, TruncatedText, tokens,
};
use cryterm_vault::{Contents, Host, HostId, HostLogin, Login, VaultError};
use gpui_kit::{
    AnyElement, App, AsyncWindowContext, Context, Div, Entity, EventEmitter, FocusHandle, Global,
    IntoElement, KeyDownEvent, PathPromptOptions, Pixels, Render, Role, ScrollStrategy,
    Subscription, Task, TestSupportExt, UniformListScrollHandle, WeakEntity, Window,
    assets::IconName,
    component::{
        Disableable, Icon,
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement,
    },
    div,
    prelude::*,
    px, uniform_list,
};

use crate::{
    AreaContext, Sessions,
    hosts::{address_with_port, blank_host},
    import_change::{ImportChange, ImportedHost, ImportedKey, LeftOut},
    import_source::{FoundHost, ImportSource, KeyFile, read_source},
    import_ways::{Offered, Way, find_ways},
    key_import::KeyText,
    known_hosts::{KnownPlace, compare_known_keys},
    passphrase_form::open_key,
    vault_form::{NO_FILE_DIALOG, named_problem, progress},
};

const COLUMNS: [ListColumn; 5] = [
    ListColumn {
        title: "Name",
        share: 5.,
    },
    ListColumn {
        title: "Target",
        share: 6.,
    },
    ListColumn {
        title: "Key file",
        share: 5.,
    },
    ListColumn {
        title: "Host key",
        share: 2.,
    },
    ListColumn {
        title: "Notes",
        share: 6.,
    },
];

const STOPPED: &str = "The import has stopped. Nothing has been imported.";
pub(crate) const NOT_SAVED: &str = "The vault could not be written. Nothing has been imported.";

const GROUP_WIDTH: Pixels = px(240.);

pub(crate) const PROBLEM_HEIGHT: Pixels = px(20.);
/// The others can be scrolled to.
const SHOWN_PROBLEMS: usize = 4;

/// The SSH config that an import reads unless the user chooses another one.
/// Without it, the user always has to choose.
pub struct SuggestedSshConfig(pub PathBuf);

impl Global for SuggestedSshConfig {}

/// The user is done with an import, or does not want it any more.
pub(crate) struct ImportClosed;

/// Shows what an SSH config offers and takes over what the user chooses. Until
/// then nothing changes in the Vault. Dropping it ends the import, unless the Vault
/// has accepted it already.
pub(crate) struct HostImport {
    context: AreaContext,
    /// The config that is read or shown.
    path: Option<PathBuf>,
    step: Step,
    /// While the system shows its dialog for the file.
    choosing: Option<Task<()>>,
    /// Why the last thing that the user wanted has not happened.
    failure: Option<&'static str>,
    group: Entity<InputState>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    _subscriptions: [Subscription; 2],
}

enum Step {
    /// There is no file yet, or it cannot be read.
    NoFile(Option<SshConfigError>),
    Reading(#[expect(dead_code, reason = "ends the step with it")] Task<()>),
    Preview(Preview),
    Done(Summary),
}

struct Preview {
    rows: Vec<Row>,
    problems: Vec<String>,
    /// The row that had the keyboard last.
    current: usize,
    run: Option<Run>,
}

struct Row {
    found: FoundHost,
    /// For the Host in the Vault, if it is imported.
    id: HostId,
    /// The Host in the Vault with the same address, port and user.
    present: Option<HostId>,
    way: Way,
    /// What the Vault keeps from being taken over of its host keys.
    left_out: Vec<String>,
    /// By the user, or as a suggestion. See [`Row::is_taken`].
    is_chosen: bool,
    focus: FocusHandle,
}

/// Taking over what was chosen. Dropping it ends the reading of the keys, but not
/// what the Vault has accepted.
struct Run {
    /// Set once all keys are there. The job that writes the Vault takes it out, and
    /// so does [`HostImport::stop`].
    change: Arc<Mutex<Option<ImportChange>>>,
    is_saving: bool,
    _task: Task<()>,
}

/// What has come of an import.
struct Summary {
    imported: usize,
    /// The name of each Host, and why it has no key.
    without_key: Vec<(String, String)>,
    /// The name of each Host, and what is not taken over of it.
    notes: Vec<(String, Vec<String>)>,
    skipped: Vec<String>,
}

/// Every key file that the chosen Hosts name, once.
type KeyFiles = Vec<(PathBuf, PathBuf)>;

/// What has come of a key file: the key, or why there is none.
type ReadKey = Result<ImportedKey, String>;

impl HostImport {
    pub fn new(context: AreaContext, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let group = cx.new(|cx| InputState::new(window, cx).placeholder("No group"));
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut import = Self {
            _subscriptions: [
                cx.subscribe_in(&group, window, |import: &mut Self, _, event, window, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        import.start(window, cx);
                    }
                }),
                // The window shows a new Recovery Code in place of the app and closes
                // the dialog for a passphrase.
                cx.observe(&context.vault, |import, vault, cx| {
                    if !vault.read(cx).is_usable() {
                        import.stop(cx);
                    }
                    import.compare_with_vault(cx);
                }),
            ],
            context,
            path: None,
            step: Step::NoFile(None),
            choosing: None,
            failure: None,
            group,
            focus,
            scroll: UniformListScrollHandle::new(),
        };
        let suggested = cx.try_global::<SuggestedSshConfig>();
        if let Some(path) = suggested.map(|suggested| suggested.0.clone()) {
            import.read(path, window, cx);
        }
        import
    }

    /// Whether the user has done something that would be lost.
    pub fn has_changes(&self, cx: &App) -> bool {
        let Step::Preview(preview) = &self.step else {
            return false;
        };
        preview.run.is_some()
            || !self.group.read(cx).value().trim().is_empty()
            || preview
                .rows
                .iter()
                .any(|row| row.is_chosen != row.is_suggested())
    }

    /// Whether only the summary is left.
    pub fn is_done(&self) -> bool {
        matches!(self.step, Step::Done(_))
    }

    /// Whether it is too late to stop it.
    pub fn is_accepted(&self) -> bool {
        let is_taken = |run: &Run| run.is_saving && run.change.lock().unwrap().is_none();
        self.is_done() || self.run().is_some_and(is_taken)
    }

    /// Until it is known what has come of it, the import has to stay.
    pub fn is_saving(&self) -> bool {
        self.run().is_some_and(|run| run.is_saving)
    }

    fn run(&self) -> Option<&Run> {
        match &self.step {
            Step::Preview(preview) => preview.run.as_ref(),
            _ => None,
        }
    }

    fn read(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let source = cx.background_spawn({
            let path = path.clone();
            async move { read_source(&path) }
        });
        self.path = Some(path);
        self.failure = None;
        let reading = cx.spawn_in(window, async move |import, cx| {
            let source = source.await;
            // Fails when the window is gone.
            let _ = import.update_in(cx, |import, window, cx| import.show(source, window, cx));
        });
        self.go_to(Step::Reading(reading), window, cx);
    }

    fn show(
        &mut self,
        source: Result<ImportSource, SshConfigError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let source = match source {
            Ok(source) => source,
            Err(error) => return self.go_to(Step::NoFile(Some(error)), window, cx),
        };
        let rows = source.hosts.into_iter().map(|found| {
            let mut row = Row {
                found,
                id: HostId::random(),
                present: None,
                way: Way::default(),
                left_out: Vec::new(),
                is_chosen: false,
                focus: cx.focus_handle(),
            };
            row.is_chosen = row.is_suggested();
            row
        });
        let preview = Preview {
            rows: rows.collect(),
            problems: source.problems,
            current: 0,
            run: None,
        };
        self.scroll = UniformListScrollHandle::new();
        self.go_to(Step::Preview(preview), window, cx);
        self.compare_with_vault(cx);
    }

    /// Marks what is in the Vault. A Host for which that has changed is chosen as if
    /// the preview were new. While it runs, everything stays as it was chosen.
    fn compare_with_vault(&mut self, cx: &mut Context<Self>) {
        let Step::Preview(preview) = &mut self.step else {
            return;
        };
        let Some(contents) = self.context.vault.read(cx).contents() else {
            return;
        };
        if preview.run.is_some() {
            return;
        }
        let hosts = self.context.hosts.read(cx);
        let mut present = HashMap::new();
        for host in hosts.list(cx) {
            let target = target(&host.address, host.port, &hosts.user(host, cx));
            present.entry(target).or_insert(host.id);
        }
        for row in &mut preview.rows {
            row.compare_with_vault(&present);
        }
        preview.find_ways(contents);
        cx.notify();
    }

    /// Shows the next step. If the keyboard was in the last one, it gets to where
    /// this one begins.
    fn go_to(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        self.step = step;
        if self.focus.contains_focused(window, cx) {
            let first_row = match &self.step {
                Step::Preview(preview) => preview.rows.first(),
                _ => None,
            };
            let focus = first_row.map_or(&self.focus, |row| &row.focus);
            focus.clone().focus(window, cx);
        }
        cx.notify();
    }

    fn choose_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.choosing.is_some() || self.run().is_some() {
            return;
        }
        let chosen = cx.prompt_for_paths(one_file());
        self.choosing = Some(cx.spawn_in(window, async move |import, cx| {
            let paths = chosen.await;
            // Fails when the window is gone.
            let _ = import.update_in(cx, |import, window, cx| {
                import.choosing = None;
                cx.notify();
                match paths {
                    Ok(Ok(paths)) => {
                        if let Some(path) = paths.unwrap_or_default().pop() {
                            import.read(path, window, cx);
                        }
                    }
                    Ok(Err(_)) | Err(_) => import.failure = Some(NO_FILE_DIALOG),
                }
            });
        }));
        cx.notify();
    }

    fn toggle(&mut self, index: usize, cx: &mut Context<Self>) {
        let Step::Preview(preview) = &mut self.step else {
            return;
        };
        if preview.run.is_none() {
            preview.current = index;
            preview.rows[index].is_chosen ^= true;
            if let Some(contents) = self.context.vault.read(cx).contents() {
                preview.find_ways(contents);
            }
            cx.notify();
        }
    }

    /// Moves the keyboard to the row above or below.
    fn move_current(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Step::Preview(preview) = &mut self.step else {
            return;
        };
        if event.keystroke.modifiers.modified() || preview.rows.is_empty() {
            return;
        }
        let row = preview.current(window);
        preview.current = match event.keystroke.key.as_str() {
            "up" => row.saturating_sub(1),
            "down" => (row + 1).min(preview.rows.len() - 1),
            _ => return,
        };
        preview.rows[preview.current].focus.focus(window, cx);
        self.scroll
            .scroll_to_item(preview.current, ScrollStrategy::Nearest);
        cx.stop_propagation();
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.is_saving() {
            cx.emit(ImportClosed);
        }
    }

    /// Ends the run and shows the preview again, unless it is too late for that.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        let Some(run) = self.run() else {
            return;
        };
        if run.is_saving && run.change.lock().unwrap().take().is_none() {
            return;
        }
        self.fail(STOPPED, cx);
    }

    /// Reads the keys of the chosen Hosts, and then takes over everything at once.
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Step::Preview(preview) = &mut self.step else {
            return;
        };
        // A file that is still being chosen would take the place of this one.
        if self.choosing.is_some() || preview.run.is_some() || preview.chosen().next().is_none() {
            return;
        }
        let files = preview.key_files();
        let change = Arc::default();
        let sessions = self.context.sessions.clone();
        let task = cx.spawn_in(window, async move |import, cx| {
            let result = Self::import(files, &sessions, &import, cx).await;
            // Fails when the window is gone.
            let _ = import.update_in(cx, |import, window, cx| match result {
                Ok(Ok(summary)) => import.go_to(Step::Done(summary), window, cx),
                Ok(Err(_)) => import.fail(NOT_SAVED, cx),
                // The dialog for a passphrase was taken away.
                Err(_) => import.fail(STOPPED, cx),
            });
        });
        self.failure = None;
        preview.run = Some(Run {
            change,
            is_saving: false,
            _task: task,
        });
        cx.notify();
    }

    fn fail(&mut self, reason: &'static str, cx: &mut Context<Self>) {
        if let Step::Preview(preview) = &mut self.step {
            preview.run = None;
            self.failure = Some(reason);
            self.compare_with_vault(cx);
            cx.notify();
        }
    }

    /// Fails when the window or the dialog for a passphrase is gone. The inner
    /// result tells whether the Vault has been written.
    async fn import(
        files: KeyFiles,
        sessions: &Entity<Sessions>,
        import: &WeakEntity<Self>,
        cx: &mut AsyncWindowContext,
    ) -> anyhow::Result<Result<Summary, VaultError>> {
        let mut keys: Vec<ReadKey> = Vec::new();
        for (path, canonical) in &files {
            let read = cx.background_spawn({
                let path = canonical.clone();
                async move { KeyText::read(&path) }
            });
            keys.push(match read.await {
                Ok(text) => match import.read_with(cx, |import, cx| import.known_key(&text, cx))? {
                    Some(known) => Ok(known),
                    None => {
                        let name = file_name(path);
                        let opened = open_key(&format!("“{name}”"), text, sessions, cx).await?;
                        opened
                            .map(|key| ImportedKey::Opened {
                                name,
                                key: Box::new(key),
                            })
                            .ok_or_else(|| "its passphrase was skipped".to_owned())
                    }
                },
                Err(error) => Err(error.to_string()),
            });
        }
        let (mut summary, saved) = import.update(cx, |import, cx| import.save(files, keys, cx))?;
        Ok(saved.await.map(|left_out| {
            for ((_, notes), left_out) in summary.notes.iter_mut().zip(left_out) {
                notes.extend(left_out);
            }
            summary
        }))
    }

    /// The key in the Vault for one that needs a passphrase, so that nobody has to
    /// enter it. Also one in the Trash.
    fn known_key(&self, text: &KeyText, cx: &App) -> Option<ImportedKey> {
        if text.key.is_some() {
            return None;
        }
        let fingerprint = text.fingerprint.as_ref()?;
        let mut keys = self.context.vault.read(cx).contents()?.keys.iter();
        let known = keys.find(|key| key.fingerprint == *fingerprint)?;
        Some(ImportedKey::Known(known.id))
    }

    /// Writes the chosen Hosts with everything that belongs to them, and tells for
    /// each one what was left out. The task does not have to be kept for that.
    fn save(
        &mut self,
        files: KeyFiles,
        keys: Vec<ReadKey>,
        cx: &mut Context<Self>,
    ) -> (Summary, Task<Result<LeftOut, VaultError>>) {
        let group = self.group.read(cx).value().trim().to_owned();
        let group = Some(group).filter(|group| !group.is_empty());
        let Step::Preview(preview) = &mut self.step else {
            unreachable!("the run belongs to the preview");
        };
        let mut read = Vec::new();
        // The position of each key among those that can be used.
        let mut positions = Vec::new();
        for ((_, canonical), key) in files.into_iter().zip(keys) {
            let position = key.map(|key| {
                read.push(key);
                read.len() - 1
            });
            positions.push((canonical, position));
        }
        let mut without_key = Vec::new();
        let mut notes = Vec::new();
        let hosts = preview.chosen().map(|row| {
            let found = &row.found;
            let key = match &found.key_file {
                KeyFile::NotNamed => Err("the config names no key file".to_owned()),
                KeyFile::Missing(path) => Err(format!("{} does not exist", path.display())),
                KeyFile::Found { path, canonical } => {
                    let mut positions = positions.iter();
                    let position = positions.find(|(file, _)| file == canonical);
                    let (_, position) = position.expect("the file was read");
                    let because = |reason| format!("{}: {reason}", path.display());
                    position.as_ref().copied().map_err(because)
                }
            };
            let name = found.host.alias.clone();
            let way_note = row.way.note.clone();
            let row_notes = row.unsupported().into_iter().chain(way_note);
            notes.push((name.clone(), row_notes.collect()));
            ImportedHost {
                host: Host {
                    id: row.id,
                    jump_host: row.way.jump_host,
                    ..new_host(&found.host, group.clone())
                },
                known_keys: row.known_keys().to_vec(),
                key: key.map_err(|reason| without_key.push((name, reason))).ok(),
            }
        });
        let hosts: Vec<_> = hosts.collect();
        let skipped = preview.rows.iter().filter(|row| !row.is_taken());
        let summary = Summary {
            imported: hosts.len(),
            without_key,
            notes,
            skipped: skipped.map(|row| row.found.host.alias.clone()).collect(),
        };
        let run = preview.run.as_mut().expect("this is a part of it");
        run.is_saving = true;
        let change = run.change.clone();
        *change.lock().unwrap() = Some(ImportChange { hosts, keys: read });
        cx.notify();
        let write = move |vault: &mut _| {
            // Whoever takes it out first decides whether it counts.
            let change = change.lock().unwrap().take();
            change.map_or(Ok(Vec::new()), |change| change.apply(vault))
        };
        let vault = &self.context.vault;
        (summary, vault.update(cx, |vault, cx| vault.edit(write, cx)))
    }

    fn head(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let is_running = self.run().is_some();
        let choose = Button::new("choose-config")
            .label(match self.path {
                Some(_) => "Choose another file",
                None => "Choose a file",
            })
            .disabled(is_running || self.choosing.is_some())
            .on_click(cx.listener(|import, _, window, cx| import.choose_file(window, cx)));
        let cancel = Button::new("cancel-import")
            .label("Cancel")
            .disabled(self.is_saving())
            .on_click(cx.listener(|import, _, _, cx| import.close(cx)));
        import_head("Import hosts", self.path.as_deref())
            .when(!matches!(self.step, Step::Done(_)), |head| {
                head.child(choose).child(cancel)
            })
    }

    fn preview(&self, preview: &Preview, cx: &mut Context<Self>) -> AnyElement {
        let problems = preview.problems(cx);
        if preview.rows.is_empty() {
            let hint = "It has only patterns, or no hosts at all. Choose another file.";
            return div()
                .size_full()
                .flex()
                .flex_col()
                .children(problems)
                .child(
                    div().flex_1().min_h_0().child(
                        EmptyState::new("no-hosts-found", "No hosts in this file", hint)
                            .icon(IconName::Server),
                    ),
                )
                .into_any_element();
        }
        let is_running = preview.run.is_some();
        let import = match preview.chosen().count() {
            1 => "Import 1 host".to_owned(),
            count => format!("Import {count} hosts"),
        };
        let form = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(tokens::SPACE_M)
            .child("Group")
            .child(
                div().w(GROUP_WIDTH).child(
                    Input::new(&self.group)
                        .id("import-group")
                        .aria_label("Group")
                        .readonly(is_running),
                ),
            )
            .child(
                Button::new("start-import")
                    .primary()
                    .label(import)
                    .disabled(
                        is_running || self.choosing.is_some() || preview.chosen().next().is_none(),
                    )
                    .on_click(cx.listener(|import, _, window, cx| import.start(window, cx))),
            )
            .when(is_running, |form| form.child(progress("Importing…")));
        let rows = uniform_list(
            "rows",
            preview.rows.len(),
            cx.processor(|import, range, window, cx| import.rows(range, window, cx)),
        )
        .size_full()
        .track_scroll(&self.scroll);
        let list = div()
            .id("found-hosts")
            .role(Role::ListBox)
            .aria_label("Hosts to import")
            .on_key_down(cx.listener(Self::move_current))
            .relative()
            .flex_1()
            .min_h_0()
            .child(rows)
            .vertical_scrollbar(&self.scroll);
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_L)
            .children(problems)
            .child(form)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(ListHeader::new(&COLUMNS))
                    .child(list),
            )
            .into_any_element()
    }

    /// The rows that are in view.
    fn rows(
        &mut self,
        range: Range<usize>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Step::Preview(preview) = &mut self.step else {
            return Vec::new();
        };
        let current = preview.current(window);
        preview.current = current;
        let preview = &*preview;
        // An element that is not drawn loses the keyboard.
        let hidden = (!range.contains(&current))
            .then(|| div().track_focus(&preview.rows[current].focus.clone().tab_stop(false)));
        // Tab stops once, and the arrow keys lead to the others.
        let tab_stop = match hidden {
            Some(_) => range.start,
            None => current,
        };
        let rows = range.map(|index| {
            let row = &preview.rows[index];
            let focus = row.focus.clone().tab_stop(index == tab_stop);
            let host = &row.found.host;
            let through = row.way.through.iter();
            let through: String = through.map(|way| format!(" through {way}")).collect();
            ListRow::new(("found-host", index), host.alias.clone(), &focus, &COLUMNS)
                .selected(row.is_taken())
                .child(name(row))
                .child(TruncatedText::new("target", shown_target(host) + &through))
                .child(TruncatedText::new("key-file", row.found.key_file.label()))
                .child(TruncatedText::new(
                    "host-key",
                    match (row.known_keys().is_empty(), row.left_out.is_empty()) {
                        (true, _) => "",
                        (false, true) => "Known",
                        (false, false) => "Left out",
                    },
                ))
                .child(TruncatedText::new("notes", row.notes()))
                .on_click(cx.listener(move |import, _, _, cx| import.toggle(index, cx)))
        });
        let mut rows: Vec<_> = rows.map(|row| div().w_full().child(row)).collect();
        if let Some(first) = rows.first_mut() {
            first.extend(hidden.map(IntoElement::into_any_element));
        }
        rows.into_iter()
            .map(IntoElement::into_any_element)
            .collect()
    }

    fn summary(&self, summary: &Summary, cx: &Context<Self>) -> AnyElement {
        let lines = summary.lines();
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_start()
            .gap(tokens::SPACE_L)
            .child(
                div().flex_shrink_0().child(
                    Button::new("finish-import")
                        .primary()
                        .label("Show hosts")
                        .on_click(cx.listener(|import, _, _, cx| import.close(cx))),
                ),
            )
            .child(
                div().w_full().flex_1().min_h_0().child(
                    div()
                        .size_full()
                        .child(
                            div()
                                .id("import-summary")
                                .test_support()
                                .role(Role::Status)
                                .aria_label(lines.join("\n"))
                                .children(lines.into_iter().map(|line| div().child(line))),
                        )
                        .overflow_y_scrollbar(),
                ),
            )
            .into_any_element()
    }
}

impl Preview {
    /// The row that has the keyboard, or had it last.
    fn current(&self, window: &Window) -> usize {
        let mut rows = self.rows.iter();
        let focused = rows.position(|row| row.focus.is_focused(window));
        focused.unwrap_or(self.current)
    }

    fn chosen(&self) -> impl Iterator<Item = &Row> {
        self.rows.iter().filter(|row| row.is_taken())
    }

    /// Finds the way to every Host and what the Vault says to the host keys on it.
    fn find_ways(&mut self, contents: &Contents) {
        let offered = self.rows.iter().map(|row| Offered {
            id: row.id,
            name: &row.found.host.alias,
            jump_hosts: &row.found.host.jump_hosts,
            present: row.present,
            is_chosen: row.is_chosen,
        });
        let ways = find_ways(contents, &offered.collect::<Vec<_>>());
        for (row, way) in self.rows.iter_mut().zip(ways) {
            row.way = way;
            let place = KnownPlace {
                address: row.found.host.address.clone(),
                port: row.found.host.port,
                jump_host: row.way.jump_host,
            };
            row.left_out = compare_known_keys(contents, &place, row.known_keys()).left_out;
        }
    }

    /// Those of the chosen Hosts, as the config names them and as canonical paths.
    fn key_files(&self) -> KeyFiles {
        let mut seen = HashSet::new();
        let files = self.chosen().filter_map(|row| match &row.found.key_file {
            KeyFile::Found { path, canonical } if seen.insert(canonical) => {
                Some((path.clone(), canonical.clone()))
            }
            _ => None,
        });
        files.collect()
    }

    fn problems(&self, cx: &Context<HostImport>) -> Option<impl IntoElement + use<>> {
        if self.problems.is_empty() {
            return None;
        }
        let lines = uniform_list(
            "problem-lines",
            self.problems.len(),
            cx.processor(|import, range: Range<usize>, _, _| {
                let Step::Preview(preview) = &import.step else {
                    return Vec::new();
                };
                let lines = range.map(|index| {
                    div()
                        .w_full()
                        .h(PROBLEM_HEIGHT)
                        .child(TruncatedText::new(index, preview.problems[index].clone()))
                });
                lines.collect()
            }),
        );
        let shown = self.problems.len().min(SHOWN_PROBLEMS);
        let title = match self.problems.len() {
            1 => "1 problem in these files".to_owned(),
            count => format!("{count} problems in these files"),
        };
        let problems = div()
            .id("config-problems")
            .test_support()
            .role(Role::Alert)
            .aria_label(title.clone())
            .flex_shrink_0()
            .text_color(tokens::DANGER)
            .child(title)
            .child(lines.w_full().h(PROBLEM_HEIGHT * shown as f32));
        Some(problems)
    }
}

impl Row {
    /// Whether it is chosen before the user has decided anything. Nobody can log in
    /// without a user.
    fn is_suggested(&self) -> bool {
        self.present.is_none() && !self.found.host.user.is_empty()
    }

    /// Whether it is imported, also if only another one needs it.
    fn is_taken(&self) -> bool {
        self.is_chosen || self.way.needed_by.is_some()
    }

    /// None if it comes without the Jump Host behind which they were found.
    fn known_keys(&self) -> &[HostKey] {
        match self.way.is_lost {
            true => &[],
            false => &self.found.known_keys,
        }
    }

    /// See [`HostImport::compare_with_vault`].
    fn compare_with_vault(&mut self, present: &HashMap<(String, u16, String), HostId>) {
        let host = &self.found.host;
        let was_present = self.present.is_some();
        let target = target(&host.address, host.port, &host.user);
        self.present = present.get(&target).copied();
        if self.present.is_some() != was_present {
            self.is_chosen = self.is_suggested();
        }
    }

    fn notes(&self) -> String {
        let present = self.present.map(|_| "Already in the vault".to_owned());
        let needed_by = self.way.needed_by.iter().filter(|_| !self.is_chosen);
        let needed = needed_by.map(|name| format!("Needed by {name}"));
        let notes = present.into_iter().chain(needed).chain(self.unsupported());
        let notes = notes.chain(self.way.note.clone());
        let notes = notes.chain(self.left_out.iter().cloned());
        notes.collect::<Vec<_>>().join(", ")
    }

    /// What the config lacks, or says without CryTerm taking it over.
    fn unsupported(&self) -> Vec<String> {
        let host = &self.found.host;
        let no_user = host.user.is_empty().then_some("No user");
        let notes = host.notes.iter().map(|note| match note {
            Note::ProxyJump => "ProxyJump cannot be read and is left out",
            Note::ProxyCommand => "ProxyCommand is not supported",
            Note::HostKeyAlias => "HostKeyAlias is not supported",
            Note::UserKnownHostsFile => "UserKnownHostsFile is not supported",
            Note::PortForwards => "Port forwards are left out",
            Note::Match => "Match blocks may be left out",
        });
        let notes = no_user.into_iter().chain(notes);
        notes.map(str::to_owned).collect()
    }
}

impl KeyFile {
    fn label(&self) -> String {
        match self {
            Self::NotNamed => String::new(),
            Self::Missing(path) => format!("Missing: {}", path.display()),
            Self::Found { path, .. } => path.display().to_string(),
        }
    }
}

impl Summary {
    fn lines(&self) -> Vec<String> {
        let mut lines = vec![format!("Imported: {}", self.imported)];
        if !self.without_key.is_empty() {
            lines.push(format!("Without a key: {}", self.without_key.len()));
            let hosts = self.without_key.iter();
            lines.extend(hosts.map(|(name, reason)| format!("{name}: {reason}")));
        }
        let mut notes = self.notes.clone();
        notes.retain(|(_, notes)| !notes.is_empty());
        if !notes.is_empty() {
            lines.push(format!("With notes: {}", notes.len()));
            let hosts = notes.iter();
            lines.extend(hosts.map(|(name, notes)| format!("{name}: {}", notes.join(", "))));
        }
        if !self.skipped.is_empty() {
            let names = self.skipped.join(", ");
            lines.push(format!("Skipped: {} ({names})", self.skipped.len()));
        }
        lines
    }
}

/// What the user chooses for an import.
pub(crate) fn one_file() -> PathPromptOptions {
    PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("Open".into()),
    }
}

/// The head of an import, still without its buttons.
pub(crate) fn import_head(title: &'static str, path: Option<&Path>) -> Div {
    let path = path.map(|path| path.display().to_string());
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(tokens::SPACE_M)
        .px(tokens::SPACE_XL)
        .py(tokens::SPACE_M)
        .border_b_1()
        .border_color(tokens::BORDER)
        .child(SectionHeading::new("import-heading", title))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(tokens::TEXT_MUTED)
                .children(path.map(|path| TruncatedText::new("config-path", path))),
        )
}

/// What tells Hosts apart.
fn target(address: &str, port: u16, user: &str) -> (String, u16, String) {
    (address.to_ascii_lowercase(), port, user.to_owned())
}

fn shown_target(host: &ConfiguredHost) -> String {
    let ConfiguredHost {
        address,
        port,
        user,
        ..
    } = host;
    format!("{user}@{}", address_with_port(address, *port))
}

fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

fn new_host(host: &ConfiguredHost, group: Option<String>) -> Host {
    Host {
        name: host.alias.clone(),
        address: host.address.clone(),
        port: host.port,
        login: HostLogin::Own(Login {
            user: host.user.clone(),
            key: None,
            password: None,
        }),
        group,
        ..blank_host()
    }
}

/// The name of a Host behind a mark that tells whether it is chosen.
fn name(row: &Row) -> impl IntoElement + use<> {
    let mark = div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .size(tokens::SPACE_L)
        .rounded(tokens::SPACE_XS)
        .border_1()
        .border_color(tokens::BORDER_STRONG)
        .when(row.is_taken(), |mark| {
            mark.child(Icon::new(IconName::Check).size(tokens::FONT_SIZE_S))
        });
    div()
        .flex()
        .items_center()
        .gap(tokens::SPACE_S)
        .child(mark)
        .child(TruncatedText::new("name", row.found.host.alias.clone()))
}

impl EventEmitter<ImportClosed> for HostImport {}

impl Render for HostImport {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match &self.step {
            Step::NoFile(None) => EmptyState::new(
                "no-config",
                "No file chosen",
                "Choose an SSH config to see its hosts.",
            )
            .icon(IconName::Server)
            .into_any_element(),
            Step::NoFile(Some(error)) => {
                let hint = match error {
                    SshConfigError::NotFound => "The file does not exist. Choose another one.",
                    SshConfigError::Unreadable => "The file cannot be read. Choose another one.",
                };
                EmptyState::new("no-config", "No hosts to import", hint)
                    .icon(IconName::Server)
                    .into_any_element()
            }
            Step::Reading(_) => progress("Reading the SSH config…").into_any_element(),
            Step::Preview(preview) => self.preview(preview, cx),
            Step::Done(summary) => self.summary(summary, cx),
        };
        div()
            .id("host-import")
            .track_focus(&self.focus)
            // The field leaves Escape to the elements around it.
            .on_key_down(cx.listener(|import, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    // It may be meant for a dialog that has just closed.
                    if import.run().is_none() {
                        import.close(cx);
                    }
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .child(self.head(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .p(tokens::SPACE_XL)
                    .flex()
                    .flex_col()
                    .gap(tokens::SPACE_L)
                    .children(
                        self.failure
                            .map(|failure| named_problem("import-failure", failure)),
                    )
                    .child(div().flex_1().min_h_0().child(content)),
            )
    }
}
