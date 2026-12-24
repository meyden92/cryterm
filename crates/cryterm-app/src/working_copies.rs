//! Files of Hosts that other programs edit on this device.

use std::{fs, io, mem, path::PathBuf, rc::Rc, sync::Arc, time::Duration};

use cryterm_files::{
    CopyState, Entry, FileError, FilePath, Files, WorkingCopy, WorkingCopyFolder,
    is_run_when_opened, put_file_beside, replace_file,
};
use cryterm_ssh::{FilesHandle, RemoteFiles, RemotePath};
use cryterm_vault::Host;
use gpui_kit::{
    App, Context, Entity, EventEmitter, SharedString, Subscription, Task, Window,
    component::{
        button::{Button, ButtonVariants},
        dialog::DialogId,
    },
    prelude::*,
};
use tokio::sync::{Mutex, watch};

use crate::{
    FilesState, Hold, HostFiles, Hosts, Sessions,
    background::Unfinished,
    file_place::Place,
    host_files::{ClosedAll, NextStep},
    programs::start_program,
    question::{self, Alternative, Question},
    runtime,
    transfers::FolderChanged,
    vault_form::NO_FILE_DIALOG,
};

/// How often the files are looked at.
const INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WorkingCopyId(pub u64);

impl From<WorkingCopyId> for gpui_kit::ElementId {
    fn from(WorkingCopyId(id): WorkingCopyId) -> Self {
        ("working-copy", id).into()
    }
}

/// What it needs the Host for.
#[derive(Clone, Copy, PartialEq)]
enum Job {
    Fetch,
    Upload(Way),
}

#[derive(Clone, Copy, PartialEq)]
enum Way {
    /// Only if the file on the Host is still the one that was opened.
    IfSame,
    Replace,
    KeepBoth,
}

impl Job {
    fn failed(self, reason: String) -> CopyProblem {
        match self {
            Self::Fetch => CopyProblem::Fetch(reason),
            Self::Upload(_) => CopyProblem::Upload(reason),
        }
    }
}

/// Why the user has to decide before the upload.
#[derive(Clone, Copy, PartialEq)]
enum Conflict {
    Changed,
    Missing,
}

/// How far it is, for the screen.
pub(crate) enum CopyStatus {
    /// Goes on by itself once the Host is connected or has the time.
    Waiting(FilesState),
    Loading,
    Uploading,
    Asking,
    Idle,
}

/// What has not worked at last, and why.
pub(crate) enum CopyProblem {
    Fetch(String),
    Show(String),
    Upload(String),
    Save(String),
}

impl CopyProblem {
    pub fn text(&self) -> String {
        match self {
            Self::Fetch(reason) => format!("Not opened. {reason}"),
            Self::Show(reason) => format!("Not shown. {reason}"),
            Self::Upload(reason) => format!("Not uploaded. {reason}"),
            Self::Save(reason) => format!("Not saved on this computer. {reason}"),
        }
    }
}

pub(crate) struct WorkingCopyEntry {
    pub id: WorkingCopyId,
    pub host: Host,
    file: RemotePath,
    /// `None` for the default one of the system.
    program: Option<PathBuf>,
    path: PathBuf,
    copy: Arc<Mutex<WorkingCopy>>,
    /// The file on the Host when both were the same. `None` until it is fetched.
    there: Option<Entry>,
    /// What is not on the Host yet.
    changed: Option<CopyState>,
    /// The user does not want to be asked about this.
    put_off: Option<CopyState>,
    job: Option<Job>,
    is_running: Option<Task<()>>,
    /// It has asked for the connection since the job was given.
    has_connected: bool,
    /// Only for the job.
    hold: Option<Hold>,
    problem: Option<CopyProblem>,
    conflict: Option<Conflict>,
    /// What the user has agreed to lose by quitting.
    given_up: Option<CopyState>,
}

impl WorkingCopyEntry {
    pub fn name(&self) -> String {
        FilePath::Host(self.file.clone()).name_text()
    }

    pub fn is_fetched(&self) -> bool {
        self.there.is_some()
    }

    /// Asks the disk, because the last look may be a second ago.
    fn has_changes(&self) -> bool {
        self.there.is_some()
            && match self.copy.try_lock() {
                Ok(copy) => copy.has_changes().unwrap_or(true),
                // It is just being uploaded.
                Err(_) => true,
            }
    }

    fn state(&self) -> Option<CopyState> {
        self.copy.try_lock().ok()?.state().ok()
    }

    /// Whether the user should be asked to upload it, in every tab.
    pub fn asks(&self) -> bool {
        self.changed.is_some()
            && self.changed != self.put_off
            && self.job.is_none()
            && self.conflict.is_none()
    }

    pub fn problem(&self) -> Option<&CopyProblem> {
        self.problem.as_ref()
    }

    pub fn is_changed(&self) -> bool {
        self.changed.is_some()
    }

    pub fn is_uploading(&self) -> bool {
        self.is_running.is_some() && matches!(self.job, Some(Job::Upload(_)))
    }
}

pub(crate) struct WorkingCopies {
    /// `None` if this device does not let CryTerm have it.
    folder: Option<WorkingCopyFolder>,
    /// The user does not want to be told of the leftovers until the next start.
    ignores_leftovers: bool,
    files: Entity<HostFiles>,
    hosts: Entity<Hosts>,
    sessions: Entity<Sessions>,
    entries: Vec<WorkingCopyEntry>,
    next_id: u64,
    may_ask: bool,
    /// The dialog about one of them.
    question: Option<(WorkingCopyId, DialogId)>,
    /// How many uploads are under way.
    uploads: watch::Sender<usize>,
    /// Only while there are some.
    watching: Option<Task<()>>,
    _subscriptions: [Subscription; 4],
}

impl EventEmitter<FolderChanged> for WorkingCopies {}

impl WorkingCopies {
    pub fn new(
        folder: PathBuf,
        files: Entity<HostFiles>,
        hosts: Entity<Hosts>,
        sessions: Entity<Sessions>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let folder = WorkingCopyFolder::open(folder);
        if let Err(error) = &folder {
            tracing::error!(kind = ?error.kind(), "there is no folder for working copies");
        }
        Self {
            _subscriptions: [
                cx.observe_in(&files, window, |copies, _, window, cx| {
                    copies.advance(window, cx);
                }),
                cx.observe_in(&hosts, window, |copies, _, window, cx| {
                    copies.advance(window, cx);
                }),
                cx.subscribe(&files, |copies, _, _: &ClosedAll, cx| copies.leave(cx)),
                // The system ends the app without asking the user about changes.
                cx.on_app_quit(|copies, _| {
                    copies.delete_unchanged();
                    std::future::ready(())
                }),
            ],
            folder: folder.ok(),
            ignores_leftovers: false,
            files,
            hosts,
            sessions,
            entries: Vec::new(),
            next_id: 0,
            may_ask: false,
            question: None,
            uploads: watch::Sender::new(0),
            watching: None,
        }
    }

    /// Fetches the file and shows it in the program. If it is open already, only shows the
    /// program again.
    pub fn open(
        &mut self,
        host: &Host,
        file: RemotePath,
        program: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), FileError> {
        let mut entries = self.entries.iter_mut();
        if let Some(entry) = entries.find(|it| it.host.id == host.id && it.file == file) {
            entry.program = program;
            let id = entry.id;
            match entry.is_fetched() {
                true => self.show(id, cx),
                false => self.begin(id, Job::Fetch, window, cx),
            }
            return Ok(());
        }
        let folder = self.folder.as_ref().ok_or(FileError::NotAllowed)?;
        let copy = folder.create(&file)?;
        self.next_id += 1;
        let id = WorkingCopyId(self.next_id);
        self.entries.push(WorkingCopyEntry {
            id,
            host: host.clone(),
            file,
            program,
            path: copy.path().to_owned(),
            copy: Arc::new(Mutex::new(copy)),
            there: None,
            changed: None,
            put_off: None,
            job: None,
            is_running: None,
            has_connected: false,
            hold: None,
            problem: None,
            conflict: None,
            given_up: None,
        });
        self.begin(id, Job::Fetch, window, cx);
        Ok(())
    }

    /// Shows a file in its program that is there.
    pub fn show(&mut self, id: WorkingCopyId, cx: &mut Context<Self>) {
        let Some(entry) = self.entry(id) else {
            return;
        };
        entry.problem = None;
        cx.notify();
        let Some(program) = &entry.program else {
            if is_run_when_opened(&entry.path) {
                let reason =
                    "This computer would run it. Choose a program for it with “Open with…”.";
                entry.problem = Some(CopyProblem::Show(reason.to_owned()));
                return;
            }
            return cx.open_with_system(&entry.path);
        };
        let started = runtime::spawn(start_program(program.clone(), entry.path.clone()));
        cx.spawn(async move |copies, cx| {
            if let Err(reason) = started.await {
                // Fails when the window is gone.
                let _ = copies.update(cx, |copies, cx| {
                    if let Some(entry) = copies.entry(id) {
                        entry.problem = Some(CopyProblem::Show(reason));
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    /// Asks before it overwrites what somebody else has changed on the Host.
    pub fn upload(&mut self, id: WorkingCopyId, window: &mut Window, cx: &mut Context<Self>) {
        self.begin(id, Job::Upload(Way::IfSame), window, cx);
    }

    /// Fetches it again after that has failed.
    pub fn fetch(&mut self, id: WorkingCopyId, window: &mut Window, cx: &mut Context<Self>) {
        self.begin(id, Job::Fetch, window, cx);
    }

    /// Does not ask again before it is saved the next time.
    pub fn put_off(&mut self, id: WorkingCopyId, cx: &mut Context<Self>) {
        if let Some(entry) = self.entry(id) {
            entry.put_off = entry.changed;
            cx.notify();
        }
    }

    /// Connects although the user has decided against it before.
    pub fn connect(&mut self, id: WorkingCopyId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(host) = self.entry(id).map(|entry| entry.host.clone()) {
            self.files
                .update(cx, |files, cx| files.connect(&host, window, cx));
        }
    }

    /// Lets the user put what is in it anywhere on this device.
    pub fn save_as(&mut self, id: WorkingCopyId, cx: &mut Context<Self>) {
        let Some(entry) = self.entry(id) else {
            return;
        };
        let path = entry.path.clone();
        let folder = dirs::home_dir().unwrap_or_default();
        let chosen = cx.prompt_for_new_path(&folder, Some(&entry.name()));
        cx.spawn(async move |copies, cx| {
            let saved = match chosen.await {
                Ok(Ok(Some(chosen))) => {
                    let saved = cx.background_spawn(async move { fs::copy(path, chosen) });
                    let saved = saved.await.map(drop);
                    saved.map_err(|error| FileError::from(error).to_string())
                }
                Ok(Ok(None)) => return,
                Ok(Err(_)) | Err(_) => Err(NO_FILE_DIALOG.to_owned()),
            };
            let problem = saved.err().map(CopyProblem::Save);
            // Fails when the window is gone.
            let _ = copies.update(cx, |copies, cx| {
                if let Some(entry) = copies.entry(id) {
                    entry.problem = problem;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Gives it something to do, or tries that again.
    fn begin(&mut self, id: WorkingCopyId, job: Job, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.entry(id).filter(|entry| entry.is_running.is_none()) else {
            return;
        };
        entry.job = Some(job);
        entry.has_connected = false;
        entry.problem = None;
        entry.conflict = None;
        let host = entry.host.id;
        let hold = self.files.update(cx, |files, _| files.hold(host));
        self.entry(id).expect("is still there").hold = Some(hold);
        self.advance(window, cx);
        cx.notify();
    }

    /// Lets those go on that can, one for each Host.
    fn advance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for index in 0..self.entries.len() {
            let host = self.entries[index].host.id;
            let mut others = self.entries.iter();
            if others.any(|it| it.host.id == host && it.is_running.is_some()) {
                continue;
            }
            let entry = &mut self.entries[index];
            let Some(job) = entry.job else {
                continue;
            };
            let files = self.files.read(cx);
            match files.next_step([host].into_iter(), &mut entry.has_connected, cx) {
                NextStep::Begin => {
                    if let Some(handle) = files.handle(host) {
                        self.run(index, job, handle, window, cx);
                    }
                }
                NextStep::Wait | NextStep::Declined => {}
                NextStep::Connect => {
                    let host = entry.host.clone();
                    self.files
                        .update(cx, |files, cx| files.connect(&host, window, cx));
                }
                NextStep::Stop { reason } => {
                    entry.problem = Some(job.failed(reason));
                    entry.job = None;
                    entry.hold = None;
                    cx.notify();
                }
            }
        }
    }

    fn run(
        &mut self,
        index: usize,
        job: Job,
        handle: FilesHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entry = &mut self.entries[index];
        let (id, copy, file) = (entry.id, entry.copy.clone(), entry.file.clone());
        let there = entry.there.clone();
        let uploads = self.uploads.clone();
        let upload = matches!(job, Job::Upload(_)).then(|| Unfinished::counted(uploads));
        let done = runtime::spawn(async move {
            // Nothing else has to wait for it on a channel of its own.
            let host = handle.channel().await?;
            let mut copy = copy.lock().await;
            let outcome = match (job, there) {
                (Job::Upload(way), Some(there)) => {
                    upload_to(&host, &file, &copy, &there, way).await
                }
                _ => copy.fetch(&host, &file).await.map(Outcome::Fetched),
            };
            if let Ok(Outcome::Uploaded { state, .. }) = &outcome {
                copy.mark_sent(*state);
            }
            drop(upload);
            outcome
        });
        entry.is_running = Some(cx.spawn_in(window, async move |copies, cx| {
            let outcome = done.await;
            // Fails when the window is gone.
            let _ = copies.update_in(cx, |copies, window, cx| {
                copies.finish(id, outcome, cx);
                copies.advance(window, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn finish(
        &mut self,
        id: WorkingCopyId,
        outcome: Result<Outcome, FileError>,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.entry(id) else {
            return;
        };
        entry.is_running = None;
        entry.hold = None;
        let Some(job) = entry.job.take() else {
            return;
        };
        match outcome {
            Ok(Outcome::Fetched(there)) => {
                entry.there = Some(there);
                self.show(id, cx);
                self.watch(cx);
            }
            Ok(Outcome::Uploaded { there, .. }) => {
                if let FilePath::Host(file) = &there.path {
                    entry.file = file.clone();
                }
                let place = Place::Host(Box::new(entry.host.clone()));
                let folder = there.path.parent();
                entry.there = Some(there);
                entry.changed = None;
                if let Some(folder) = folder {
                    cx.emit(FolderChanged { place, folder });
                }
            }
            Ok(Outcome::Conflict(conflict)) => entry.conflict = Some(conflict),
            Err(error) => entry.problem = Some(job.failed(error.to_string())),
        }
    }

    /// Finds out what the programs have saved.
    fn watch(&mut self, cx: &mut Context<Self>) {
        if self.watching.is_some() {
            return;
        }
        self.watching = Some(cx.spawn(async move |copies, cx| {
            loop {
                cx.background_executor().timer(INTERVAL).await;
                let watched = copies.update(cx, |copies, _| {
                    let fetched = copies.entries.iter().filter(|entry| entry.is_fetched());
                    let watched = fetched.map(|entry| (entry.id, entry.copy.clone()));
                    let watched: Vec<_> = watched.collect();
                    if watched.is_empty() {
                        copies.watching = None;
                    }
                    watched
                });
                // Fails when the window is gone.
                let Ok(watched) = watched else {
                    return;
                };
                if watched.is_empty() {
                    return;
                }
                let looked = cx.background_spawn(async move {
                    let changed = watched.into_iter().filter_map(|(id, copy)| {
                        // Not while it is uploaded.
                        let mut copy = copy.try_lock().ok()?;
                        let is_changed = copy.poll_changed().unwrap_or(false);
                        is_changed.then(|| copy.state().ok().zip(Some(id)))?
                    });
                    changed.collect::<Vec<_>>()
                });
                let changed = looked.await;
                // The same.
                let _ = copies.update(cx, |copies, cx| {
                    for (state, id) in changed {
                        if let Some(entry) = copies.entry(id)
                            && entry.changed.replace(state) != Some(state)
                        {
                            cx.notify();
                        }
                    }
                });
            }
        }));
    }

    /// Ends it and deletes its file, but asks before that if something of it is not on the
    /// Host.
    pub fn done(&mut self, id: WorkingCopyId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.entry(id) else {
            return;
        };
        if !entry.has_changes() {
            return self.delete(id, cx);
        }
        let name = entry.name();
        let host = Place::Host(Box::new(entry.host.clone())).name(&self.hosts, cx);
        let question = Question {
            title: format!("Discard your changes to “{name}”?").into(),
            description: format!("They were not uploaded to {host}.").into(),
            is_production: false,
            details: None,
            yes: || Button::new("discard-changes").danger().label("Discard"),
        };
        let copies = cx.entity();
        let on_yes = move |_: &mut Window, cx: &mut App| {
            copies.update(cx, |copies, cx| copies.delete(id, cx));
        };
        question::ask(question, on_yes, self.sessions.clone(), window, cx);
    }

    fn delete(&mut self, id: WorkingCopyId, cx: &mut Context<Self>) {
        if let Some(index) = self.entries.iter().position(|entry| entry.id == id) {
            let entry = self.entries.remove(index);
            self.delete_file(entry);
            cx.notify();
        }
    }

    /// Another program can prevent it on Windows. Then the user hears of it at the next
    /// start.
    fn delete_file(&self, entry: WorkingCopyEntry) {
        // Ends what it was about to do.
        drop(entry.is_running);
        if let Some(folder) = &self.folder
            && let Err(error) = folder.delete(&entry.path)
        {
            tracing::warn!(kind = ?error.kind(), "a working copy could not be deleted");
        }
    }

    /// The user has agreed to lose what is not on the Host by now.
    pub fn give_up(&mut self) {
        for entry in &mut self.entries {
            entry.given_up = entry.state();
        }
    }

    /// Before quitting. What was saved after [`Self::give_up`] stays for the next start.
    pub fn delete_all(&mut self, cx: &mut Context<Self>) {
        for entry in mem::take(&mut self.entries) {
            if !entry.has_changes() || entry.state().is_some_and(|it| Some(it) == entry.given_up) {
                self.delete_file(entry);
            }
        }
        cx.notify();
    }

    fn delete_unchanged(&mut self) {
        let unchanged = self.entries.extract_if(.., |entry| !entry.has_changes());
        for entry in unchanged.collect::<Vec<_>>() {
            self.delete_file(entry);
        }
    }

    /// How many files are left from an earlier run that has not ended as it should, unless
    /// the user does not want to know.
    pub fn leftovers(&self) -> usize {
        match &self.folder {
            Some(folder) if !self.ignores_leftovers => folder.leftovers().len(),
            _ => 0,
        }
    }

    /// In the program of the system for folders.
    pub fn show_leftovers(&self, cx: &App) {
        if let Some(folder) = &self.folder {
            cx.open_with_system(folder.path());
        }
    }

    /// Fails if some cannot be deleted. They stay leftovers.
    pub fn delete_leftovers(&mut self, cx: &mut Context<Self>) -> io::Result<()> {
        cx.notify();
        match &mut self.folder {
            Some(folder) => folder.delete_leftovers(),
            None => Ok(()),
        }
    }

    /// They come again at the next start.
    pub fn ignore_leftovers(&mut self, cx: &mut Context<Self>) {
        self.ignores_leftovers = true;
        cx.notify();
    }

    pub fn list(&self) -> &[WorkingCopyEntry] {
        &self.entries
    }

    /// How many are not on the Host as they are.
    pub fn with_changes(&self) -> usize {
        self.entries.iter().filter(|it| it.has_changes()).count()
    }

    pub fn is_uploading(&self) -> bool {
        *self.uploads.borrow() > 0
    }

    /// Waits until everything is uploaded that has begun.
    pub fn uploaded(&self) -> impl Future<Output = ()> + use<> {
        let mut uploads = self.uploads.subscribe();
        async move {
            // Fails when the window is gone.
            let _ = uploads.wait_for(|count| *count == 0).await;
        }
    }

    pub fn status(&self, entry: &WorkingCopyEntry, cx: &App) -> CopyStatus {
        match entry.job {
            Some(Job::Fetch) if entry.is_running.is_some() => CopyStatus::Loading,
            Some(Job::Upload(_)) if entry.is_running.is_some() => CopyStatus::Uploading,
            Some(_) if !entry.has_connected => CopyStatus::Waiting(FilesState::Connected),
            Some(_) => CopyStatus::Waiting(self.files.read(cx).state(entry.host.id)),
            None if entry.conflict.is_some() => CopyStatus::Asking,
            None => CopyStatus::Idle,
        }
    }

    fn entry(&mut self, id: WorkingCopyId) -> Option<&mut WorkingCopyEntry> {
        self.entries.iter_mut().find(|entry| entry.id == id)
    }

    /// The Vault with the Hosts is gone. What is not uploaded is left to the user.
    fn leave(&mut self, cx: &mut Context<Self>) {
        for entry in mem::take(&mut self.entries) {
            match (entry.has_changes(), &mut self.folder) {
                (true, Some(folder)) => {
                    folder.leave(&entry.path);
                    self.ignores_leftovers = false;
                }
                _ => self.delete_file(entry),
            }
        }
        cx.notify();
    }

    /// Whether a question may open its dialog. Otherwise it waits.
    pub fn set_may_ask(&mut self, may_ask: bool) {
        self.may_ask = may_ask;
    }

    /// Whether [`Self::ask`] would open a dialog.
    pub fn has_waiting_question(&self) -> bool {
        self.may_ask
            && self.question.is_none()
            && self.entries.iter().any(|entry| entry.conflict.is_some())
    }

    /// Asks about the first conflict. No other dialog may be open.
    pub fn ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_waiting_question() {
            return;
        }
        let mut entries = self.entries.iter();
        let Some((entry, conflict)) = entries.find_map(|entry| Some((entry, entry.conflict?)))
        else {
            return;
        };
        let id = entry.id;
        let host = Place::Host(Box::new(entry.host.clone())).name(&self.hosts, cx);
        let name = entry.name();
        let answer = |way: Way| {
            let copies = cx.entity();
            move |window: &mut Window, cx: &mut App| {
                copies.update(cx, |copies, cx| {
                    copies.question = None;
                    copies.begin(id, Job::Upload(way), window, cx);
                });
            }
        };
        let (title, description) = match conflict {
            Conflict::Changed => (
                format!("“{name}” has changed on {host} as well"),
                "Somebody has changed it since you opened it. Replacing it discards that.",
            ),
            Conflict::Missing => (
                format!("“{name}” is not on {host} any more"),
                "Somebody has deleted or renamed it since you opened it.",
            ),
        };
        let yes = move || match conflict {
            Conflict::Changed => Button::new("replace-on-host").danger().label("Replace"),
            Conflict::Missing => Button::new("replace-on-host")
                .primary()
                .label("Upload anyway"),
        };
        let question = Question {
            title: title.into(),
            description: SharedString::from(description),
            is_production: self.hosts.read(cx).is_production(entry.host.id, cx),
            details: None,
            yes,
        };
        let keep_both = Alternative {
            button: || Button::new("keep-both-on-host").label("Keep both"),
            on_click: Rc::new(answer(Way::KeepBoth)),
        };
        let keep_both = (conflict == Conflict::Changed).then_some(keep_both);
        let copies = cx.entity();
        let on_no = move |_: &mut Window, cx: &mut App| {
            copies.update(cx, |copies, cx| {
                copies.question = None;
                if let Some(entry) = copies.entry(id) {
                    entry.conflict = None;
                }
                copies.put_off(id, cx);
            });
        };
        let sessions = self.sessions.clone();
        let on_yes = answer(Way::Replace);
        let dialog = question::open(question, keep_both, on_yes, on_no, sessions, window, cx);
        self.question = Some((id, dialog));
    }

    /// All dialogs are closed. The question comes again.
    pub fn forget_dialog(&mut self) {
        self.question = None;
    }
}

enum Outcome {
    Fetched(Entry),
    Uploaded {
        there: Entry,
        /// Of the Working Copy before the upload.
        state: CopyState,
    },
    Conflict(Conflict),
}

/// `there` is how the file on the Host was the last time.
async fn upload_to(
    host: &RemoteFiles,
    file: &RemotePath,
    copy: &WorkingCopy,
    there: &Entry,
    way: Way,
) -> Result<Outcome, FileError> {
    if way == Way::IfSame {
        let files = Files::Host(host.clone());
        match files.details_behind(&FilePath::Host(file.clone())).await {
            Ok(now) if (now.size, now.modified) == (there.size, there.modified) => {}
            Ok(_) => return Ok(Outcome::Conflict(Conflict::Changed)),
            Err(FileError::NotFound) => return Ok(Outcome::Conflict(Conflict::Missing)),
            Err(error) => return Err(error),
        }
    }
    // So that nothing is lost that is saved meanwhile.
    let state = copy.state()?;
    let there = match way {
        Way::KeepBoth => put_file_beside(copy, host, file, there.mode).await?,
        Way::IfSame | Way::Replace => replace_file(copy, host, file, there.mode).await?,
    };
    Ok(Outcome::Uploaded { there, state })
}
