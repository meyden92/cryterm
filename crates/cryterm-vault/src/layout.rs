//! Stands in for the module of #173 until it is merged.

/// Terminals and how a tab is divided among them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Layout<T> {
    Terminal(T),
    Split {
        axis: SplitAxis,
        parts: Vec<LayoutPart<T>>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayoutPart<T> {
    pub share: u16,
    pub layout: Layout<T>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitAxis {
    Horizontal,
    Vertical,
}

impl<T> Layout<T> {
    pub fn terminals(&self) -> impl Iterator<Item = &T> {
        let mut found = Vec::new();
        let mut open = vec![self];
        while let Some(layout) = open.pop() {
            match layout {
                Self::Terminal(terminal) => found.push(terminal),
                Self::Split { parts, .. } => open.extend(parts.iter().rev().map(|it| &it.layout)),
            }
        }
        found.into_iter()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceView {
    Split,
    Focus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkspaceId(pub [u8; 16]);
