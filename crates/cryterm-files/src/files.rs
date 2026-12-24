use std::{collections::HashSet, path::Path, sync::Arc, time::SystemTime};

use cryterm_ssh::{Change, EntryKind, Names, RemoteFileError, RemoteFiles, RemotePath, WriteStart};
use futures_util::{StreamExt as _, stream};

use crate::{
    FileError, FilePath, Problem,
    details::{Details, Node},
    device::{self, apart},
    tree::{AT_ONCE, Tree},
};

/// The files of this device or of a Host.
#[derive(Clone)]
pub enum Files {
    Device,
    Host(RemoteFiles),
}

/// Something in a folder, for the screen.
#[derive(Clone, Debug)]
pub struct Entry {
    pub path: FilePath,
    /// For the screen only.
    pub name: String,
    pub kind: EntryKind,
    /// Whether a link leads to a folder.
    pub leads_to_folder: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub mode: Option<u32>,
    /// The name of the user, or else the number.
    pub owner: Option<String>,
    pub group: Option<String>,
}

pub struct FolderContents {
    pub entries: Vec<Entry>,
    /// Counts names that are none, such as `../x`.
    pub skipped: usize,
}

/// How to change the rights of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModeChange {
    /// These bits get the values of `bits`, all others stay.
    pub mask: u32,
    pub bits: u32,
    /// Also everything in a folder. There, only files that somebody can execute already
    /// become executable.
    pub with_contents: bool,
}

const EXECUTE: u32 = 0o111;

impl ModeChange {
    /// What becomes of `mode` for something in a folder that is changed with its contents.
    fn applied_within(self, mode: u32, kind: EntryKind) -> u32 {
        let can_be_executed = kind == EntryKind::Folder || mode & EXECUTE != 0;
        let mask = match can_be_executed {
            true => self.mask,
            false => self.mask & !EXECUTE,
        };
        Self { mask, ..self }.applied(mode)
    }

    fn applied(self, mode: u32) -> u32 {
        mode & !self.mask | self.bits & self.mask
    }
}

impl Files {
    pub async fn list(&self, folder: &FilePath) -> Result<FolderContents, FileError> {
        let (nodes, skipped) = self.read_folder(folder).await?;
        let names = self.names().await;
        let entries = stream::iter(nodes)
            .map(async |node| self.entry(node, &names).await)
            .buffered(AT_ONCE);
        Ok(FolderContents {
            entries: entries.collect().await,
            skipped,
        })
    }

    /// Of a link itself.
    pub async fn details(&self, path: &FilePath) -> Result<Entry, FileError> {
        let node = Node {
            path: path.clone(),
            details: self.stat(path).await?,
        };
        Ok(self.entry(node, &self.names().await).await)
    }

    async fn names(&self) -> Names {
        match self {
            Self::Device => device::NAMES.clone(),
            Self::Host(files) => files.names().await,
        }
    }

    async fn entry(&self, node: Node, names: &Names) -> Entry {
        let Node { path, details } = node;
        let (owner, group) = details.owner.unzip();
        let owner = owner.map(|user| {
            let name = names.user(user).map(str::to_owned);
            let name = name.or_else(|| match self {
                Self::Device => device::own_name(user),
                Self::Host(_) => None,
            });
            name.unwrap_or_else(|| user.to_string())
        });
        let group = group.map(|group| match names.group(group) {
            Some(name) => name.to_owned(),
            None => group.to_string(),
        });
        Entry {
            name: path.name_text(),
            leads_to_folder: details.kind == EntryKind::Link && self.leads_to_folder(&path).await,
            path,
            kind: details.kind,
            size: details.size,
            modified: details.modified,
            mode: details.mode,
            owner,
            group,
        }
    }

    async fn leads_to_folder(&self, path: &FilePath) -> bool {
        let behind = self.stat_behind(path).await;
        behind.is_ok_and(|details| details.kind == EntryKind::Folder)
    }

    /// What is in a folder, and how many names were left out.
    pub(crate) async fn read_folder(
        &self,
        folder: &FilePath,
    ) -> Result<(Vec<Node>, usize), FileError> {
        match self.place(folder)? {
            Place::Device(folder) => {
                let folder = folder.to_owned();
                let nodes = apart(move || device::list(&folder)).await?;
                Ok((nodes, 0))
            }
            Place::Host(files, folder) => {
                let listing = files.list(folder).await?;
                let nodes = listing.entries.iter().map(|entry| Node {
                    path: FilePath::Host(folder.join(&entry.name)),
                    details: entry.into(),
                });
                Ok((nodes.collect(), listing.skipped))
            }
        }
    }

    /// Of a link itself.
    pub(crate) async fn stat(&self, path: &FilePath) -> Result<Details, FileError> {
        match self.place(path)? {
            Place::Device(path) => {
                let path = path.to_owned();
                apart(move || device::details(&path)).await
            }
            Place::Host(files, path) => Ok((&files.details(path).await?).into()),
        }
    }

    /// Of what a link leads to.
    pub(crate) async fn stat_behind(&self, path: &FilePath) -> Result<Details, FileError> {
        match self.place(path)? {
            Place::Device(path) => {
                let path = path.to_owned();
                apart(move || device::details_behind(&path)).await
            }
            Place::Host(files, path) => Ok((&files.details_behind(path).await?).into()),
        }
    }

    pub async fn create_folder(
        &self,
        folder: &FilePath,
        name: &str,
    ) -> Result<FilePath, FileError> {
        let path = folder.child(name.as_bytes())?;
        match self.place(&path)? {
            Place::Device(path) => {
                let path = path.to_owned();
                apart(move || Ok(std::fs::create_dir(path)?)).await?;
            }
            Place::Host(files, path) => files.create_folder(path).await?,
        }
        Ok(path)
    }

    /// An empty one.
    pub async fn create_file(&self, folder: &FilePath, name: &str) -> Result<FilePath, FileError> {
        let path = folder.child(name.as_bytes())?;
        match self.place(&path)? {
            Place::Device(path) => {
                let path = path.to_owned();
                apart(move || Ok(std::fs::File::create_new(path)?)).await?;
            }
            Place::Host(files, path) => {
                files.write(path, WriteStart::New).await?.finish().await?;
            }
        }
        Ok(path)
    }

    /// Never overwrites anything.
    pub async fn rename(&self, path: &FilePath, name: &str) -> Result<FilePath, FileError> {
        let folder = path.parent().ok_or(FileError::Unsupported)?;
        let to = folder.child(name.as_bytes())?;
        self.move_to(path, &to).await?;
        Ok(to)
    }

    /// Within one disk. Never overwrites anything.
    pub async fn move_into(&self, paths: &[FilePath], folder: &FilePath) -> Vec<Problem> {
        let mut problems = Vec::new();
        for path in paths {
            let moved = async {
                if folder.is_within(path) {
                    return Err(FileError::InvalidName);
                }
                let to = folder.child(&path.name()?)?;
                self.move_to(path, &to).await
            };
            if let Err(error) = moved.await {
                let path = path.clone();
                problems.push(Problem { path, error });
            }
        }
        problems
    }

    /// Never overwrites anything.
    pub(crate) async fn move_to(&self, from: &FilePath, to: &FilePath) -> Result<(), FileError> {
        match (self.place(from)?, self.place(to)?) {
            (Place::Device(from), Place::Device(to)) => {
                let (from, to) = (from.to_owned(), to.to_owned());
                apart(move || device::rename(&from, &to)).await
            }
            (Place::Host(files, from), Place::Host(_, to)) => match files.rename(from, to).await {
                Err(RemoteFileError::AlreadyExists)
                    if differs_only_in_case(files, from, to).await? =>
                {
                    change_case(files, from, to).await
                }
                renamed => Ok(renamed?),
            },
            _ => Err(FileError::Unsupported),
        }
    }

    /// Into the trash of the system on this device, for good on a Host. Never follows a
    /// link.
    pub async fn delete(&self, paths: &[FilePath]) -> Vec<Problem> {
        self.delete_with(paths, device::move_to_trash).await
    }

    /// The same with another trash for this device, so that a test does not fill the one of
    /// the computer that it runs on.
    pub async fn delete_with(
        &self,
        paths: &[FilePath],
        trash: impl Fn(&Path) -> Result<(), FileError> + Send + Sync + 'static,
    ) -> Vec<Problem> {
        let trash = Arc::new(trash);
        let mut problems = Vec::new();
        for path in paths {
            let deleted = match self.place(path) {
                Ok(Place::Device(path)) => {
                    let (path, trash) = (path.to_owned(), Arc::clone(&trash));
                    apart(move || trash(&path)).await
                }
                Ok(Place::Host(..)) => {
                    problems.extend(self.delete_for_good(path).await);
                    continue;
                }
                Err(error) => Err(error),
            };
            if let Err(error) = deleted {
                let path = path.clone();
                problems.push(Problem { path, error });
            }
        }
        problems
    }

    async fn delete_for_good(&self, path: &FilePath) -> Vec<Problem> {
        let problem = |path: &FilePath, error| Problem {
            path: path.clone(),
            error,
        };
        let details = match self.stat(path).await {
            Ok(details) => details,
            Err(error) => return vec![problem(path, error)],
        };
        let root = Node {
            path: path.clone(),
            details,
        };
        let mut tree = match root.is_folder() {
            true => Tree::read(self, root).await,
            false => Tree {
                others: vec![root],
                ..Tree::default()
            },
        };
        let mut problems = tree.problems;
        let mut removals = stream::iter(&tree.others)
            .map(async |node| (&node.path, self.remove(node).await))
            .buffer_unordered(AT_ONCE);
        while let Some((path, removed)) = removals.next().await {
            problems.extend(removed.err().map(|error| problem(path, error)));
        }
        drop(removals);
        // Whatever has a problem stays, and so does the folder it is in, without a problem of
        // its own.
        let mut left: HashSet<_> = problems.iter().filter_map(|it| it.path.parent()).collect();
        left.extend(problems.iter().map(|it| it.path.clone()));
        while let Some(folder) = tree.folders.pop() {
            if !left.contains(&folder.path) {
                match self.remove(&folder).await {
                    Ok(()) => continue,
                    Err(error) => problems.push(problem(&folder.path, error)),
                }
            }
            left.extend(folder.path.parent());
        }
        problems
    }

    async fn remove(&self, node: &Node) -> Result<(), FileError> {
        match self.place(&node.path)? {
            Place::Device(_) => Err(FileError::Unsupported),
            Place::Host(files, path) => {
                let removed = match node.is_folder() {
                    true => files.remove_folder(path).await,
                    false => files.remove_file(path).await,
                };
                Ok(removed?)
            }
        }
    }

    /// Leaves out links.
    pub async fn change_mode(&self, paths: &[FilePath], change: ModeChange) -> Vec<Problem> {
        let mut problems = Vec::new();
        for path in paths {
            let details = match self.stat(path).await {
                Ok(details) => details,
                Err(error) => {
                    let path = path.clone();
                    problems.push(Problem { path, error });
                    continue;
                }
            };
            let root = Node {
                path: path.clone(),
                details,
            };
            let mut tree = match root.is_folder() && change.with_contents {
                true => Tree::read(self, root.clone()).await,
                false => Tree::default(),
            };
            problems.append(&mut tree.problems);
            // The rights of a folder may block the way to what is in it, so it comes after
            // that.
            let mut others = stream::iter(&tree.others)
                .map(|node| self.set_mode(node, ModeChange::applied_within, change))
                .buffer_unordered(AT_ONCE);
            while let Some(problem) = others.next().await {
                problems.extend(problem);
            }
            drop(others);
            for folder in tree.folders.iter().skip(1).rev() {
                let changed = self.set_mode(folder, ModeChange::applied_within, change);
                problems.extend(changed.await);
            }
            problems.extend(
                self.set_mode(&root, |change, mode, _| change.applied(mode), change)
                    .await,
            );
        }
        problems
    }

    async fn set_mode(
        &self,
        node: &Node,
        applied: impl Fn(ModeChange, u32, EntryKind) -> u32,
        change: ModeChange,
    ) -> Option<Problem> {
        let Details { kind, mode, .. } = node.details;
        if kind == EntryKind::Link {
            return None;
        }
        let changed = async {
            let mode = mode.ok_or(FileError::Unsupported)?;
            let new = applied(change, mode, kind);
            if new == mode {
                return Ok(());
            }
            match self.place(&node.path)? {
                Place::Device(path) => {
                    let path = path.to_owned();
                    apart(move || device::change_mode(&path, new)).await
                }
                Place::Host(files, path) => {
                    let mode = Change {
                        mode: Some(new),
                        ..Change::default()
                    };
                    Ok(files.change(path, mode).await?)
                }
            }
        };
        let error = changed.await.err()?;
        let path = node.path.clone();
        Some(Problem { path, error })
    }

    /// Fails if the path belongs to somewhere else.
    pub(crate) fn place<'a>(&'a self, path: &'a FilePath) -> Result<Place<'a>, FileError> {
        match (self, path) {
            (Self::Device, FilePath::Device(path)) => Ok(Place::Device(path)),
            (Self::Host(files), FilePath::Host(path)) => Ok(Place::Host(files, path)),
            _ => Err(FileError::Unsupported),
        }
    }
}

/// A path together with the files it belongs to.
pub(crate) enum Place<'a> {
    Device(&'a Path),
    Host(&'a RemoteFiles, &'a RemotePath),
}

/// Whether `to` is only there because the Host finds `from` by that name as well, as most
/// disks of a Mac do.
async fn differs_only_in_case(
    files: &RemoteFiles,
    from: &RemotePath,
    to: &RemotePath,
) -> Result<bool, FileError> {
    let lower = |path: &RemotePath| String::from_utf8_lossy(path.name()).to_lowercase();
    let Some(folder) = to.parent() else {
        return Ok(false);
    };
    if from == to || from.parent().as_ref() != Some(&folder) || lower(from) != lower(to) {
        return Ok(false);
    }
    let listing = files.list(&folder).await?;
    Ok(listing.entries.iter().all(|entry| entry.name != to.name()))
}

async fn change_case(
    files: &RemoteFiles,
    from: &RemotePath,
    to: &RemotePath,
) -> Result<(), FileError> {
    match files.replace(from, to).await? {
        true => Ok(()),
        false => Err(FileError::Unsupported),
    }
}
