//! Where the terminals of a tab lie in it.

use cryterm_vault::{Layout, LayoutPart, Side, SplitAxis};
use gpui_kit::{Along, Axis, Bounds, Pixels, Point, Size, px, size};

/// No split makes a terminal smaller. Only a small window does.
pub(crate) const MIN_SIZE: Size<Pixels> = size(px(200.), px(100.));

pub(crate) fn axis(axis: SplitAxis) -> Axis {
    match axis {
        SplitAxis::Horizontal => Axis::Horizontal,
        SplitAxis::Vertical => Axis::Vertical,
    }
}

/// How much of the split each part gets. Shares from elsewhere may be 0 or not add up.
pub(crate) fn fractions<T>(parts: &[LayoutPart<T>]) -> impl Iterator<Item = f32> {
    let shares = parts.iter().map(|part| f32::from(part.share.max(1)));
    let total: f32 = shares.clone().sum();
    shares.map(move |share| share / total)
}

/// The place of every terminal, from left to right and from top to bottom.
pub(crate) fn places<T>(layout: &Layout<T>, area: Bounds<Pixels>) -> Vec<(&T, Bounds<Pixels>)> {
    let (split_axis, parts) = match layout {
        Layout::Terminal(terminal) => return vec![(terminal, area)],
        Layout::Split { axis, parts } => (axis, parts),
    };
    let mut rest = area;
    let places = parts
        .iter()
        .zip(fractions(parts))
        .flat_map(|(part, fraction)| {
            let mut place = rest;
            match split_axis {
                SplitAxis::Horizontal => {
                    place.size.width = area.size.width * fraction;
                    rest.origin.x += place.size.width;
                }
                SplitAxis::Vertical => {
                    place.size.height = area.size.height * fraction;
                    rest.origin.y += place.size.height;
                }
            }
            self::places(&part.layout, place)
        });
    places.collect()
}

/// The half of the area on this side.
pub(crate) fn half(area: Bounds<Pixels>, side: Side) -> Bounds<Pixels> {
    let mut half = area;
    match side {
        Side::Left | Side::Right => half.size.width /= 2.,
        Side::Above | Side::Below => half.size.height /= 2.,
    }
    match side {
        Side::Left | Side::Above => {}
        Side::Right => half.origin.x += half.size.width,
        Side::Below => half.origin.y += half.size.height,
    }
    half
}

/// The side whose edge is nearest in proportion to the area.
pub(crate) fn nearest_side(position: Point<Pixels>, area: Bounds<Pixels>) -> Side {
    let x = (position.x - area.left()) / area.size.width;
    let y = (position.y - area.top()) / area.size.height;
    let distances = [
        (x, Side::Left),
        (1. - x, Side::Right),
        (y, Side::Above),
        (1. - y, Side::Below),
    ];
    let nearest = distances
        .into_iter()
        .min_by(|(a, _), (b, _)| a.total_cmp(b));
    nearest.expect("there are four sides").1
}

/// How long the layout has to be along the axis, so that none of its terminals is
/// smaller than [`MIN_SIZE`].
fn min_length<T>(layout: &Layout<T>, along: Axis) -> Pixels {
    match layout {
        Layout::Terminal(_) => MIN_SIZE.along(along),
        Layout::Split { axis, parts } => {
            let lengths = parts.iter().zip(fractions(parts)).map(|(part, fraction)| {
                let length = min_length(&part.layout, along);
                match self::axis(*axis) == along {
                    true => length / fraction,
                    false => length,
                }
            });
            lengths.fold(px(0.), Pixels::max)
        }
    }
}

pub(crate) fn fits<T>(layout: &Layout<T>, room: Size<Pixels>) -> bool {
    [Axis::Horizontal, Axis::Vertical]
        .iter()
        // The shares are not exact.
        .all(|along| min_length(layout, *along) <= room.along(*along) + px(1.))
}

/// Moves the divider behind the part to this place in the split, which has the
/// length. It stops where a terminal beside it would get too small.
pub(crate) fn move_divider<T>(
    parts: &mut [LayoutPart<T>],
    along: Axis,
    after: usize,
    to: Pixels,
    length: Pixels,
) {
    // The terminal behind the divider may be closed while the user drags it.
    if after + 1 >= parts.len() {
        return;
    }
    let mut ends: Vec<_> = fractions(parts)
        .scan(0., |end, fraction| {
            *end += fraction;
            Some(*end)
        })
        .collect();
    let begin = after.checked_sub(1).map_or(0., |index| ends[index]);
    let shortest = |part: &LayoutPart<T>| min_length(&part.layout, along) / length;
    let lowest = begin + shortest(&parts[after]);
    let highest = ends[after + 1] - shortest(&parts[after + 1]);
    if lowest > highest {
        // The window is too small for that.
        return;
    }
    ends[after] = (to / length).clamp(lowest, highest);
    let mut before = 0;
    for (part, end) in parts.iter_mut().zip(ends) {
        let end = (end * 1000.).round() as u16;
        part.share = end - before;
        before = end;
    }
}

/// The terminal on this side of the one at `from`, at the height of the cursor.
pub(crate) fn neighbour<'a, T>(
    places: &[(&'a T, Bounds<Pixels>)],
    from: Bounds<Pixels>,
    cursor: Point<Pixels>,
    side: Side,
) -> Option<&'a T> {
    let is_at_cursor = |place: &Bounds<Pixels>| match side {
        Side::Left | Side::Right => (place.top()..place.bottom()).contains(&cursor.y),
        Side::Above | Side::Below => (place.left()..place.right()).contains(&cursor.x),
    };
    let distance = |place: &Bounds<Pixels>| match side {
        Side::Left => from.left() - place.right(),
        Side::Right => place.left() - from.right(),
        Side::Above => from.top() - place.bottom(),
        Side::Below => place.top() - from.bottom(),
    };
    let beyond = places.iter().filter(|(_, place)| {
        // Two that touch may overlap by a rounding error.
        is_at_cursor(place) && distance(place) > px(-1.)
    });
    let nearest = beyond.min_by(|(_, a), (_, b)| {
        let (a, b) = (distance(a).as_f32(), distance(b).as_f32());
        a.total_cmp(&b)
    });
    nearest.map(|(terminal, _)| *terminal)
}
