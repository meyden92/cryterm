use std::{mem, time::Duration};

use cryterm_files::{
    ExistsAnswer, ExistsPrompt, FileError, FilePath, Files, Order, Problem, Progress, Rest,
    TransferEvent, TransferEvents, TransferHandle,
};
use cryterm_ssh::FilesHandle;
use cryterm_vault::HostId;
use gpui_kit::{
    App, AsyncWindowContext, Context, Entity, EventEmitter, Subscription, Task, WeakEntity, Window,
    component::{WindowExt, dialog::DialogId},
};
use tokio::sync::watch;

use crate::{
    FilesState, Hold, HostFiles, Hosts, Sessions,
    exists_dialog::ask_about_existing,
    file_place::Place,
    host_files::NextStep,
    runtime::{self, RUNTIME},
};

/// How many transfers copy at the same time. The others wait.
const AT_ONCE: usize = 3;

/// How many have a channel to the same Host, also while they wait for an answer. Together
/// with the one to look around and the one for Working Copies, these are five.
const FOR_EACH_HOST: usize = 3;

/// How often the progress is looked at while something is copied.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TransferId(u64);

impl From<TransferId> for gpui_kit::ElementId {
    fn from(TransferId(id): TransferId) -> Self {
        ("transfer", id).into()
    }
}

pub(crate) enum TransferState {
    /// For its turn or for a connection.
    Waiting,
    Running,
    /// Some name is taken, and the user has to say what to do.
    Asking,
    /// Can go on.
    Stopped {
        reason: String,
    },
    /// Everything is copied except for these.
    Finished {
        problems: Vec<Problem>,
    },
}

/// What is copied from where to where.
pub(crate) struct TransferEntry {
    pub id: TransferId,
    pub from: Place,
    pub sources: Vec<FilePath>,
    pub to: Place,
    pub folder: FilePath,
    pub state: TransferState,
    pub progress: Progress,
    /// What is left of an earlier attempt.
    rest: Option<Rest>,
    /// Keeps the connections it needs, also after a stop, so that what is half done can be
    /// removed.
    holds: Vec<Hold>,
    /// It has asked for its connections since it has begun to wait.
    has_connected: bool,
    copying: Option<Copying>,
    prompt: Option<ExistsPrompt>,
    /// What the user has said to a question while others had taken its place.
    answered: Option<(ExistsPrompt, ExistsAnswer, bool)>,
}

/// What a transfer waits for.
pub(crate) enum Wait {
    /// For another one to end, or for the Vault to open.
    Turn,
    Connection(Place),
    /// For what the Host asks the user.
    Answer,
    /// For the user, who has decided against the connection. See
    /// [`Transfers::connect_again`].
    Connect(Place),
}

struct Copying {
    /// `None` until the channels are open.
    handle: Option<TransferHandle>,
    _events: Task<()>,
}

impl TransferEntry {
    fn hosts(&self) -> impl Iterator<Item = HostId> + use<> {
        [self.from.host(), self.to.host()].into_iter().flatten()
    }

    /// Whether it is one of the [`AT_ONCE`]. One that does nothing but wait for an answer
    /// lets another one go ahead.
    fn takes_place(&self) -> bool {
        self.copying.is_some() && !self.progress.is_waiting_for_answer
    }

    fn is_over(&self) -> bool {
        matches!(
            self.state,
            TransferState::Stopped { .. } | TransferState::Finished { .. }
        )
    }

    /// The question for the user, if there is one.
    pub fn prompt(&self) -> Option<&ExistsPrompt> {
        self.prompt.as_ref()
    }

    /// Lets go of everything that is left over from copying.
    fn end(&mut self, state: TransferState, rest: Option<Rest>) {
        if let Some(handle) = self.copying.take().and_then(|copying| copying.handle) {
            self.progress = handle.progress();
        }
        self.progress.is_waiting_for_answer = false;
        self.prompt = None;
        self.answered = None;
        self.state = state;
        self.rest = rest;
    }
}

/// Copies files between this device and the Hosts, whatever the window shows meanwhile.
pub(crate) struct Transfers {
    files: Entity<HostFiles>,
    hosts: Entity<Hosts>,
    sessions: Entity<Sessions>,
    /// In the order in which they were started.
    entries: Vec<TransferEntry>,
    next_id: u64,
    may_ask: bool,
    /// The dialog with the question of one of them.
    question: Option<(TransferId, DialogId)>,
    /// How many are still removing what was half done.
    cleaning: watch::Sender<usize>,
    /// Only while something is copied.
    progress: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

/// What CryTerm has changed in a folder.
pub(crate) struct FolderChanged {
    pub place: Place,
    pub folder: FilePath,
}

impl EventEmitter<FolderChanged> for Transfers {}

impl Transfers {
    pub fn new(
        files: Entity<HostFiles>,
        hosts: Entity<Hosts>,
        sessions: Entity<Sessions>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            _subscriptions: [
                cx.observe_in(&files, window, |transfers, _, window, cx| {
                    transfers.advance(window, cx);
                }),
                // One may have waited for the Vault to open.
                cx.observe_in(&hosts, window, |transfers, _, window, cx| {
                    transfers.advance(window, cx);
                }),
            ],
            files,
            hosts,
            sessions,
            entries: Vec::new(),
            next_id: 0,
            may_ask: false,
            question: None,
            cleaning: watch::Sender::new(0),
            progress: None,
        }
    }

    /// Copies into the folder as soon as it is its turn, and connects to the Hosts for
    /// that.
    pub fn start(
        &mut self,
        from: Place,
        sources: Vec<FilePath>,
        to: Place,
        folder: FilePath,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> TransferId {
        self.next_id += 1;
        let id = TransferId(self.next_id);
        let mut entry = TransferEntry {
            id,
            from,
            sources,
            to,
            folder,
            state: TransferState::Waiting,
            progress: Progress::default(),
            rest: None,
            holds: Vec::new(),
            has_connected: false,
            copying: None,
            prompt: None,
            answered: None,
        };
        self.hold(&mut entry, cx);
        self.entries.push(entry);
        self.advance(window, cx);
        cx.notify();
        id
    }

    /// Goes on with one that has stopped, or tries again what was not copied. It keeps its
    /// place in the list.
    pub fn resume(&mut self, id: TransferId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.position(id) else {
            return;
        };
        if self.entries[index].is_over() {
            let mut entry = self.entries.remove(index);
            entry.state = TransferState::Waiting;
            entry.has_connected = false;
            self.hold(&mut entry, cx);
            self.entries.insert(index, entry);
            self.advance(window, cx);
            cx.notify();
        }
    }

    fn hold(&self, entry: &mut TransferEntry, cx: &mut Context<Self>) {
        let hosts: Vec<_> = entry.hosts().collect();
        self.files.update(cx, |files, _| {
            entry.holds = hosts.into_iter().map(|host| files.hold(host)).collect();
        });
    }

    /// Ends it if it is not over yet, and takes it off the list. What is half done goes.
    pub fn remove(&mut self, id: TransferId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.position(id) {
            self.close_question(id, window, cx);
            let entry = self.entries.remove(index);
            self.clean(entry, cx);
            self.advance(window, cx);
            cx.notify();
        }
    }

    pub fn remove_finished(&mut self, cx: &mut Context<Self>) {
        let finished = self.entries.extract_if(.., |entry| {
            matches!(entry.state, TransferState::Finished { .. })
        });
        for entry in finished.collect::<Vec<_>>() {
            self.clean(entry, cx);
        }
        cx.notify();
    }

    /// The same for all.
    pub fn remove_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((id, _)) = self.question {
            self.close_question(id, window, cx);
        }
        for entry in mem::take(&mut self.entries) {
            self.clean(entry, cx);
        }
        self.progress = None;
        cx.notify();
    }

    /// Whether something that is half done is being removed.
    pub fn is_cleaning(&self) -> bool {
        *self.cleaning.borrow() > 0
    }

    /// Waits until nothing that is half done is being removed any more.
    pub fn cleaned(&self) -> impl Future<Output = ()> + use<> {
        let mut cleaning = self.cleaning.subscribe();
        async move {
            // Fails when the window is gone.
            let _ = cleaning.wait_for(|count| *count == 0).await;
        }
    }

    /// Removes what is half done, unless there is no connection for that.
    fn clean(&mut self, mut entry: TransferEntry, cx: &mut Context<Self>) {
        let handle = entry.copying.take().and_then(|copying| copying.handle);
        let target = match entry.to.host() {
            None => Some(Files::Device),
            Some(host) => self.files.read(cx).files(host),
        };
        let rest = entry.rest.take().zip(target);
        if handle.is_none() && rest.is_none() {
            return;
        }
        let cleaned = runtime::spawn(async move {
            if let Some(handle) = handle {
                handle.cancel();
                handle.ended().await;
            }
            if let Some((rest, target)) = rest {
                rest.remove(&target).await;
            }
        });
        self.cleaning.send_modify(|count| *count += 1);
        cx.spawn(async move |transfers, cx| {
            cleaned.await;
            // Fails when the window is gone.
            let _ = transfers.update(cx, |transfers, cx| {
                transfers.cleaning.send_modify(|count| *count -= 1);
                cx.emit(FolderChanged {
                    place: entry.to.clone(),
                    folder: entry.folder.clone(),
                });
                cx.notify();
            });
            // It has kept the connection until now.
            drop(entry);
        })
        .detach();
    }

    pub fn list(&self) -> &[TransferEntry] {
        &self.entries
    }

    /// How many are not over yet.
    pub fn active(&self) -> usize {
        self.entries.iter().filter(|entry| !entry.is_over()).count()
    }

    /// How many can only go on with the user.
    pub fn stopped(&self) -> usize {
        let stopped = self.entries.iter();
        let stopped = stopped.filter(|entry| matches!(entry.state, TransferState::Stopped { .. }));
        stopped.count()
    }

    pub fn needs_user(&self) -> bool {
        self.stopped() > 0 || self.entries.iter().any(|entry| entry.prompt().is_some())
    }

    /// How many are neither done nor removed.
    pub fn unfinished(&self) -> usize {
        self.active() + self.stopped()
    }

    fn position(&self, id: TransferId) -> Option<usize> {
        self.entries.iter().position(|entry| entry.id == id)
    }

    fn entry(&mut self, id: TransferId) -> Option<&mut TransferEntry> {
        self.entries.iter_mut().find(|entry| entry.id == id)
    }

    /// Lets those go on whose turn it is.
    fn advance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for index in 0..self.entries.len() {
            let places = self.entries.iter().filter(|entry| entry.takes_place());
            let is_full = places.count() >= AT_ONCE;
            let entry = &mut self.entries[index];
            if !is_full && let Some((prompt, answer, for_all)) = entry.answered.take() {
                prompt.answer(answer, for_all);
                entry.progress.is_waiting_for_answer = false;
                entry.state = TransferState::Running;
                cx.notify();
                continue;
            }
            if !matches!(entry.state, TransferState::Waiting) || entry.copying.is_some() {
                continue;
            }
            let mut hosts = self.entries[index].hosts();
            let is_full = is_full || hosts.any(|host| self.channels(host) >= FOR_EACH_HOST);
            drop(hosts);
            let entry = &mut self.entries[index];
            // One that waits for its connection has to know when that ends.
            if is_full && !entry.has_connected {
                continue;
            }
            let hosts = entry.hosts();
            let files = self.files.read(cx);
            match files.next_step(hosts, &mut entry.has_connected, cx) {
                NextStep::Begin if is_full => {}
                NextStep::Begin => self.begin(index, window, cx),
                NextStep::Wait | NextStep::Declined => {}
                NextStep::Connect => self.connect(index, window, cx),
                NextStep::Stop { reason } => {
                    let rest = entry.rest.take();
                    entry.end(TransferState::Stopped { reason }, rest);
                    cx.notify();
                }
            }
        }
    }

    fn channels(&self, host: HostId) -> usize {
        let copying = self.entries.iter().filter(|entry| entry.copying.is_some());
        copying
            .filter(|entry| entry.hosts().any(|it| it == host))
            .count()
    }

    fn connect(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let entry = &self.entries[index];
        for place in [entry.from.clone(), entry.to.clone()] {
            if let Place::Host(host) = place {
                self.files
                    .update(cx, |files, cx| files.connect(&host, window, cx));
            }
        }
    }

    /// What a waiting one waits for.
    pub fn wait(&self, entry: &TransferEntry, cx: &App) -> Wait {
        let Some((host, state)) = missing_connection(entry, &self.files, cx) else {
            return Wait::Turn;
        };
        let is_from = entry.from.host() == Some(host);
        let place = if is_from { &entry.from } else { &entry.to }.clone();
        match state {
            _ if !entry.has_connected => Wait::Turn,
            FilesState::AwaitingAnswer => Wait::Answer,
            FilesState::Closed => Wait::Connect(place),
            _ => Wait::Connection(place),
        }
    }

    /// Connects although the user has decided against it before.
    pub fn connect_again(&mut self, id: TransferId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.position(id) {
            self.connect(index, window, cx);
        }
    }

    /// Opens channels of its own, so that nothing else has to wait for it.
    fn begin(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let entry = &mut self.entries[index];
        let id = entry.id;
        let files = self.files.read(cx);
        let handle = |host: Option<HostId>| host.and_then(|host| files.handle(host));
        let (from, to) = (handle(entry.from.host()), handle(entry.to.host()));
        let is_same_place = entry.from == entry.to;
        let opened = runtime::spawn(async move {
            let from = open(from).await?;
            let to = match is_same_place {
                true => from.clone(),
                false => open(to).await?,
            };
            Ok((from, to))
        });
        let events = cx.spawn_in(window, async move |transfers, cx| {
            let opened = opened.await;
            let begun = transfers.update_in(cx, |transfers, window, cx| {
                transfers.opened(id, opened, window, cx)
            });
            if let Ok(Some(events)) = begun {
                // Fails when the window is gone.
                let _ = follow(id, events, transfers, cx).await;
            }
        });
        entry.state = TransferState::Running;
        entry.copying = Some(Copying {
            handle: None,
            _events: events,
        });
        cx.notify();
    }

    fn opened(
        &mut self,
        id: TransferId,
        opened: Result<(Files, Files), FileError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<TransferEvents> {
        let entry = self.entry(id)?;
        let (from, to) = match opened {
            Ok(files) => files,
            Err(error) => {
                let rest = entry.rest.take();
                let reason = error.to_string();
                entry.end(TransferState::Stopped { reason }, rest);
                self.advance(window, cx);
                cx.notify();
                return None;
            }
        };
        let (handle, events) = match entry.rest.take() {
            Some(rest) => cryterm_files::resume(rest, from, to, RUNTIME.handle()),
            None => {
                let order = Order {
                    from,
                    sources: entry.sources.clone(),
                    to,
                    folder: entry.folder.clone(),
                };
                cryterm_files::start(order, RUNTIME.handle())
            }
        };
        entry.copying.as_mut()?.handle = Some(handle);
        self.watch_progress(window, cx);
        Some(events)
    }

    fn handle_event(
        &mut self,
        id: TransferId,
        event: TransferEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.entry(id) else {
            return;
        };
        let (state, rest) = match event {
            TransferEvent::Exists(prompt) => {
                entry.prompt = Some(prompt);
                entry.state = TransferState::Asking;
                return cx.notify();
            }
            TransferEvent::Finished { problems, rest } => {
                entry.holds.clear();
                (TransferState::Finished { problems }, rest)
            }
            TransferEvent::Stopped { error, rest } => {
                let reason = error.to_string();
                (TransferState::Stopped { reason }, rest)
            }
        };
        entry.end(state, Some(rest));
        let (place, folder) = (entry.to.clone(), entry.folder.clone());
        self.close_question(id, window, cx);
        cx.emit(FolderChanged { place, folder });
        self.advance(window, cx);
        cx.notify();
    }

    fn watch_progress(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.progress.is_some() {
            return;
        }
        self.progress = Some(cx.spawn_in(window, async move |transfers, cx| {
            loop {
                cx.background_executor().timer(PROGRESS_INTERVAL).await;
                let goes_on = transfers.update_in(cx, |transfers, window, cx| {
                    let goes_on = transfers.look_at_progress();
                    // One that only waits for an answer has made room.
                    transfers.advance(window, cx);
                    if !goes_on {
                        transfers.progress = None;
                    }
                    cx.notify();
                    goes_on
                });
                // Fails when the window is gone.
                if !goes_on.unwrap_or(false) {
                    return;
                }
            }
        }));
    }

    /// Returns whether something is still copied.
    fn look_at_progress(&mut self) -> bool {
        let mut goes_on = false;
        for entry in &mut self.entries {
            if let Some(Copying {
                handle: Some(handle),
                ..
            }) = &entry.copying
            {
                entry.progress = handle.progress();
                // It takes a moment until it has seen the answer.
                entry.progress.is_waiting_for_answer &=
                    entry.prompt.is_some() || entry.answered.is_some();
                goes_on = true;
            }
        }
        goes_on
    }

    /// Whether a question about an existing file may open its dialog. Otherwise it waits.
    pub fn set_may_ask(&mut self, may_ask: bool) {
        self.may_ask = may_ask;
    }

    /// Whether [`Self::ask`] would open a dialog.
    pub fn has_waiting_question(&self) -> bool {
        self.may_ask
            && self.question.is_none()
            && self.entries.iter().any(|entry| entry.prompt().is_some())
    }

    /// Asks the first question. No other dialog may be open.
    pub fn ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_waiting_question() {
            return;
        }
        let mut entries = self.entries.iter();
        if let Some(entry) = entries.find(|entry| entry.prompt().is_some()) {
            let transfers = cx.entity();
            let dialog = ask_about_existing(entry, transfers, &self.hosts, window, cx);
            self.question = dialog.map(|dialog| (entry.id, dialog));
        }
    }

    /// All dialogs are closed. The question comes again.
    pub fn forget_dialog(&mut self) {
        self.question = None;
    }

    fn close_question(&mut self, id: TransferId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, dialog)) = self.question.take_if(|(asked, _)| *asked == id) {
            window.close_dialog_by_id(dialog, cx);
            self.sessions
                .update(cx, |sessions, cx| sessions.review_questions(window, cx));
        }
    }

    pub fn answer(
        &mut self,
        id: TransferId,
        answer: ExistsAnswer,
        for_all: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_question(id, window, cx);
        if let Some(entry) = self.entry(id)
            && let Some(prompt) = entry.prompt.take()
        {
            if entry.takes_place() {
                prompt.answer(answer, for_all);
                entry.state = TransferState::Running;
            } else {
                entry.answered = Some((prompt, answer, for_all));
                entry.state = TransferState::Waiting;
                self.advance(window, cx);
            }
        }
        cx.notify();
    }
}

/// The first Host that it needs and that is not connected.
fn missing_connection(
    entry: &TransferEntry,
    files: &Entity<HostFiles>,
    cx: &App,
) -> Option<(HostId, FilesState)> {
    let files = files.read(cx);
    let mut states = entry.hosts().map(|host| (host, files.state(host)));
    states.find(|(_, state)| *state != FilesState::Connected)
}

/// The files over a new channel, or those of this device.
async fn open(handle: Option<FilesHandle>) -> Result<Files, FileError> {
    match handle {
        None => Ok(Files::Device),
        Some(handle) => Ok(Files::Host(handle.channel().await?)),
    }
}

async fn follow(
    id: TransferId,
    mut events: TransferEvents,
    transfers: WeakEntity<Transfers>,
    cx: &mut AsyncWindowContext,
) -> gpui_kit::Result<()> {
    while let Some(event) = events.next().await {
        transfers.update_in(cx, |transfers, window, cx| {
            transfers.handle_event(id, event, window, cx);
        })?;
    }
    Ok(())
}
