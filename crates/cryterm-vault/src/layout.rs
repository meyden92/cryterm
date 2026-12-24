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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Above,
    Below,
}

impl Side {
    fn axis(self) -> SplitAxis {
        match self {
            Self::Left | Self::Right => SplitAxis::Horizontal,
            Self::Above | Self::Below => SplitAxis::Vertical,
        }
    }

    fn is_before(self) -> bool {
        matches!(self, Self::Left | Self::Above)
    }
}

impl<T> Layout<T> {
    pub fn map<U>(self, mut change: impl FnMut(T) -> U) -> Layout<U> {
        self.map_with(&mut change)
    }

    fn map_with<U>(self, change: &mut impl FnMut(T) -> U) -> Layout<U> {
        match self {
            Self::Terminal(terminal) => Layout::Terminal(change(terminal)),
            Self::Split { axis, parts } => Layout::Split {
                axis,
                parts: parts
                    .into_iter()
                    .map(|part| LayoutPart {
                        share: part.share,
                        layout: part.layout.map_with(change),
                    })
                    .collect(),
            },
        }
    }

    pub fn without(self, mut is_gone: impl FnMut(&T) -> bool) -> Option<Self> {
        self.without_with(&mut is_gone)
    }

    fn without_with(self, is_gone: &mut impl FnMut(&T) -> bool) -> Option<Self> {
        match self {
            Self::Terminal(terminal) => (!is_gone(&terminal)).then_some(Self::Terminal(terminal)),
            Self::Split { axis, parts } => {
                let parts = parts.into_iter().filter_map(|part| {
                    let layout = part.layout.without_with(is_gone)?;
                    Some(LayoutPart {
                        share: part.share,
                        layout,
                    })
                });
                split(axis, parts.collect())
            }
        }
    }

    pub fn insert(&mut self, mut beside: impl FnMut(&T) -> bool, side: Side, new: Self) {
        self.insert_with(&mut beside, side, &mut Some(new));
    }

    fn insert_with(
        &mut self,
        beside: &mut impl FnMut(&T) -> bool,
        side: Side,
        new: &mut Option<Self>,
    ) {
        match self {
            Self::Terminal(terminal) => {
                if beside(terminal)
                    && let Some(new) = new.take()
                {
                    let placeholder = Self::Split {
                        axis: side.axis(),
                        parts: Vec::new(),
                    };
                    let old = std::mem::replace(self, placeholder);
                    let layouts = if side.is_before() {
                        [new, old]
                    } else {
                        [old, new]
                    };
                    let parts = layouts.map(|layout| LayoutPart { share: 500, layout });
                    if let Some(both) = split(side.axis(), parts.into()) {
                        *self = both;
                    }
                }
            }
            Self::Split { axis, parts } => {
                for part in parts.iter_mut() {
                    part.layout.insert_with(beside, side, new);
                }
                if let Some(layout) = split(*axis, std::mem::take(parts)) {
                    *self = layout;
                }
            }
        }
    }
}

/// Without a split in one of the same axis, and with shares of 1000 together.
fn split<T>(axis: SplitAxis, parts: Vec<LayoutPart<T>>) -> Option<Layout<T>> {
    let mut flat = Vec::new();
    for LayoutPart { share, layout } in parts {
        match layout {
            Layout::Split { axis: inner, parts } if inner == axis => {
                flat.extend(parts.into_iter().map(|part| {
                    let share = u32::from(share) * u32::from(part.share) / 1000;
                    (share.max(1), part.layout)
                }));
            }
            layout => flat.push((u32::from(share).max(1), layout)),
        }
    }
    if flat.len() < 2 {
        return flat.pop().map(|(_, layout)| layout);
    }
    let total: u32 = flat.iter().map(|(share, _)| share).sum();
    let (mut before, mut end) = (0, 0);
    let parts = flat.into_iter().map(|(share, layout)| {
        end += share;
        let upto = end * 1000 / total;
        let share = (upto - before) as u16;
        before = upto;
        LayoutPart { share, layout }
    });
    Some(Layout::Split {
        axis,
        parts: parts.collect(),
    })
}
