use std::{cell::RefCell, rc::Rc, time::Duration};

use alacritty_terminal::{
    Term,
    event::{Event, EventListener, WindowSize},
    grid::Dimensions,
    index::{Column, Line},
    term::{
        Config, Osc52, TermMode,
        cell::{Cell, Flags},
    },
    vte::ansi::{Color, CursorShape, NamedColor, Processor, Rgb, Timeout},
};

use crate::{
    colors,
    limits::{LimitedTerm, OscLimit},
};

const SCROLLBACK_LINES: usize = 10_000;

/// How many cells the terminal has and how many pixels they cover.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalSize {
    pub columns: u16,
    pub rows: u16,
    pub pixel_width: u16,
    pub pixel_height: u16,
}

impl TerminalSize {
    /// A wide character needs two columns, the cursor a row.
    fn at_least_minimum(self) -> Self {
        Self {
            columns: self.columns.max(2),
            rows: self.rows.max(1),
            ..self
        }
    }
}

impl Dimensions for TerminalSize {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn screen_lines(&self) -> usize {
        self.rows.into()
    }

    fn columns(&self) -> usize {
        self.columns.into()
    }
}

/// What the output of a program asks of the terminal's owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalEvent {
    /// Bytes the program waits for. Send them like input.
    Reply(Vec<u8>),
    /// The new title, or `None` when the program has reset it.
    TitleChanged(Option<String>),
    Bell,
}

/// The state of a terminal: its screen, its history and its modes.
pub struct Terminal {
    term: Term<EventQueue>,
    osc_limit: OscLimit,
    parser: Processor<NoSynchronizedUpdates>,
    events: EventQueue,
    size: TerminalSize,
}

impl Terminal {
    /// Sizes below 2 columns or 1 row are raised to that.
    pub fn new(size: TerminalSize) -> Self {
        let size = size.at_least_minimum();
        let config = Config {
            scrolling_history: SCROLLBACK_LINES,
            osc52: Osc52::Disabled,
            ..Config::default()
        };
        let events = EventQueue::default();
        Self {
            term: Term::new(config, &size, events.clone()),
            osc_limit: OscLimit::default(),
            parser: Processor::new(),
            events,
            size,
        }
    }

    /// Processes output of the program. A character or control sequence may be
    /// split across calls.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<TerminalEvent> {
        let admitted: Vec<u8> = bytes
            .iter()
            .copied()
            .filter(|&byte| self.osc_limit.admits(byte))
            .collect();
        self.parser
            .advance(&mut LimitedTerm(&mut self.term), &admitted);
        let events = self.events.0.take();
        events
            .into_iter()
            .filter_map(|event| self.terminal_event(event))
            .collect()
    }

    fn terminal_event(&self, event: Event) -> Option<TerminalEvent> {
        let reply = |text: String| Some(TerminalEvent::Reply(text.into_bytes()));
        match event {
            Event::PtyWrite(text) => reply(text),
            Event::ColorRequest(index, format) => {
                reply(format(colors::resolve_index(index, self.term.colors())))
            }
            Event::TextAreaSizeRequest(format) => reply(format(WindowSize {
                num_lines: self.size.rows,
                num_cols: self.size.columns,
                cell_width: self.size.pixel_width / self.size.columns,
                cell_height: self.size.pixel_height / self.size.rows,
            })),
            Event::Title(title) => Some(TerminalEvent::TitleChanged(
                (!title.is_empty()).then_some(title),
            )),
            Event::ResetTitle => Some(TerminalEvent::TitleChanged(None)),
            Event::Bell => Some(TerminalEvent::Bell),
            // The program must never reach the clipboard of the user.
            Event::ClipboardStore(..) | Event::ClipboardLoad(..) => None,
            Event::MouseCursorDirty
            | Event::CursorBlinkingChange
            | Event::Wakeup
            | Event::Exit
            | Event::ChildExit(_) => None,
        }
    }

    /// Sizes below 2 columns or 1 row are raised to that.
    pub fn resize(&mut self, size: TerminalSize) {
        self.size = size.at_least_minimum();
        self.term.resize(self.size);
    }

    /// The visible lines, separated by `\n`, without spaces at their ends.
    pub fn screen_text(&self) -> String {
        let mut lines = vec![String::new(); self.size.rows.into()];
        for cell in self.cells() {
            let line = &mut lines[cell.line];
            line.push(cell.character);
            line.extend(cell.zero_width);
        }
        for line in &mut lines {
            line.truncate(line.trim_end_matches(' ').len());
        }
        lines.join("\n")
    }

    pub(crate) fn size(&self) -> TerminalSize {
        self.size
    }

    /// Whether the program wants the cursor keys in their application form.
    pub(crate) fn application_cursor_keys(&self) -> bool {
        self.term.mode().contains(TermMode::APP_CURSOR)
    }

    pub(crate) fn background(&self) -> Rgb {
        self.color(NamedColor::Background)
    }

    pub(crate) fn foreground(&self) -> Rgb {
        self.color(NamedColor::Foreground)
    }

    fn color(&self, name: NamedColor) -> Rgb {
        colors::resolve_index(name as usize, self.term.colors())
    }

    /// Where the next character goes, unless that is scrolled out of view.
    pub(crate) fn cursor_position(&self) -> Option<CursorPosition> {
        let content = self.term.renderable_content();
        let point = content.cursor.point;
        let line = usize::try_from(point.line.0 + content.display_offset as i32).ok()?;
        (line < self.term.screen_lines()).then(|| CursorPosition {
            line,
            column: point.column.0,
            columns: columns_of(&self.term.grid()[point]),
        })
    }

    /// The cursor to draw. A program can hide it.
    pub(crate) fn cursor(&self) -> Option<Cursor> {
        let shape = self.term.renderable_content().cursor.shape;
        if shape == CursorShape::Hidden {
            return None;
        }
        Some(Cursor {
            position: self.cursor_position()?,
            shape,
            color: self.color(NamedColor::Cursor),
        })
    }

    /// The visible cells, line by line. The second half of a wide character is
    /// not a cell of its own.
    pub(crate) fn cells(&self) -> impl Iterator<Item = ScreenCell<'_>> {
        let grid = self.term.grid();
        let first_line = -(grid.display_offset() as i32);
        (0..self.term.screen_lines()).flat_map(move |line| {
            let row = &grid[Line(first_line + line as i32)];
            (0..self.term.columns())
                .map(move |column| (column, &row[Column(column)]))
                .filter(|(_, cell)| !cell.flags.contains(Flags::WIDE_CHAR_SPACER))
                .map(move |(column, cell)| self.screen_cell(line, column, cell))
        })
    }

    fn screen_cell<'a>(&self, line: usize, column: usize, cell: &'a Cell) -> ScreenCell<'a> {
        let changed = self.term.colors();
        let mut foreground = colors::resolve(cell.fg, changed);
        if cell.flags.contains(Flags::DIM) {
            foreground = colors::dim(foreground);
        }
        let mut background = colors::resolve(cell.bg, changed);
        let inverse = cell.flags.contains(Flags::INVERSE);
        if inverse {
            std::mem::swap(&mut foreground, &mut background);
        }
        let default_background = cell.bg == Color::Named(NamedColor::Background) && !inverse;
        ScreenCell {
            line,
            column,
            columns: columns_of(cell),
            // A tab stays in the cell it was printed to.
            character: if cell.c == '\t' { ' ' } else { cell.c },
            zero_width: cell.zerowidth().unwrap_or_default(),
            style: CellStyle {
                foreground,
                background: (!default_background).then_some(background),
                bold: cell.flags.contains(Flags::BOLD),
                italic: cell.flags.contains(Flags::ITALIC),
                underline: cell.flags.intersects(Flags::ALL_UNDERLINES).then(|| {
                    cell.underline_color()
                        .map_or(foreground, |color| colors::resolve(color, changed))
                }),
                wavy_underline: cell.flags.contains(Flags::UNDERCURL),
                strikethrough: cell.flags.contains(Flags::STRIKEOUT),
                hidden: cell.flags.contains(Flags::HIDDEN),
            },
        }
    }
}

fn columns_of(cell: &Cell) -> usize {
    if cell.flags.contains(Flags::WIDE_CHAR) {
        2
    } else {
        1
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CursorPosition {
    pub(crate) line: usize,
    pub(crate) column: usize,
    /// How many columns the character below the cursor takes.
    pub(crate) columns: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Cursor {
    pub(crate) position: CursorPosition,
    pub(crate) shape: CursorShape,
    pub(crate) color: Rgb,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ScreenCell<'a> {
    pub(crate) line: usize,
    pub(crate) column: usize,
    pub(crate) columns: usize,
    pub(crate) character: char,
    /// Characters drawn on top of `character`, such as combining accents.
    pub(crate) zero_width: &'a [char],
    pub(crate) style: CellStyle,
}

/// How a cell looks, with all colors resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CellStyle {
    pub(crate) foreground: Rgb,
    /// `None` is the background of the terminal.
    pub(crate) background: Option<Rgb>,
    pub(crate) bold: bool,
    pub(crate) italic: bool,
    /// The color of the underline.
    pub(crate) underline: Option<Rgb>,
    pub(crate) wavy_underline: bool,
    pub(crate) strikethrough: bool,
    pub(crate) hidden: bool,
}

/// Collects the events that `Term` raises while it processes bytes.
#[derive(Clone, Default)]
struct EventQueue(Rc<RefCell<Vec<Event>>>);

impl EventListener for EventQueue {
    fn send_event(&self, event: Event) {
        self.0.borrow_mut().push(event);
    }
}

/// Applies synchronized updates at once instead of holding them back.
///
/// Holding them back needs a timer that ends an update the program never
/// finishes; without one the screen would freeze.
#[derive(Default)]
struct NoSynchronizedUpdates;

impl Timeout for NoSynchronizedUpdates {
    fn set_timeout(&mut self, _duration: Duration) {}

    fn clear_timeout(&mut self) {}

    fn pending_timeout(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::vte::ansi::Handler;

    use super::*;

    /// The styles of the first cells after `output`.
    fn styles<const N: usize>(output: &str) -> [CellStyle; N] {
        let mut terminal = Terminal::new(TerminalSize {
            columns: 40,
            rows: 2,
            pixel_width: 0,
            pixel_height: 0,
        });
        terminal.feed(output.as_bytes());
        let mut cells = terminal.cells();
        std::array::from_fn(|_| cells.next().expect("the screen has enough cells").style)
    }

    fn rgb(r: u8, g: u8, b: u8) -> Rgb {
        Rgb { r, g, b }
    }

    #[test]
    fn stores_only_the_part_of_a_title_it_reports() {
        let mut terminal = Terminal::new(TerminalSize {
            columns: 10,
            rows: 1,
            pixel_width: 0,
            pixel_height: 0,
        });
        // The program can push the stored title thousands of times.
        let title = format!("\x1b]2;{}\x07", "ü".repeat(1_000));
        terminal.feed(title.as_bytes());
        terminal.term.push_title();
        // `Term` itself reports what it had stored.
        terminal.term.pop_title();
        let events = terminal.events.0.take();
        assert!(
            matches!(events.as_slice(), [Event::Title(title)] if *title == "ü".repeat(256)),
            "{events:?}"
        );
    }

    #[test]
    fn resolves_16_256_and_24_bit_colors() {
        let [red, indexed_red, cube, gray, exact, plain] = styles(
            "\x1b[31mr\x1b[38;5;1mr\x1b[38;5;208;48;5;17mc\x1b[38;5;244mg\
             \x1b[38;2;1;2;3;48;2;4;5;6mx\x1b[mp",
        );
        assert_eq!(red.foreground, rgb(0xe5, 0x61, 0x6c));
        assert_eq!(indexed_red.foreground, red.foreground);
        assert_eq!(cube.foreground, rgb(0xff, 0x87, 0x00));
        assert_eq!(cube.background, Some(rgb(0x00, 0x00, 0x5f)));
        assert_eq!(gray.foreground, rgb(0x80, 0x80, 0x80));
        assert_eq!(exact.foreground, rgb(1, 2, 3));
        assert_eq!(exact.background, Some(rgb(4, 5, 6)));
        assert_eq!(plain.background, None);
        let [bright, bright_background] = styles("\x1b[91mb\x1b[101mb");
        assert_eq!(bright.foreground, rgb(0xff, 0x7f, 0x89));
        assert_eq!(bright_background.background, Some(bright.foreground));
    }

    #[test]
    fn uses_the_colors_a_program_has_redefined_until_it_resets_them() {
        let [changed] = styles("\x1b]4;1;#010203\x07\x1b[31mr");
        assert_eq!(changed.foreground, rgb(1, 2, 3));
        let [reset] = styles("\x1b]4;1;#010203\x07\x1b]104;1\x07\x1b[31mr");
        assert_eq!(reset.foreground, rgb(0xe5, 0x61, 0x6c));
    }

    #[test]
    fn keeps_the_text_attributes() {
        let [bold, italic, underlined, curly, struck, hidden, plain] = styles(
            "\x1b[1mb\x1b[0;3mi\x1b[0;4mu\x1b[0;4:3;58;2;1;2;3mc\x1b[0;9ms\x1b[0;8mh\x1b[mp",
        );
        let expected = |change: fn(&mut CellStyle)| {
            let mut style = plain;
            change(&mut style);
            style
        };
        assert_eq!(bold, expected(|style| style.bold = true));
        assert_eq!(italic, expected(|style| style.italic = true));
        assert_eq!(underlined.underline, Some(plain.foreground));
        assert!(!underlined.wavy_underline);
        assert_eq!(curly.underline, Some(rgb(1, 2, 3)));
        assert!(curly.wavy_underline);
        assert_eq!(struck, expected(|style| style.strikethrough = true));
        assert_eq!(hidden, expected(|style| style.hidden = true));
        assert_eq!(plain.underline, None);
    }

    #[test]
    fn swaps_the_colors_of_inverse_text() {
        let [plain, inverse, inverse_red, dim] =
            styles("p\x1b[7mi\x1b[0;7;31;48;2;1;2;3mr\x1b[0;2;38;2;100;100;100md");
        assert_eq!(inverse.background, Some(plain.foreground));
        assert_eq!(inverse.foreground, rgb(0x16, 0x18, 0x1d));
        assert_eq!(inverse_red.background, Some(rgb(0xe5, 0x61, 0x6c)));
        assert_eq!(inverse_red.foreground, rgb(1, 2, 3));
        assert_eq!(dim.foreground, rgb(66, 66, 66));
    }

    #[test]
    fn reports_the_shape_and_place_of_the_cursor() {
        let mut terminal = Terminal::new(TerminalSize {
            columns: 10,
            rows: 3,
            pixel_width: 0,
            pixel_height: 0,
        });
        let cursor = |terminal: &Terminal| {
            terminal.cursor().map(
                |Cursor {
                     position, shape, ..
                 }| { (position.line, position.column, position.columns, shape) },
            )
        };
        terminal.feed("a漢b\x1b[1;3H".as_bytes());
        assert_eq!(cursor(&terminal), Some((0, 1, 2, CursorShape::Block)));
        terminal.feed(b"\x1b[3;5H\x1b[4 q");
        assert_eq!(cursor(&terminal), Some((2, 4, 1, CursorShape::Underline)));
        terminal.feed(b"\x1b[6 q");
        assert_eq!(cursor(&terminal), Some((2, 4, 1, CursorShape::Beam)));
        terminal.feed(b"\x1b[?25l");
        assert_eq!(cursor(&terminal), None);
    }
}
