//! Writes the lines of a terminal as text that another terminal can show.

use std::fmt::Write;

use alacritty_terminal::{
    grid::{Dimensions, Grid, GridCell},
    index::{Column, Line},
    term::cell::{Cell, Flags},
    vte::ansi::{Color, NamedColor},
};

const MAX_BYTES: usize = 4 * 1024 * 1024;

/// All lines from the oldest to the last one that is not empty, as UTF-8 with
/// the sequences for colors and text attributes. A line that wraps is one line.
///
/// The oldest lines are missing if it would be more than [`MAX_BYTES`].
pub(crate) fn history(grid: &Grid<Cell>) -> Vec<u8> {
    let mut rows = Vec::new();
    let mut length = 0;
    for line in (grid.topmost_line().0..=grid.bottommost_line().0).rev() {
        let row = row(grid, Line(line), rows.is_empty());
        length += row.len();
        if length > MAX_BYTES {
            break;
        }
        // Only the empty rows at the end have nothing, not even a line break.
        if !row.is_empty() {
            rows.push(row);
        }
    }
    rows.reverse();
    rows.concat().into_bytes()
}

/// One row, which neither depends on the style of the one before nor changes
/// that of the next.
fn row(grid: &Grid<Cell>, line: Line, is_last: bool) -> String {
    let row = &grid[line];
    let columns = (0..grid.columns())
        .rev()
        .find(|&column| !row[Column(column)].is_empty())
        .map_or(0, |last| last + 1);
    let mut text = String::new();
    let mut style = Style::default();
    for column in 0..columns {
        let cell = &row[Column(column)];
        // Both only fill the place next to a wide character.
        if cell
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        {
            continue;
        }
        let cell_style = Style::of(cell);
        if cell_style != style {
            style = cell_style;
            style.write(&mut text);
        }
        // A tab stays in the cell it was printed to, and blank ones follow.
        text.push(if cell.c == '\t' { ' ' } else { cell.c });
        text.extend(cell.zerowidth().unwrap_or_default());
    }
    if style != Style::default() {
        text += "\x1b[m";
    }
    let wraps = row[grid.last_column()].flags.contains(Flags::WRAPLINE);
    if !wraps && !is_last {
        text += "\r\n";
    }
    text
}

/// Everything about a cell that a program sets with "select graphic rendition".
#[derive(Clone, Copy, PartialEq)]
struct Style {
    foreground: Color,
    background: Color,
    underline: Option<Color>,
    flags: Flags,
}

impl Default for Style {
    fn default() -> Self {
        Self::of(&Cell::default())
    }
}

impl Style {
    const ATTRIBUTES: [(Flags, &str); 11] = [
        (Flags::BOLD, "1"),
        (Flags::DIM, "2"),
        (Flags::ITALIC, "3"),
        (Flags::UNDERLINE, "4"),
        (Flags::DOUBLE_UNDERLINE, "4:2"),
        (Flags::UNDERCURL, "4:3"),
        (Flags::DOTTED_UNDERLINE, "4:4"),
        (Flags::DASHED_UNDERLINE, "4:5"),
        (Flags::INVERSE, "7"),
        (Flags::HIDDEN, "8"),
        (Flags::STRIKEOUT, "9"),
    ];

    fn of(cell: &Cell) -> Self {
        let attributes = Self::ATTRIBUTES
            .iter()
            .fold(Flags::empty(), |all, (flag, _)| all | *flag);
        Self {
            foreground: cell.fg,
            background: cell.bg,
            underline: cell.underline_color(),
            flags: cell.flags & attributes,
        }
    }

    /// Replaces the style that applies so far.
    fn write(&self, text: &mut String) {
        *text += "\x1b[0";
        for (flag, code) in Self::ATTRIBUTES {
            if self.flags.contains(flag) {
                *text += ";";
                *text += code;
            }
        }
        if self.foreground != Color::Named(NamedColor::Foreground) {
            write_color(text, 38, self.foreground);
        }
        if self.background != Color::Named(NamedColor::Background) {
            write_color(text, 48, self.background);
        }
        if let Some(color) = self.underline {
            write_color(text, 58, color);
        }
        text.push('m');
    }
}

/// A color of the palette stays a number, so that it changes with the palette.
fn write_color(text: &mut String, kind: u8, color: Color) {
    let written = match color {
        Color::Spec(rgb) => write!(text, ";{kind};2;{};{};{}", rgb.r, rgb.g, rgb.b),
        Color::Indexed(index) => write!(text, ";{kind};5;{index}"),
        // The names of the 16 colors are their numbers. 30 to 37 stand for the
        // first half as a foreground, 90 to 97 for the bright one.
        Color::Named(name) => {
            let number = usize::from(kind) - 8 + name as usize;
            write!(
                text,
                ";{}",
                if name as usize >= 8 {
                    number + 52
                } else {
                    number
                }
            )
        }
    };
    written.expect("a string takes everything");
}
