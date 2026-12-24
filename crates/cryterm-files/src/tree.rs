use futures_util::{StreamExt as _, stream};

use crate::{Files, Problem, details::Node};

/// How many requests to a Host wait for an answer at the same time. It answers one after
/// the other, so this only saves the time on the way.
pub(crate) const AT_ONCE: usize = 16;

/// Everything in a folder, without following a link.
#[derive(Default)]
pub(crate) struct Tree {
    /// Each comes after the one it is in.
    pub(crate) folders: Vec<Node>,
    pub(crate) others: Vec<Node>,
    /// The folders that could not be read.
    pub(crate) problems: Vec<Problem>,
}

impl Tree {
    /// `root` is the first of the folders.
    pub(crate) async fn read(files: &Files, root: Node) -> Self {
        let mut tree = Self::default();
        let mut level = vec![root];
        // Not one in the other, because a hostile Host can go as deep as it likes.
        while !level.is_empty() {
            let listings = stream::iter(&level).map(async |folder| {
                let listing = files.read_folder(&folder.path).await;
                (folder.path.clone(), listing)
            });
            let mut listings = listings.buffered(AT_ONCE);
            let mut next = Vec::new();
            while let Some((path, listing)) = listings.next().await {
                match listing {
                    Ok((nodes, _)) => {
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
}
