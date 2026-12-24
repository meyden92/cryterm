use futures_util::{Stream, StreamExt as _, stream};

use crate::{FileError, FilePath, Files, Problem, details::Node};

/// How many requests to a Host wait for an answer at the same time. It answers one after
/// the other, so this only saves the time on the way.
const AT_ONCE: usize = 16;

/// Room for more files than any folder has. A hostile Host can also send long names.
const MAX_BYTES: usize = 1 << 30;

/// Does `work` for all these numbers, some at the same time.
///
/// They are numbers and not references, because the compiler could not see otherwise that the
/// whole can go to another thread.
pub(crate) fn each<F: Future>(
    numbers: impl IntoIterator<Item = usize>,
    work: impl FnMut(usize) -> F,
) -> impl Stream<Item = F::Output> {
    stream::iter(numbers).map(work).buffer_unordered(AT_ONCE)
}

/// Everything in a folder, without following a link.
#[derive(Default)]
pub(crate) struct Tree {
    /// Each comes after the one it is in.
    pub(crate) folders: Vec<Node>,
    pub(crate) others: Vec<Node>,
    /// The folders that could not be read.
    pub(crate) problems: Vec<Problem>,
    /// The folders with names that are none.
    pub(crate) incomplete: Vec<FilePath>,
}

impl Tree {
    /// `root` is the first of the folders.
    pub(crate) async fn read(files: &Files, root: Node) -> Self {
        let mut tree = Self::default();
        let mut level = vec![root.clone()];
        let mut bytes = 0;
        // Not one in the other, because a hostile Host can go as deep as it likes.
        while !level.is_empty() {
            let folders = &level;
            let listings = each(0..level.len(), |index| async move {
                let path = &folders[index].path;
                (path.clone(), files.read_folder(path).await)
            });
            let mut listings = Box::pin(listings);
            let mut next = Vec::new();
            while let Some((path, listing)) = listings.next().await {
                match listing {
                    Ok((nodes, skipped)) => {
                        let sizes = nodes.iter().map(|node| node.path.len() + size_of::<Node>());
                        bytes += sizes.sum::<usize>();
                        if bytes > MAX_BYTES {
                            return Self::too_many(root.path);
                        }
                        if skipped > 0 {
                            tree.incomplete.push(path);
                        }
                        for node in nodes {
                            match node.is_folder() {
                                true => next.push(node),
                                false => tree.others.push(node),
                            }
                        }
                    }
                    Err(error) => tree.problems.push(Problem { path, error }),
                }
            }
            drop(listings);
            tree.folders.append(&mut level);
            level = next;
        }
        tree
    }

    /// Nothing of it, because a part would look like everything.
    fn too_many(path: FilePath) -> Self {
        let error = FileError::TooMany;
        Self {
            problems: vec![Problem { path, error }],
            ..Self::default()
        }
    }
}
