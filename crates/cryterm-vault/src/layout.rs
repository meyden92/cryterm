//! How Terminals share the space they have.

use std::{iter, mem};

use serde::{Deserialize, Serialize};

/// What the shares of all parts add up to.
const WHOLE: u32 = 1000;

/// Terminals and how the space is divided among them.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Layout<T> {
    Terminal(T),
    /// At least two parts, none of them a split along the same axis.
    Split {
        axis: SplitAxis,
        parts: Vec<LayoutPart<T>>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayoutPart<T> {
    /// In thousandths. Those of all parts add up to 1000.
    pub share: u16,
    pub layout: Layout<T>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SplitAxis {
    /// The parts are side by side.
    Horizontal,
    /// The parts are one below the other.
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Above,
    Below,
}

impl<T> Layout<T> {
    /// From left to right and from top to bottom.
    pub fn terminals(&self) -> impl Iterator<Item = &T> {
        let mut left = vec![self];
        iter::from_fn(move || {
            loop {
                match left.pop()? {
                    Self::Terminal(terminal) => return Some(terminal),
                    Self::Split { parts, .. } => {
                        left.extend(parts.iter().rev().map(|part| &part.layout));
                    }
                }
            }
        })
    }

    pub(crate) fn for_each_mut(&mut self, change: &mut impl FnMut(&mut T)) {
        match self {
            Self::Terminal(terminal) => change(terminal),
            Self::Split { parts, .. } => {
                for part in parts {
                    part.layout.for_each_mut(change);
                }
            }
        }
    }

    pub fn map<U>(self, mut map: impl FnMut(T) -> U) -> Layout<U> {
        self.map_with(&mut map)
    }

    fn map_with<U>(self, map: &mut impl FnMut(T) -> U) -> Layout<U> {
        match self {
            Self::Terminal(terminal) => Layout::Terminal(map(terminal)),
            Self::Split { axis, parts } => Layout::Split {
                axis,
                parts: parts
                    .into_iter()
                    .map(|part| LayoutPart {
                        share: part.share,
                        layout: part.layout.map_with(map),
                    })
                    .collect(),
            },
        }
    }

    /// `None` when nothing is left.
    pub fn without(self, mut is_gone: impl FnMut(&T) -> bool) -> Option<Self> {
        self.without_these(&mut is_gone)
    }

    fn without_these(self, is_gone: &mut impl FnMut(&T) -> bool) -> Option<Self> {
        match self {
            Self::Terminal(terminal) => (!is_gone(&terminal)).then_some(Self::Terminal(terminal)),
            Self::Split { axis, parts } => {
                let left = parts.into_iter().filter_map(|part| {
                    Some(LayoutPart {
                        share: part.share,
                        layout: part.layout.without_these(is_gone)?,
                    })
                });
                Self::divided(axis, left.collect())
            }
        }
    }

    /// Halves the first terminal that is meant and puts `new` on this side of it.
    pub fn insert(&mut self, mut beside: impl FnMut(&T) -> bool, side: Side, new: Self) {
        self.insert_once(&mut beside, side, &mut Some(new));
    }

    fn insert_once(
        &mut self,
        beside: &mut impl FnMut(&T) -> bool,
        side: Side,
        new: &mut Option<Self>,
    ) {
        let (axis, parts) = match self {
            Self::Terminal(terminal) => {
                let Some(new) = new.take_if(|_| beside(terminal)) else {
                    return;
                };
                let axis = match side {
                    Side::Left | Side::Right => SplitAxis::Horizontal,
                    Side::Above | Side::Below => SplitAxis::Vertical,
                };
                let old = self.take();
                let halves = match side {
                    Side::Left | Side::Above => [new, old],
                    Side::Right | Side::Below => [old, new],
                };
                let halves = halves.map(|layout| LayoutPart { share: 500, layout });
                (axis, halves.into())
            }
            Self::Split { axis, parts } => {
                for part in &mut *parts {
                    part.layout.insert_once(beside, side, new);
                }
                if new.is_some() {
                    return;
                }
                (*axis, mem::take(parts))
            }
        };
        *self = Self::divided(axis, parts).expect("nothing was taken out");
    }

    fn take(&mut self) -> Self {
        let nothing = Self::Split {
            axis: SplitAxis::Horizontal,
            parts: Vec::new(),
        };
        mem::replace(self, nothing)
    }

    /// Divides everything among the parts in the ratio of their shares. Those that are
    /// divided along the same axis give theirs to what is in them. `None` without any part.
    fn divided(axis: SplitAxis, mut parts: Vec<LayoutPart<T>>) -> Option<Self> {
        if parts.len() < 2 {
            return parts.pop().map(|part| part.layout);
        }
        let mut flat = Vec::with_capacity(parts.len());
        for LayoutPart { share, layout } in parts {
            let share = u32::from(share);
            match layout {
                Self::Split {
                    axis: inner,
                    parts: inside,
                } if inner == axis => {
                    let inside = inside.into_iter();
                    flat.extend(inside.map(|part| (share * u32::from(part.share), part.layout)));
                }
                layout => flat.push((share * WHOLE, layout)),
            }
        }
        let sum: u64 = flat.iter().map(|(share, _)| u64::from(*share)).sum();
        // Rounds the borders and not the shares, which would not add up any more.
        let (mut before, mut border) = (0, 0);
        let parts = flat.into_iter().map(|(share, layout)| {
            before += u64::from(share);
            let next = (before * u64::from(WHOLE) + sum / 2) / sum.max(1);
            let share = (next - border) as u16;
            border = next;
            LayoutPart { share, layout }
        });
        Some(Self::Split {
            axis,
            parts: parts.collect(),
        })
    }
}
