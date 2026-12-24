//! Everything that belongs to a transfer. It only knows what is done, so that it can stop at
//! any moment and go on later.

use std::{
    collections::{HashMap, VecDeque},
    ops::Range,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
};

use cryterm_ssh::EntryKind;
use futures_util::{StreamExt as _, stream::FuturesUnordered};
use tokio::sync::mpsc;

use super::{
    TransferEvent,
    exists::{ExistsAnswer, ExistsPrompt},
    file::{Copy, Places, Track, place_number},
    is_the_end,
    measure::Measure,
};
use crate::{
    FileError, FilePath, Files, Problem,
    content::copied,
    details::{Details, Node},
    tree::{Tree, each},
};

/// How many files are copied at the same time.
const FILES_AT_ONCE: usize = 4;

type Events = mpsc::UnboundedSender<TransferEvent>;

pub(super) struct Job {
    target: FilePath,
    sources: Vec<Source>,
    /// Each comes after the one it is in.
    folders: Vec<Folder>,
    files: Vec<File>,
    links: Vec<Link>,
    /// Folders in which the Host has named something that cannot exist.
    incomplete: Vec<FilePath>,
    for_all: Mutex<Option<ExistsAnswer>>,
    places: Places,
    /// Which file goes to a place, by [`place_number`]. `None` if several do.
    comers: Mutex<HashMap<u64, Option<usize>>>,
    measure: Arc<Measure>,
    /// Whether what was read about the sources may be old.
    is_resumed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum State {
    Open,
    Done,
    Failed(FileError),
}

impl State {
    /// Fails if nothing else would work either. Any other error belongs to this one.
    fn after(result: Result<(), FileError>) -> Result<Self, FileError> {
        match result {
            Ok(()) => Ok(Self::Done),
            Err(error) if is_the_end(&error) => Err(error),
            Err(error) => Ok(Self::Failed(error)),
        }
    }

    fn try_again(&mut self) {
        if let Self::Failed(_) = self {
            *self = Self::Open;
        }
    }
}

/// What the user has chosen.
struct Source {
    path: FilePath,
    state: State,
}

struct Folder {
    node: Node,
    /// Which one it is in, unless the user has chosen it.
    parent: Option<usize>,
    target: Option<FilePath>,
    state: State,
    /// Whether everything in it is known.
    is_listed: bool,
    /// Whether it was not there before.
    is_new: AtomicBool,
    /// Whether it has got its final rights and its time.
    is_closed: bool,
}

struct File {
    path: FilePath,
    parent: Option<usize>,
    state: State,
    answer: Option<ExistsAnswer>,
    track: Track,
}

struct Link {
    path: FilePath,
    parent: Option<usize>,
    state: State,
}

/// How far a file got.
enum Outcome {
    Done,
    Skipped,
    /// There is something else.
    Exists(Details),
}

impl Job {
    pub(super) fn new(sources: Vec<FilePath>, target: FilePath) -> Self {
        let sources = sources.into_iter().map(|path| Source {
            path,
            state: State::Open,
        });
        Self {
            target,
            sources: sources.collect(),
            folders: Vec::new(),
            files: Vec::new(),
            links: Vec::new(),
            incomplete: Vec::new(),
            for_all: Mutex::default(),
            places: Places::default(),
            comers: Mutex::default(),
            measure: Arc::default(),
            is_resumed: false,
        }
    }

    pub(super) fn measure(&self) -> Arc<Measure> {
        Arc::clone(&self.measure)
    }

    /// Everything that is not done is open again.
    pub(super) fn try_again(&mut self) {
        self.is_resumed = true;
        let sources = self.sources.iter_mut().map(|it| &mut it.state);
        let folders = self.folders.iter_mut().map(|it| &mut it.state);
        let files = self.files.iter_mut().map(|it| &mut it.state);
        let links = self.links.iter_mut().map(|it| &mut it.state);
        let all = sources.chain(folders).chain(files).chain(links);
        all.for_each(State::try_again);
    }

    pub(super) fn problems(&self) -> Vec<Problem> {
        let sources = self.sources.iter().map(|it| (&it.path, &it.state));
        let folders = self.folders.iter().map(|it| (&it.node.path, &it.state));
        let files = self.files.iter().map(|it| (&it.path, &it.state));
        let links = self.links.iter().map(|it| (&it.path, &it.state));
        let all = sources.chain(folders).chain(files).chain(links);
        let failed = all.filter_map(|(path, state)| match state {
            State::Failed(error) => Some((path, error.clone())),
            State::Open | State::Done => None,
        });
        let incomplete = self.incomplete.iter();
        failed
            .chain(incomplete.map(|path| (path, FileError::InvalidName)))
            .map(|(path, error)| Problem {
                path: path.clone(),
                error,
            })
            .collect()
    }

    /// Stops with an error if nothing more can be copied. Whatever has a problem of its own
    /// is in [`Self::problems`] afterwards.
    pub(super) async fn run(
        &mut self,
        from: &Files,
        to: &Files,
        events: &Events,
    ) -> Result<(), FileError> {
        self.examine(from, to).await?;
        self.count(from).await?;
        self.make_folders(to).await?;
        self.copy_files(from, to, events).await?;
        // Behind all files, so that a Host cannot send a link and then a file that would go
        // where the link leads to.
        self.make_links(from, to).await?;
        self.close_folders(to).await
    }

    /// Finds out what the user has chosen.
    async fn examine(&mut self, from: &Files, to: &Files) -> Result<(), FileError> {
        let (sources, folder) = (&self.sources, &self.target);
        let open = (0..sources.len()).filter(|&index| sources[index].state == State::Open);
        let examined = each(open, |index| async move {
            let path = &sources[index].path;
            (index, examine(from, path, to, folder).await)
        });
        let mut examined: Vec<_> = examined.collect().await;
        // In the order in which they were chosen.
        examined.sort_by_key(|(index, _)| *index);
        for (index, examined) in examined {
            let source = &mut self.sources[index];
            let found = examined.map(|details| {
                let path = source.path.clone();
                match details.kind {
                    EntryKind::Folder => {
                        self.folders.push(Folder::new(Node { path, details }, None));
                    }
                    _ => self.files.push(File::new(Node { path, details }, None)),
                }
            });
            source.state = State::after(found)?;
        }
        Ok(())
    }

    /// Finds everything in the folders.
    async fn count(&mut self, from: &Files) -> Result<(), FileError> {
        for index in 0..self.folders.len() {
            let folder = &self.folders[index];
            if folder.is_listed || folder.state != State::Open {
                continue;
            }
            if self.is_resumed {
                // It could not be read before, and that may have been because of its rights.
                let details = match folder.parent {
                    Some(_) => from.stat(&folder.node.path).await,
                    None => from.stat_behind(&folder.node.path).await,
                };
                let folder = &mut self.folders[index];
                let examined = details.map(|details| folder.node.details = details);
                if let State::Failed(error) = State::after(examined)? {
                    folder.state = State::Failed(error);
                    continue;
                }
            }
            let folder = &self.folders[index];
            let mut tree = Tree::read(from, folder.node.clone()).await;
            if let Some(end) = tree.problems.iter().find(|it| is_the_end(&it.error)) {
                return Err(end.error.clone());
            }
            let mut indexes = HashMap::from([(folder.node.path.clone(), index)]);
            for node in tree.folders.drain(..).skip(1) {
                let parent = node.path.parent().and_then(|path| indexes.get(&path));
                let folder = Folder::new(node.clone(), parent.copied());
                indexes.insert(node.path, self.folders.len());
                self.folders.push(folder);
            }
            for node in tree.others {
                let parent = node.path.parent().and_then(|path| indexes.get(&path));
                let parent = parent.copied();
                match node.details.kind {
                    EntryKind::Link => self.links.push(Link {
                        path: node.path,
                        parent,
                        state: State::Open,
                    }),
                    _ => self.files.push(File::new(node, parent)),
                }
            }
            for index in indexes.into_values() {
                self.folders[index].is_listed = true;
            }
            for Problem { path, error } in tree.problems {
                let folder = self.folders.iter_mut().rev();
                let folder = folder.into_iter().find(|it| it.node.path == path);
                if let Some(folder) = folder {
                    folder.is_listed = false;
                    folder.state = State::Failed(error);
                }
            }
            self.incomplete.append(&mut tree.incomplete);
        }
        let bytes = self.files.iter().filter(|file| !file.is_skipped());
        let (files, bytes) = bytes.fold((0, 0), |(files, bytes), file| {
            (files + 1, bytes + file.track.details().size)
        });
        self.measure.count(Some((files + self.links.len(), bytes)));
        Ok(())
    }

    /// Makes those that are missing and checks that the others are real ones.
    async fn make_folders(&mut self, to: &Files) -> Result<(), FileError> {
        let is_needed = self.needed_folders();
        let mut end = Ok(());
        let mut next = 0;
        while next < self.folders.len() {
            let group = self.independent_folders(next);
            next = group.end;
            let this = &*self;
            let ready = group.filter(|&index| {
                is_needed[index] && this.folder_for(this.folders[index].parent).is_some()
            });
            let made = each(ready, |index| async move {
                let folder = &this.folders[index];
                let made = match this.folder_for(folder.parent) {
                    Some(parent) => folder.make(parent, to).await,
                    None => Err(FileError::NotFound),
                };
                (index, made)
            });
            let made: Vec<_> = made.collect().await;
            for (index, made) in made {
                let folder = &mut self.folders[index];
                let made = made.map(|target| {
                    folder.target = Some(target);
                    folder.is_closed = false;
                });
                match State::after(made) {
                    Ok(state) => folder.state = state,
                    Err(error) => end = Err(error),
                }
            }
            end.clone()?;
        }
        Ok(())
    }

    /// Those that are not made yet, and those in which something is missing.
    fn needed_folders(&self) -> Vec<bool> {
        let mut is_needed: Vec<_> = self
            .folders
            .iter()
            .map(|it| it.state == State::Open)
            .collect();
        let files = self.files.iter().map(|it| (it.parent, &it.state));
        let links = self.links.iter().map(|it| (it.parent, &it.state));
        for (parent, state) in files.chain(links) {
            if let (Some(parent), State::Open) = (parent, state) {
                is_needed[parent] = true;
            }
        }
        for (index, folder) in self.folders.iter().enumerate().rev() {
            if let (Some(parent), true) = (folder.parent, is_needed[index]) {
                is_needed[parent] = true;
            }
        }
        is_needed
    }

    /// The longest row of folders of which none is in another.
    fn independent_folders(&self, first: usize) -> Range<usize> {
        let is_within = |folder: &Folder| folder.parent.is_some_and(|parent| parent >= first);
        let length = self.folders[first..].iter().position(is_within);
        first..length.map_or(self.folders.len(), |length| first + length)
    }

    async fn copy_files(
        &mut self,
        from: &Files,
        to: &Files,
        events: &Events,
    ) -> Result<(), FileError> {
        let is_open = |index: &usize| {
            let file = &self.files[*index];
            file.state == State::Open && self.folder_for(file.parent).is_some()
        };
        let mut waiting: VecDeque<_> = (0..self.files.len()).filter(is_open).collect();
        let mut asking: VecDeque<(usize, Details)> = VecDeque::new();
        let mut states = Vec::new();
        let mut answers: HashMap<usize, ExistsAnswer> = HashMap::new();
        let this = &*self;
        let mut running = FuturesUnordered::new();
        let mut question = None;
        let ended = loop {
            while running.len() < FILES_AT_ONCE
                && let Some(index) = waiting.pop_front()
            {
                let answer = answers.get(&index).copied();
                running.push(async move { (index, this.copy_file(index, answer, from, to).await) });
            }
            if question.is_none()
                && let Some((index, there)) = asking.pop_front()
            {
                question = Some(Box::pin(this.ask(index, there, from, to, events)));
            }
            let is_asking = question.is_some();
            if !is_asking && running.is_empty() {
                break Ok(());
            }
            this.measure.wait_for_answer(running.is_empty());
            let answered = async {
                match &mut question {
                    Some(question) => question.await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                Some((index, outcome)) = running.next() => match outcome {
                    Ok(Outcome::Done) => states.push((index, State::Done)),
                    Ok(Outcome::Skipped) => {
                        answers.insert(index, ExistsAnswer::Skip);
                        states.push((index, State::Done));
                    }
                    Ok(Outcome::Exists(there)) => {
                        answers.remove(&index);
                        asking.push_back((index, there));
                    }
                    Err(error) if is_the_end(&error) => break Err(error),
                    Err(error) => states.push((index, State::Failed(error))),
                },
                (index, answer) = answered => {
                    question = None;
                    match answer {
                        Ok(answer) => {
                            answers.insert(index, answer);
                            waiting.push_front(index);
                        }
                        Err(error) if is_the_end(&error) => break Err(error),
                        Err(error) => states.push((index, State::Failed(error))),
                    }
                }
            }
        };
        drop(question);
        drop(running);
        for (index, state) in states {
            self.files[index].state = state;
        }
        for (index, answer) in answers {
            self.files[index].answer = Some(answer);
        }
        ended
    }

    async fn copy_file(
        &self,
        index: usize,
        answer: Option<ExistsAnswer>,
        from: &Files,
        to: &Files,
    ) -> Result<Outcome, FileError> {
        let file = &self.files[index];
        let copy = self.copy(file, from, to);
        self.measure.begin(index, file.path.name_text());
        let outcome = self.try_to_copy(index, answer, &copy).await;
        self.measure.end_one(index);
        match &outcome {
            Ok(Outcome::Done) => self.measure.done(),
            Ok(Outcome::Skipped) => {
                copy.discard().await?;
                self.measure.leave_out(file.track.details().size);
            }
            // A copy that is whole already waits for the answer.
            Ok(Outcome::Exists(_)) => {}
            Err(error) if is_the_end(error) => {}
            Err(_) => copy.discard().await?,
        }
        outcome
    }

    async fn try_to_copy(
        &self,
        index: usize,
        mut answer: Option<ExistsAnswer>,
        copy: &Copy<'_>,
    ) -> Result<Outcome, FileError> {
        let Copy { from, to, .. } = copy;
        let file = &self.files[index];
        if self.is_resumed {
            let details = match file.parent {
                Some(_) => from.stat(&file.path).await?,
                None => from.stat_behind(&file.path).await?,
            };
            let before = file.track.details();
            file.track.set_details(details);
            self.measure.correct_total(before.size, details.size);
        }
        if file.track.details().kind != EntryKind::File {
            return Err(FileError::Unsupported);
        }
        if copy.has_arrived().await? {
            return Ok(Outcome::Done);
        }
        let folder = self.folder_for(file.parent);
        let folder = folder.ok_or(FileError::NotFound)?;
        let name = file.path.name()?;
        let target = folder.child(&name)?;
        self.comes_to(index, &target);
        if answer.is_none() {
            // Nothing can be in the way in a folder that was not there before. If it is,
            // the copy cannot get its name, which is soon enough.
            let is_new = file
                .parent
                .is_some_and(|parent| self.folders[parent].is_new.load(Relaxed));
            let there = match is_new {
                true => None,
                false => to.exists(&target).await?,
            };
            let there = match there {
                Some(there) => there,
                None if copy.create(&target).await? => return Ok(Outcome::Done),
                None => to.stat(&target).await?,
            };
            self.check_replaceable(file, &there, &target, from, to)
                .await?;
            if there.kind == EntryKind::Link && !self.comes_to(index, &to.resolve(&target).await?) {
                // Another file goes to where the link leads.
                self.comers().insert(place_number(&target), None);
            }
            answer = self.answer_for_all(index, &target);
            if answer.is_none() {
                return Ok(Outcome::Exists(there));
            }
        }
        match answer {
            Some(ExistsAnswer::Replace) => {
                // The answer may be older than what is there.
                if let Some(there) = to.exists(&target).await? {
                    self.check_replaceable(file, &there, &target, from, to)
                        .await?;
                }
                copy.replace(&target).await?;
            }
            Some(ExistsAnswer::KeepBoth) => {
                let numbered = copy.create_numbered(folder, &name).await?;
                self.comes_to(index, &numbered);
            }
            Some(ExistsAnswer::Skip) | None => return Ok(Outcome::Skipped),
        }
        Ok(Outcome::Done)
    }

    /// Fails if a file can never take the place of what is there, so that nobody is asked.
    async fn check_replaceable(
        &self,
        file: &File,
        there: &Details,
        target: &FilePath,
        from: &Files,
        to: &Files,
    ) -> Result<(), FileError> {
        match there.kind {
            EntryKind::File => return Ok(()),
            EntryKind::Link => {}
            EntryKind::Folder | EntryKind::Other => return Err(FileError::AlreadyExists),
        }
        match to.stat_behind(target).await {
            Ok(behind) if behind.kind == EntryKind::File => {}
            Ok(_) | Err(FileError::NotFound) => return Err(FileError::AlreadyExists),
            Err(error) => return Err(error),
        }
        // The link may be from an earlier copy of the same folder. A Host that sends a file
        // of this name now could write to wherever it wanted.
        let is_foreign = from.is_host() && !from.is_same(to);
        if is_foreign && file.parent.is_some() {
            let folder = to.resolve(&self.target).await?;
            if !to.resolve(target).await?.is_within(&folder) {
                return Err(FileError::AlreadyExists);
            }
        }
        Ok(())
    }

    async fn ask(
        &self,
        index: usize,
        there: Details,
        from: &Files,
        to: &Files,
        events: &Events,
    ) -> (usize, Result<ExistsAnswer, FileError>) {
        let file = &self.files[index];
        let target = async {
            let folder = self.folder_for(file.parent);
            let folder = folder.ok_or(FileError::NotFound)?;
            let path = folder.child(&file.path.name()?)?;
            // Another file of this transfer may have taken its place meanwhile.
            let details = to.exists(&path).await?.unwrap_or(there);
            Ok(Node { path, details })
        };
        let target = match target.await {
            Ok(target) => target,
            Err(error) => return (index, Err(error)),
        };
        // Another answer may have been for this one as well.
        if let Some(answer) = self.answer_for_all(index, &target.path) {
            return (index, Ok(answer));
        }
        let source = Node {
            path: file.path.clone(),
            details: file.track.details(),
        };
        let source = from.entry(source, &from.names().await).await;
        let target = to.entry(target, &to.names().await).await;
        let (prompt, answer) = ExistsPrompt::new(source, target);
        // If nobody listens, nobody answers either.
        let _ = events.send(TransferEvent::Exists(prompt));
        let (answer, is_for_all) = answer.await.unwrap_or((ExistsAnswer::Skip, false));
        if is_for_all {
            *self.for_all.lock().unwrap_or_else(PoisonError::into_inner) = Some(answer);
        }
        (index, Ok(answer))
    }

    /// Such an answer is not for what this transfer has copied itself: two of its files may
    /// have the same name, and then one of them would be lost.
    fn answer_for_all(&self, index: usize, target: &FilePath) -> Option<ExistsAnswer> {
        let answer = *self.for_all.lock().unwrap_or_else(PoisonError::into_inner);
        let is_alone = self.comers().get(&place_number(target)) == Some(&Some(index));
        answer.filter(|answer| is_alone || *answer != ExistsAnswer::Replace)
    }

    /// Whether no other file of this transfer goes there.
    fn comes_to(&self, index: usize, place: &FilePath) -> bool {
        let mut comers = self.comers();
        let comer = comers.entry(place_number(place)).or_insert(Some(index));
        *comer = comer.filter(|it| *it == index);
        comer.is_some()
    }

    fn comers(&self) -> MutexGuard<'_, HashMap<u64, Option<usize>>> {
        self.comers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn make_links(&mut self, from: &Files, to: &Files) -> Result<(), FileError> {
        let this = &*self;
        let open = (0..this.links.len()).filter(|&index| {
            let link = &this.links[index];
            link.state == State::Open && this.folder_for(link.parent).is_some()
        });
        let made = each(open, |index| async move {
            let link = &this.links[index];
            let made = match this.folder_for(link.parent) {
                Some(folder) => link.make(folder, from, to).await,
                None => Err(FileError::NotFound),
            };
            (index, made)
        });
        let made: Vec<_> = made.collect().await;
        for (index, made) in made {
            let state = State::after(made)?;
            if state == State::Done {
                self.measure.done();
            }
            self.links[index].state = state;
        }
        Ok(())
    }

    /// Gives the new folders their rights and their times, which change with everything that
    /// comes into them.
    async fn close_folders(&mut self, to: &Files) -> Result<(), FileError> {
        let is_open = |folder: &Folder| {
            folder.is_new.load(Relaxed) && !folder.is_closed && folder.state == State::Done
        };
        // Without these, nobody gets to what is in it, so they come last and from the inside.
        let is_locked = |folder: &Folder| {
            let mode = folder.node.details.mode;
            mode.is_some_and(|mode| mode & 0o700 != 0o700)
        };
        let open = self.folders.iter().filter(|folder| is_open(folder));
        let (locked, unlocked): (Vec<_>, Vec<_>) = open.partition(|folder| is_locked(folder));
        let unlocked = &unlocked;
        let closed = each(0..unlocked.len(), |index| unlocked[index].close(to));
        let closed: Vec<_> = closed.collect().await;
        closed.into_iter().collect::<Result<(), _>>()?;
        for folder in locked.into_iter().rev() {
            folder.close(to).await?;
        }
        for folder in &mut self.folders {
            folder.is_closed = true;
        }
        Ok(())
    }

    /// Where something goes that is in this folder, or `None` if it could not be made.
    fn folder_for(&self, parent: Option<usize>) -> Option<&FilePath> {
        let Some(parent) = parent else {
            return Some(&self.target);
        };
        let folder = &self.folders[parent];
        folder
            .target
            .as_ref()
            .filter(|_| folder.state == State::Done)
    }

    fn copy<'a>(&'a self, file: &'a File, from: &'a Files, to: &'a Files) -> Copy<'a> {
        Copy {
            from,
            source: &file.path,
            to,
            track: &file.track,
            places: &self.places,
            measure: &self.measure,
        }
    }

    /// Removes everything that is half done.
    pub(super) async fn remove_parts(&self, to: &Files) {
        let removed = each(0..self.files.len(), |index| async move {
            // Nothing is read for that.
            let removed = self.copy(&self.files[index], to, to).discard().await;
            if let Err(error) = removed {
                tracing::warn!(?error, "half a file could not be removed");
            }
        });
        removed.collect::<()>().await;
    }
}

/// What there is at `source`, also behind a link, unless it would be copied into itself or
/// to where it is.
async fn examine(
    from: &Files,
    source: &FilePath,
    to: &Files,
    folder: &FilePath,
) -> Result<Details, FileError> {
    let details = from.stat_behind(source).await?;
    if let EntryKind::Link | EntryKind::Other = details.kind {
        return Err(FileError::Unsupported);
    }
    let target = folder.child(&source.name()?)?;
    if from.is_same(to) {
        let source = from.resolve(source).await?;
        let folder = to.resolve(folder).await?;
        let target = match to.resolve(&target).await {
            Err(FileError::NotFound) => folder.child(&target.name()?)?,
            target => target?,
        };
        if folder.is_within(&source) || target.is_within(&source) {
            return Err(FileError::InvalidName);
        }
    }
    Ok(details)
}

impl Folder {
    fn new(node: Node, parent: Option<usize>) -> Self {
        Self {
            node,
            parent,
            target: None,
            state: State::Open,
            is_listed: false,
            is_new: AtomicBool::new(false),
            is_closed: false,
        }
    }

    /// Returns where it is.
    async fn make(&self, parent: &FilePath, to: &Files) -> Result<FilePath, FileError> {
        let target = parent.child(&self.node.path.name()?)?;
        match to.make_folder(&target).await {
            // Before anything else that may fail.
            Ok(()) => self.is_new.store(true, Relaxed),
            Err(FileError::AlreadyExists) => {
                // Behind a link, it could be anywhere.
                if to.stat(&target).await?.kind != EntryKind::Folder {
                    return Err(FileError::AlreadyExists);
                }
            }
            Err(error) => return Err(error),
        }
        if self.is_new.load(Relaxed) {
            // The rights it has in the end might keep the files out that go into it.
            let mode = self.node.details.mode.map(|mode| mode | 0o700);
            to.make_like(&target, copied(mode, None)).await?;
        }
        Ok(target)
    }

    async fn close(&self, to: &Files) -> Result<(), FileError> {
        let Details { mode, modified, .. } = self.node.details;
        match &self.target {
            Some(target) => to.make_like(target, copied(mode, modified)).await,
            None => Ok(()),
        }
    }
}

impl File {
    fn new(node: Node, parent: Option<usize>) -> Self {
        Self {
            path: node.path,
            parent,
            state: State::Open,
            answer: None,
            track: Track::new(node.details),
        }
    }

    fn is_skipped(&self) -> bool {
        self.state == State::Done && self.answer == Some(ExistsAnswer::Skip)
    }
}

impl Link {
    async fn make(&self, folder: &FilePath, from: &Files, to: &Files) -> Result<(), FileError> {
        let leads_to = from.read_link(&self.path).await?;
        // Windows logs in there with the name and the password of the user as soon as
        // anything looks at the link.
        let is_of_network = matches!(leads_to[..], [b'/' | b'\\', b'/' | b'\\', ..]);
        if cfg!(windows) && is_of_network && from.is_host() && !to.is_host() {
            return Err(FileError::NotAllowed);
        }
        let leads_to_folder = from.leads_to_folder(&self.path).await;
        let target = folder.child(&self.path.name()?)?;
        match to
            .make_link(&target, leads_to.clone(), leads_to_folder)
            .await
        {
            Err(FileError::AlreadyExists)
                if to.stat(&target).await?.kind == EntryKind::Link
                    && to.read_link(&target).await? == leads_to =>
            {
                Ok(())
            }
            made => made,
        }
    }
}
