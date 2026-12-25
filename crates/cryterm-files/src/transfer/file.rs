//! The way of a single file.

use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash as _, Hasher as _},
    sync::{Mutex, MutexGuard, PoisonError},
    time::{SystemTime, UNIX_EPOCH},
};

use cryterm_ssh::{Change, EntryKind, WriteStart};
use unicode_normalization::UnicodeNormalization as _;

use super::{exists::numbered, is_the_end, measure::Measure};
use crate::{
    FileError, FilePath, Files,
    content::{Reader, Writer, copied, pour},
    details::Details,
};

/// What is known about a file that is being copied, also after its transfer has stopped.
pub(crate) struct Track(Mutex<Tracked>);

struct Tracked {
    /// Of the source.
    details: Details,
    begun: Option<Begun>,
    /// How much of it the [`Measure`] counts.
    copied: u64,
}

/// Before anything is known about the source.
impl Default for Track {
    fn default() -> Self {
        Self::new(Details {
            kind: EntryKind::File,
            size: 0,
            modified: None,
            mode: None,
            owner: None,
            is_hidden: false,
        })
    }
}

/// A file that is not whole yet, or does not have its name yet.
#[derive(Clone)]
struct Begun {
    part: FilePath,
    /// The size and the time of the source at the beginning. If they differ now, the rest
    /// would belong to another file.
    size: u64,
    modified: Option<SystemTime>,
    /// Up to there, it has no gaps.
    confirmed: u64,
    is_replacement: bool,
    /// Where it was about to go. If the connection breaks then, it may be there.
    going_to: Option<FilePath>,
}

impl Track {
    pub(super) fn new(details: Details) -> Self {
        Self(Mutex::new(Tracked {
            details,
            begun: None,
            copied: 0,
        }))
    }

    pub(super) fn details(&self) -> Details {
        self.get().details
    }

    pub(super) fn set_details(&self, details: Details) {
        self.get().details = details;
    }

    /// For another try, whose [`Measure`] counts from the beginning.
    pub(super) fn again(&self, details: Details) {
        let mut track = self.get();
        (track.details, track.copied) = (details, 0);
    }

    fn begun(&self) -> Option<Begun> {
        self.get().begun.clone()
    }

    fn get(&self) -> MutexGuard<'_, Tracked> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Lets only one file at a time go to a name. Checking that a name is free and taking it are
/// two steps on this device and on some Hosts, and some take `README` and `readme` for the
/// same.
#[derive(Default)]
pub(super) struct Places([tokio::sync::Mutex<()>; 16]);

impl Places {
    fn of(&self, path: &FilePath) -> &tokio::sync::Mutex<()> {
        &self.0[place_number(path) as usize % self.0.len()]
    }
}

/// Paths that any system may take for the same have the same number.
pub(super) fn place_number(path: &FilePath) -> u64 {
    let text = path.text().nfd().collect::<String>().to_lowercase();
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

pub(super) struct Copy<'a> {
    pub(super) from: &'a Files,
    pub(super) source: &'a FilePath,
    pub(super) to: &'a Files,
    pub(super) track: &'a Track,
    pub(super) places: &'a Places,
    pub(super) measure: &'a Measure,
}

impl Copy<'_> {
    /// Whether the file had reached its name when the connection broke.
    pub(super) async fn has_arrived(&self) -> Result<bool, FileError> {
        let Some(Begun {
            part,
            going_to: Some(target),
            ..
        }) = self.track.begun()
        else {
            return Ok(false);
        };
        if self.to.exists(&part).await?.is_some() {
            return Ok(false);
        }
        let source = self.track.details();
        let has_arrived = self.to.exists(&target).await?.is_some_and(|there| {
            there.kind == EntryKind::File
                && there.size == source.size
                && seconds(there.modified) == seconds(source.modified)
        });
        if has_arrived {
            self.set_copied(source.size);
            self.track.get().begun = None;
        }
        Ok(has_arrived)
    }

    /// False if the name is taken. The copy is kept for another one then.
    pub(super) async fn create(&self, target: &FilePath) -> Result<bool, FileError> {
        let folder = target.parent().ok_or(FileError::Unsupported)?;
        let source = self.track.details();
        let (part, writer, begin) = match self.go_on(&folder, false).await? {
            Some(begun) => begun,
            // Without rights of its own, it gets those that every new file has there.
            None => {
                let start = match source.mode {
                    Some(_) => WriteStart::NewPrivate,
                    None => WriteStart::New,
                };
                self.begin(&folder, start).await?
            }
        };
        self.fill(writer, begin).await?;
        let source = self.track.details();
        self.to
            .make_like(&part, copied(source.mode, source.modified))
            .await?;
        self.settle(&part, target).await
    }

    /// Under the first name with a number that is free. Returns where it is.
    pub(super) async fn create_numbered(
        &self,
        folder: &FilePath,
        name: &[u8],
    ) -> Result<FilePath, FileError> {
        let mut number = 2;
        loop {
            let target = folder.child(&numbered(name, number))?;
            if self.to.exists(&target).await?.is_none() && self.create(&target).await? {
                return Ok(target);
            }
            number += 1;
        }
    }

    /// Whether the name was free.
    async fn settle(&self, part: &FilePath, target: &FilePath) -> Result<bool, FileError> {
        let _place = self.places.of(target).lock().await;
        self.is_going_to(target);
        match self.to.move_to(part, target).await {
            Ok(()) => {
                self.track.get().begun = None;
                Ok(true)
            }
            Err(FileError::AlreadyExists) => {
                if let Some(begun) = &mut self.track.get().begun {
                    begun.going_to = None;
                }
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    fn is_going_to(&self, target: &FilePath) {
        if let Some(begun) = &mut self.track.get().begun {
            begun.going_to = Some(target.clone());
        }
    }

    /// Puts it in the place of the file at `target`, or behind the link there, which keeps
    /// its rights and its owner. Creates it if there is none any more.
    pub(super) async fn replace(&self, target: &FilePath) -> Result<(), FileError> {
        let real = match self.to.resolve(target).await {
            Ok(real) => self.to.exists(&real).await?.map(|old| (real, old)),
            Err(FileError::NotFound) => None,
            Err(error) => return Err(error),
        };
        let Some((real, old)) = real else {
            return match self.create(target).await? {
                true => Ok(()),
                false => Err(FileError::AlreadyExists),
            };
        };
        if old.kind != EntryKind::File {
            return Err(FileError::AlreadyExists);
        }
        if self.from.is_same(self.to) && self.from.resolve(self.source).await? == real {
            return Err(FileError::InvalidName);
        }
        if self.replace_at_once(&real, &old).await? {
            return Ok(());
        }
        // The owner cannot be the same for a new file, or the folder takes no new ones. So
        // the old one gets the new content, and only here somebody could find half of it.
        self.discard().await?;
        // If the new content cannot be read, the old one has to stay.
        let reader = self.open(0).await?;
        let size = self.track.details().size;
        // Two Hosts can be the same computer. If both files are the same one, emptying it
        // would lose everything.
        let may_be_same = self.to.stat(&real).await?.size == size;
        let start = match may_be_same {
            true => WriteStart::At(0),
            false => WriteStart::Over,
        };
        let writer = self.to.write(&real, start).await?;
        self.pour(reader, writer).await?;
        if may_be_same && self.track.get().copied < size {
            // The end is still the old one.
            return Err(FileError::Changed);
        }
        self.to
            .make_like(&real, copied(None, self.track.details().modified))
            .await
    }

    /// False if it is not possible, and then the old file is as it was. Any problem with the
    /// content is an error.
    async fn replace_at_once(&self, real: &FilePath, old: &Details) -> Result<bool, FileError> {
        let Some(folder) = real.parent() else {
            return Ok(false);
        };
        let begun = match self.go_on(&folder, true).await? {
            Some(begun) => Some(begun),
            None => possible(self.begin_replacement(&folder, old).await)?.flatten(),
        };
        let Some((part, writer, begin)) = begun else {
            return Ok(false);
        };
        self.fill(writer.synced(), begin).await?;
        let change = copied(old.mode, self.track.details().modified);
        if possible(self.to.change_copy(&part, change).await)?.is_none() {
            return Ok(false);
        }
        self.is_going_to(real);
        let is_replaced = possible(self.to.replace(&part, real).await)? == Some(true);
        if is_replaced {
            self.track.get().begun = None;
        }
        Ok(is_replaced)
    }

    /// Finds out before anything is copied whether it can replace the old file.
    async fn begin_replacement(
        &self,
        folder: &FilePath,
        old: &Details,
    ) -> Result<Option<(FilePath, Writer, u64)>, FileError> {
        let (part, writer, begin) = self.begin(folder, WriteStart::NewPrivate).await?;
        if old.owner.is_some() && self.to.stat(&part).await?.owner != old.owner {
            let owner = Change {
                owner: old.owner,
                ..Change::default()
            };
            self.to.change(&part, owner).await?;
        }
        // Changes nothing, but fails if the Host does not know how.
        if !self.to.replace(&part, &part).await? {
            return Ok(None);
        }
        if let Some(begun) = &mut self.track.get().begun {
            begun.is_replacement = true;
        }
        Ok(Some((part, writer, begin)))
    }

    /// Opens what is there from before, if it can be completed.
    async fn go_on(
        &self,
        folder: &FilePath,
        is_replacement: bool,
    ) -> Result<Option<(FilePath, Writer, u64)>, FileError> {
        let Some(begun) = self.track.begun() else {
            return Ok(None);
        };
        let source = self.track.details();
        let is_usable = begun.part.parent().as_ref() == Some(folder)
            && begun.is_replacement == is_replacement
            // Without a time, nobody knows whether it is still the same file.
            && source.modified.is_some()
            && (begun.size, begun.modified) == (source.size, source.modified);
        if is_usable
            && let Some(part) = self.to.exists(&begun.part).await?
            && part.kind == EntryKind::File
            && part.size <= source.size
        {
            let begin = part.size.min(begun.confirmed);
            let start = WriteStart::At(begin);
            if let Some(writer) = possible(self.to.write(&begun.part, start).await)? {
                self.set_copied(begin);
                return Ok(Some((begun.part, writer, begin)));
            }
        }
        self.discard().await?;
        Ok(None)
    }

    async fn begin(
        &self,
        folder: &FilePath,
        start: WriteStart,
    ) -> Result<(FilePath, Writer, u64), FileError> {
        self.discard().await?;
        let part = folder.child(part_name()?.as_bytes())?;
        {
            // Before it is there, so that it is never forgotten.
            let mut track = self.track.get();
            track.begun = Some(Begun {
                part: part.clone(),
                size: track.details.size,
                modified: track.details.modified,
                confirmed: 0,
                is_replacement: false,
                going_to: None,
            });
        }
        let writer = self.to.write(&part, start).await?;
        Ok((part, writer, 0))
    }

    async fn fill(&self, writer: Writer, begin: u64) -> Result<(), FileError> {
        let reader = self.open(begin).await?;
        self.pour(reader, writer).await
    }

    async fn open(&self, begin: u64) -> Result<Reader, FileError> {
        // It may have been some time since the folder was read.
        let (reader, looked) =
            tokio::join!(self.from.read(self.source, begin), self.look_again(begin));
        looked?;
        reader
    }

    async fn pour(&self, reader: Reader, writer: Writer) -> Result<(), FileError> {
        pour(reader, writer, |length, confirmed| {
            self.moved(length, confirmed);
        })
        .await?;
        self.check_unchanged().await?;
        let mut track = self.track.get();
        let copied = track.copied;
        if let Some(begun) = &mut track.begun {
            begun.confirmed = copied;
        }
        Ok(())
    }

    async fn look_again(&self, begin: u64) -> Result<(), FileError> {
        let now = self.from.stat_behind(self.source).await?;
        let mut track = self.track.get();
        let before = track.details;
        if (now.size, now.modified) == (before.size, before.modified) {
            return Ok(());
        }
        if begin > 0 {
            return Err(FileError::Changed);
        }
        (track.details.size, track.details.modified) = (now.size, now.modified);
        if let Some(begun) = &mut track.begun {
            (begun.size, begun.modified) = (now.size, now.modified);
        }
        self.measure.correct_total(before.size, now.size);
        Ok(())
    }

    /// Fails if the copy may have one half of the old content and one of the new. A file that
    /// only grows, such as a log, is as good as any other. But one that was emptied before it
    /// grew may have ended too early for the copy.
    async fn check_unchanged(&self) -> Result<(), FileError> {
        let now = self.from.stat_behind(self.source).await?;
        let before = self.track.details();
        let has_grown = now.size > before.size && self.track.get().copied >= before.size;
        match has_grown || (now.size, now.modified) == (before.size, before.modified) {
            true => Ok(()),
            false => Err(FileError::Changed),
        }
    }

    /// Removes what is half done.
    pub(super) async fn discard(&self) -> Result<(), FileError> {
        let Some(begun) = self.track.begun() else {
            self.set_copied(0);
            return Ok(());
        };
        match self.to.remove_file(&begun.part).await {
            Ok(()) | Err(FileError::NotFound) => {}
            Err(error) if is_the_end(&error) => return Err(error),
            Err(error) => tracing::warn!(?error, "half a file could not be removed"),
        }
        self.track.get().begun = None;
        self.set_copied(0);
        Ok(())
    }

    fn moved(&self, length: u64, confirmed: u64) {
        let mut track = self.track.get();
        track.copied += length;
        if let Some(begun) = &mut track.begun {
            begun.confirmed = confirmed;
        }
        self.measure.moved(length);
    }

    fn set_copied(&self, copied: u64) {
        let mut track = self.track.get();
        self.measure.correct(track.copied, copied);
        track.copied = copied;
    }
}

/// `None` if there may be another way.
fn possible<T>(result: Result<T, FileError>) -> Result<Option<T>, FileError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if is_the_end(&error) => Err(error),
        Err(_) => Ok(None),
    }
}

/// Not all systems keep more of a time.
fn seconds(time: Option<SystemTime>) -> Option<u64> {
    let time = time?.duration_since(UNIX_EPOCH).ok()?;
    Some(time.as_secs())
}

/// Has nothing of the name of the file, so that a long one has space.
fn part_name() -> Result<String, FileError> {
    const LETTERS: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut random = [0; 16];
    getrandom::fill(&mut random).map_err(|_| FileError::Unsupported)?;
    let random = random.map(|byte| char::from(LETTERS[usize::from(byte % 32)]));
    Ok(format!(".cryterm-{}.part", String::from_iter(random)))
}
