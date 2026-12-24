use std::{cell::RefCell, mem, rc::Rc, time::Duration};

use alacritty_terminal::{
    Term,
    event::{Event, EventListener, WindowSize},
    grid::{Cursor as GridCursor, Dimensions, Scroll},
    index::{Column, Line, Point, Side},
    selection::{Selection, SelectionRange, SelectionType},
    term::{
        Config, Osc52, TermMode,
        cell::{Cell, Flags},
        viewport_to_point,
    },
    vte::ansi::{self, Color, CursorShape, Handler, NamedColor, Processor, Rgb, Timeout},
};

use crate::{
    TerminalSettings, colors, history,
    limits::{LimitedTerm, OscLimit, disable_alternate_scroll},
};

const SCROLLBACK_LINES: usize = 10_000;

/// Enclose the selected part of a sample. A terminal ignores both characters.
const SELECTION_START: char = '\x02';
const SELECTION_END: char = '\x03';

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
    pub(crate) fn at_least_minimum(self) -> Self {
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
    settings: TerminalSettings,
}

impl Terminal {
    /// Sizes below 2 columns or 1 row are raised to that.
    pub fn new(size: TerminalSize) -> Self {
        let size = size.at_least_minimum();
        let events = EventQueue::default();
        let settings = TerminalSettings::default();
        Self {
            term: new_term(size, &settings, events.clone()),
            osc_limit: OscLimit::default(),
            parser: Processor::new(),
            events,
            size,
            settings,
        }
    }

    /// Changes how everything looks, also the lines in the history. What a
    /// program has set itself stays.
    pub fn set_settings(&mut self, settings: TerminalSettings) {
        self.term.set_options(config(&settings));
        self.settings = settings;
        // `Term` has reported its title again.
        self.events.0.take();
    }

    pub(crate) fn settings(&self) -> &TerminalSettings {
        &self.settings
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
            Event::ColorRequest(index, format) => reply(format(self.color(index))),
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
        self.clear_selection();
    }

    /// Makes the terminal ready for another program. Only the lines on the
    /// screen and in the history are left of the former one, and the output goes
    /// on below them.
    pub fn restart(&mut self) {
        if self.on_alternate_screen() {
            self.term.swap_alt();
        }
        // Only the lines move on, so that no state can be forgotten here.
        let mut term = new_term(self.size, &self.settings, self.events.clone());
        mem::swap(term.grid_mut(), self.term.grid_mut());
        self.term = term;
        self.osc_limit = OscLimit::default();
        self.parser = Processor::new();

        let grid = self.term.grid_mut();
        let last_used = (0..grid.screen_lines() as i32)
            .rev()
            .map(Line)
            .find(|&line| !grid[line].is_clear());
        let cursor_line = grid.cursor.point.line;
        let below = last_used.map_or(cursor_line, |line| cursor_line.max(line + 1));
        // The cursors carry attributes and charsets.
        grid.cursor = GridCursor::default();
        grid.saved_cursor = GridCursor::default();
        grid.cursor.point.line = below.min(grid.bottommost_line());
        if let Some(line) = last_used {
            // It may have gone on in a line that is empty by now.
            let last_column = grid.last_column();
            grid[line][last_column].flags.remove(Flags::WRAPLINE);
        }
        if below > self.term.bottommost_line() {
            LimitedTerm(&mut self.term).linefeed();
        }
    }

    /// Moves the view by `lines`, back into the history when they are positive.
    pub fn scroll(&mut self, lines: i32) {
        // `Grid` adds the lines to its offset without a check.
        let limit = SCROLLBACK_LINES as i32;
        let lines = lines.clamp(-limit, limit);
        self.term.grid_mut().scroll_display(Scroll::Delta(lines));
    }

    /// Returns to the newest line.
    pub fn scroll_to_end(&mut self) {
        self.term.grid_mut().scroll_display(Scroll::Bottom);
    }

    /// The selected text. A line that wraps stays one line.
    pub fn selected_text(&self) -> Option<String> {
        let SelectionRange { start, end, .. } = self.selection_range()?;
        let text = self.text_between(start, end);
        (!text.is_empty()).then_some(text)
    }

    /// The line with the cursor from its start to its last character, also if it
    /// wraps. Full screen programs have no such line, so there is none on the
    /// alternate screen.
    pub fn command_line(&self) -> Option<String> {
        if self.on_alternate_screen() {
            return None;
        }
        let cursor = self.term.grid().cursor.point.line;
        let first = (self.term.topmost_line().0..cursor.0)
            .rev()
            .map(Line)
            .take_while(|&line| self.wraps(line))
            .last()
            .unwrap_or(cursor);
        let last = (cursor.0..self.term.bottommost_line().0)
            .map(Line)
            .find(|&line| !self.wraps(line))
            .unwrap_or(self.term.bottommost_line());
        let start = Point::new(first, Column(0));
        Some(self.text_between(start, Point::new(last, self.term.last_column())))
    }

    /// Whether the text of a line goes on in the next one.
    fn wraps(&self, line: Line) -> bool {
        self.term.grid()[line][self.term.last_column()]
            .flags
            .contains(Flags::WRAPLINE)
    }

    fn text_between(&self, start: Point, end: Point) -> String {
        let last_column = self.term.last_column();
        let mut text = String::new();
        for line in (start.line.0..=end.line.0).map(Line) {
            let first = if line == start.line {
                start.column
            } else {
                Column(0)
            };
            let last = if line == end.line {
                end.column
            } else {
                last_column
            };
            text += &self.line_text(line, first, last);
            if line != end.line && !self.wraps(line) {
                text.push('\n');
            }
        }
        text
    }

    /// The lines on the main screen and above it, for [`Terminal::show_history`].
    /// It is UTF-8 with sequences for colors and text attributes, at most 4 MiB.
    ///
    /// The terminal is the same afterwards. It only has to be mutable because
    /// `Term` cannot read the main screen while the alternate one is shown.
    pub fn history(&mut self) -> Vec<u8> {
        if !self.on_alternate_screen() {
            return history::history(self.term.grid());
        }
        // `swap_alt` empties the alternate screen on the way back.
        let mut alternate_grid = self.term.grid().clone();
        let selection = self.term.selection.take();
        self.term.swap_alt();
        let history = history::history(self.term.grid());
        self.term.swap_alt();
        mem::swap(self.term.grid_mut(), &mut alternate_grid);
        self.term.selection = selection;
        history
    }

    /// Shows what [`Terminal::history`] returned, however many columns the
    /// terminal had then. The output of a program goes on below it.
    pub fn show_history(&mut self, history: &[u8]) {
        // Nobody waits for the replies any more, and the title was another one.
        self.feed(history);
        self.restart();
    }

    /// The text between two columns, without the empty cells at the end.
    fn line_text(&self, line: Line, mut first: Column, mut last: Column) -> String {
        let row = &self.term.grid()[line];
        // `Term` looks for the other half of a wide character outside of the
        // line, and may panic, in two cases: when deleted characters have left
        // its second half in the first column, and when it did not fit into the
        // last column and wrapped.
        if first == 0 && row[first].flags.contains(Flags::WIDE_CHAR_SPACER) {
            first += 1;
        }
        if last == self.term.last_column()
            && row[last].flags.contains(Flags::LEADING_WIDE_CHAR_SPACER)
        {
            last -= 1;
        }
        self.term
            .bounds_to_string(Point::new(line, first), Point::new(line, last))
    }

    /// Starts a new selection of characters, words or lines.
    pub(crate) fn start_selection(&mut self, kind: SelectionType, position: ScreenPosition) {
        let point = self.grid_point(position);
        self.term.selection = Some(Selection::new(kind, point, position.side));
    }

    /// Moves the end of the selection.
    pub(crate) fn extend_selection(&mut self, position: ScreenPosition) {
        let point = self.grid_point(position);
        if let Some(selection) = &mut self.term.selection {
            selection.update(point, position.side);
        }
    }

    pub(crate) fn clear_selection(&mut self) {
        self.term.selection = None;
    }

    fn grid_point(&self, position: ScreenPosition) -> Point {
        let point = Point::new(position.line, Column(position.column));
        viewport_to_point(self.term.grid().display_offset(), point)
    }

    /// Replaces everything by `text`, of which the part between
    /// [`SELECTION_START`] and [`SELECTION_END`] is selected.
    pub(crate) fn show_sample(&mut self, text: &str) {
        let settings = self.settings.clone();
        *self = Self::new(self.size);
        self.set_settings(settings);
        let (before, rest) = text.split_once(SELECTION_START).unwrap_or((text, ""));
        let (selected, after) = rest.split_once(SELECTION_END).unwrap_or((rest, ""));
        self.feed(before.as_bytes());
        self.start_selection(SelectionType::Simple, self.cursor_cell());
        self.feed(selected.as_bytes());
        self.extend_selection(self.cursor_cell());
        self.feed(after.as_bytes());
    }

    fn cursor_cell(&self) -> ScreenPosition {
        let point = self.term.grid().cursor.point;
        ScreenPosition {
            line: point.line.0 as usize,
            column: point.column.0,
            side: Side::Left,
        }
    }

    /// The bytes to send for pasted text: without control characters other than
    /// tabs and line breaks, and framed if the program wants to tell it apart
    /// from typed text.
    pub fn paste_bytes(&self, text: &str) -> Vec<u8> {
        let text: String = text
            .replace("\r\n", "\r")
            .chars()
            .map(|character| if character == '\n' { '\r' } else { character })
            .filter(|&character| matches!(character, '\t' | '\r') || !character.is_control())
            .collect();
        if !text.is_empty() && self.takes_framed_paste() {
            format!("\x1b[200~{text}\x1b[201~").into_bytes()
        } else {
            text.into_bytes()
        }
    }

    /// Whether the program wants to tell pasted text apart from typed text. A shell
    /// that does runs none of its lines by itself.
    pub(crate) fn takes_framed_paste(&self) -> bool {
        self.term.mode().contains(TermMode::BRACKETED_PASTE)
    }

    /// The bytes that let a shell run the text. It reads all lines before it runs the
    /// first one, which would otherwise get the others as its input.
    pub(crate) fn run_bytes(&self, text: &str) -> Vec<u8> {
        if text.is_empty() {
            return Vec::new();
        }
        let has_lines = text.contains(['\r', '\n']);
        let mut bytes = match has_lines && !self.takes_framed_paste() {
            true => self.paste_bytes(&format!("{{\n{text}\n}}")),
            false => self.paste_bytes(text),
        };
        bytes.push(b'\r');
        bytes
    }

    /// The visible lines, separated by `\n`, without spaces at their ends.
    pub fn screen_text(&self) -> String {
        let mut lines = vec![String::new(); self.size.rows.into()];
        for cell in self.cells() {
            let line = &mut lines[cell.line];
            line.push(cell.character);
            line.extend(&cell.zero_width);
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

    pub(crate) fn on_alternate_screen(&self) -> bool {
        self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    /// Whether the program wants the mouse wheel as cursor keys.
    pub(crate) fn wheel_sends_cursor_keys(&self) -> bool {
        let mode = TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL;
        self.term.mode().contains(mode)
    }

    pub(crate) fn background(&self) -> Rgb {
        self.color(NamedColor::Background as usize)
    }

    pub(crate) fn foreground(&self) -> Rgb {
        self.color(NamedColor::Foreground as usize)
    }

    fn color(&self, index: usize) -> Rgb {
        colors::resolve_index(index, self.settings.colors, self.term.colors())
    }

    /// Where the next character goes, unless that is scrolled out of view.
    pub(crate) fn cursor_position(&self) -> Option<CursorPosition> {
        let grid = self.term.grid();
        let Point { line, mut column } = grid.cursor.point;
        if grid[line][column].flags.contains(Flags::WIDE_CHAR_SPACER) {
            // Deleted characters can leave the second half in the first column.
            column = Column(column.saturating_sub(1));
        }
        let screen_line = line.0 as usize + grid.display_offset();
        (screen_line < self.term.screen_lines()).then(|| CursorPosition {
            line: screen_line,
            column: column.0,
            columns: columns_of(&grid[line][column]),
        })
    }

    /// The cursor to draw. A program can hide it.
    pub(crate) fn cursor(&self) -> Option<Cursor> {
        if !self.term.mode().contains(TermMode::SHOW_CURSOR) {
            return None;
        }
        let style = self.term.cursor_style();
        Some(Cursor {
            position: self.cursor_position()?,
            shape: style.shape,
            blinks: style.blinking,
            color: self.color(NamedColor::Cursor as usize),
        })
    }

    /// The visible cells, line by line. The second half of a wide character is
    /// not a cell of its own.
    pub(crate) fn cells(&self) -> impl Iterator<Item = ScreenCell> {
        let grid = self.term.grid();
        let first_line = -(grid.display_offset() as i32);
        let selection = self.selection_range();
        (0..self.term.screen_lines()).flat_map(move |line| {
            let grid_line = Line(first_line + line as i32);
            let row = &grid[grid_line];
            (0..self.term.columns())
                .map(move |column| (column, &row[Column(column)]))
                .filter(|(_, cell)| !cell.flags.contains(Flags::WIDE_CHAR_SPACER))
                .map(move |(column, cell)| {
                    let mut screen_cell = self.screen_cell(line, column, cell);
                    let selected = selection.is_some_and(|range| {
                        // Either half selects a wide character.
                        (column..column + screen_cell.columns)
                            .any(|column| range.contains(Point::new(grid_line, Column(column))))
                    });
                    if selected {
                        self.highlight(&mut screen_cell.style);
                    }
                    screen_cell
                })
        })
    }

    fn selection_range(&self) -> Option<SelectionRange> {
        self.term.selection.as_ref()?.to_range(&self.term)
    }

    fn highlight(&self, style: &mut CellStyle) {
        // Text made for another background may not be readable on this one.
        if style.background.is_some() {
            style.foreground = self.foreground();
        }
        style.background = Some(colors::rgb(self.settings.colors.selection));
    }

    fn screen_cell(&self, line: usize, column: usize, cell: &Cell) -> ScreenCell {
        let resolve = |color| colors::resolve(color, self.settings.colors, self.term.colors());
        let mut foreground = resolve(cell.fg);
        if cell.flags.contains(Flags::DIM) {
            foreground = colors::dim(foreground);
        }
        let mut background = resolve(cell.bg);
        let inverse = cell.flags.contains(Flags::INVERSE);
        if inverse {
            mem::swap(&mut foreground, &mut background);
        }
        let default_background = cell.bg == Color::Named(NamedColor::Background) && !inverse;
        ScreenCell {
            line,
            column,
            columns: columns_of(cell),
            // A tab stays in the cell it was printed to.
            character: if cell.c == '\t' { ' ' } else { cell.c },
            zero_width: cell.zerowidth().unwrap_or_default().to_vec(),
            style: CellStyle {
                foreground,
                background: (!default_background).then_some(background),
                bold: cell.flags.contains(Flags::BOLD),
                italic: cell.flags.contains(Flags::ITALIC),
                underline: cell
                    .flags
                    .intersects(Flags::ALL_UNDERLINES)
                    .then(|| cell.underline_color().map_or(foreground, resolve)),
                wavy_underline: cell.flags.contains(Flags::UNDERCURL),
                strikethrough: cell.flags.contains(Flags::STRIKEOUT),
                hidden: cell.flags.contains(Flags::HIDDEN),
            },
        }
    }
}

fn new_term(
    size: TerminalSize,
    settings: &TerminalSettings,
    events: EventQueue,
) -> Term<EventQueue> {
    let mut term = Term::new(config(settings), &size, events);
    disable_alternate_scroll(&mut term);
    term
}

fn config(settings: &TerminalSettings) -> Config {
    Config {
        scrolling_history: SCROLLBACK_LINES,
        osc52: Osc52::Disabled,
        default_cursor_style: ansi::CursorStyle {
            shape: match settings.cursor.shape {
                crate::CursorShape::Block => CursorShape::Block,
                crate::CursorShape::Bar => CursorShape::Beam,
                crate::CursorShape::Underline => CursorShape::Underline,
            },
            blinking: settings.cursor.blinks,
        },
        ..Config::default()
    }
}

fn columns_of(cell: &Cell) -> usize {
    if cell.flags.contains(Flags::WIDE_CHAR) {
        2
    } else {
        1
    }
}

/// One half of a visible cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ScreenPosition {
    pub(crate) line: usize,
    pub(crate) column: usize,
    pub(crate) side: Side,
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
    pub(crate) blinks: bool,
    pub(crate) color: Rgb,
}

#[derive(Clone, Debug)]
pub(crate) struct ScreenCell {
    pub(crate) line: usize,
    pub(crate) column: usize,
    pub(crate) columns: usize,
    pub(crate) character: char,
    /// Characters drawn on top of `character`, such as combining accents.
    pub(crate) zero_width: Vec<char>,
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

    /// The palette may be another one by then, so its colors must stay numbers.
    #[test]
    fn an_earlier_history_keeps_its_colors_and_attributes() {
        let output = "a\x1b[1;31mb\x1b[0;2;3;94mc\x1b[0;4;38;5;208md\x1b[0;4:3;58;2;1;2;3me\
                      \x1b[0;7;9;48;2;4;5;6mf\x1b[0;8;42mg\x1b[0;4:2;58;5;3mh\x1b[0;4:4mi\
                      \x1b[0;4:5mj\x1b[0;103m  \x1b[mk\x1b[31;1mlonger than the line";
        let size = TerminalSize {
            columns: 20,
            rows: 4,
            pixel_width: 0,
            pixel_height: 0,
        };
        let mut old = Terminal::new(size);
        old.feed(output.as_bytes());
        let mut new = Terminal::new(size);
        new.show_history(&old.history());
        let look = |terminal: &Terminal| -> Vec<_> {
            let row = |line| &terminal.term.grid()[Line(line)];
            (0..4)
                .flat_map(|line| (0..20).map(move |column| &row(line)[Column(column)]))
                .map(|cell| (cell.c, cell.fg, cell.bg, cell.flags, cell.underline_color()))
                .collect()
        };
        assert_eq!(look(&new), look(&old));
    }

    #[test]
    fn swaps_the_colors_of_inverse_text() {
        let [plain, inverse, inverse_red, dim] =
            styles("p\x1b[7mi\x1b[0;7;31;48;2;1;2;3mr\x1b[0;2;38;2;100;100;100md");
        assert_eq!(inverse.background, Some(plain.foreground));
        assert_eq!(inverse.foreground, rgb(0x1a, 0x19, 0x17));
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

    #[test]
    fn forgets_attributes_and_the_shape_of_the_cursor_when_it_restarts() {
        let mut terminal = Terminal::new(TerminalSize {
            columns: 10,
            rows: 2,
            pixel_width: 0,
            pixel_height: 0,
        });
        // The attributes also belong to the saved cursor.
        terminal.feed(b"\x1b[1;4;31;44m\x1b7\x1b[4 q");
        terminal.restart();
        terminal.feed(b"a\x1b8\x1b[Cb");
        let [plain] = styles("p");
        assert!(terminal.cells().all(|cell| cell.style == plain));
        let cursor = terminal.cursor().expect("a visible cursor");
        assert_eq!(cursor.shape, CursorShape::Block);
    }

    #[test]
    fn survives_scrolling_and_selecting_whatever_a_program_prints() {
        // A fixed linear congruential generator, so that a failure is repeatable.
        let mut state = 7u32;
        let mut random = move |limit: usize| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as usize % limit
        };
        let output = [
            "漢字漢字漢",
            "word (word",
            "\t]\r\n",
            "\r\n\r\n\r\n",
            "\x1b[2;4r",
            "\x1b[r",
            "\x1b[3S",
            "\x1b[2T",
            "\x1b[2M",
            "\x1b[2L",
            "\x1b[2J",
            "\x1b[3J",
            "\x1b[?1049h",
            "\x1b[?1049l",
            "\x1b[3;3H",
            "\x1b[9;9H",
            "\x1b[3P",
            "\x1bM",
            "\x1bc",
        ];
        let mut terminal = Terminal::new(TerminalSize {
            columns: 9,
            rows: 6,
            pixel_width: 0,
            pixel_height: 0,
        });
        let mut copied = 0;
        for _ in 0..50_000 {
            if random(200) == 0 {
                terminal.restart();
            }
            let position = ScreenPosition {
                line: random(terminal.size.rows.into()),
                column: random(terminal.size.columns.into()),
                side: [Side::Left, Side::Right][random(2)],
            };
            match random(12) {
                0 => terminal.start_selection(SelectionType::Simple, position),
                1 => terminal.start_selection(SelectionType::Semantic, position),
                2 => terminal.start_selection(SelectionType::Lines, position),
                3 | 4 => terminal.extend_selection(position),
                5 => terminal.scroll(random(20) as i32 - 8),
                6 if random(20) == 0 => terminal.resize(TerminalSize {
                    columns: random(12) as u16,
                    rows: random(8) as u16,
                    ..terminal.size
                }),
                _ => {
                    terminal.feed(output[random(output.len())].as_bytes());
                }
            }
            terminal.screen_text();
            terminal.cursor();
            copied += usize::from(terminal.selected_text().is_some());
        }
        assert!(copied > 1_000, "only {copied} selections had text");
    }
}
