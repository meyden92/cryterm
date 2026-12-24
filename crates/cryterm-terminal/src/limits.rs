//! Bounds what the output of a program can make the terminal store, and keeps
//! the view inside of it.
//!
//! `vte` and `alacritty_terminal` keep control sequences, titles, links and
//! combining characters of any length. A hostile program could fill the memory
//! with them.

use alacritty_terminal::{
    Term,
    event::EventListener,
    grid::Scroll,
    index::Line,
    term::cell::Flags,
    vte::ansi::{
        Attr, CharsetIndex, ClearMode, CursorShape, CursorStyle, Handler, Hyperlink, KeyboardModes,
        KeyboardModesApplyBehavior, LineClearMode, Mode, ModifyOtherKeys, NamedPrivateMode,
        PrivateMode, Rgb, ScpCharPath, ScpUpdateMode, StandardCharset, TabulationClearMode,
        cursor_icon::CursorIcon,
    },
};
use unicode_width::UnicodeWidthChar;

/// Far more than a title or a color needs.
const MAX_OSC_BYTES: usize = 4096;
const MAX_TITLE_CHARS: usize = 256;
/// The flags of England, Scotland and Wales need 6.
const MAX_ZERO_WIDTH_CHARS: usize = 16;

/// Follows the parser of `vte` closely enough to know when it collects an
/// operating system command (OSC), and cuts that to [`MAX_OSC_BYTES`].
#[derive(Default)]
pub(crate) struct OscLimit(ParserState);

#[derive(Default)]
enum ParserState {
    /// Anything that needs an ESC before an OSC can start.
    #[default]
    Other,
    Escape,
    Osc {
        length: usize,
    },
}

impl OscLimit {
    /// Whether the parser may see the next byte of the output.
    pub(crate) fn admits(&mut self, byte: u8) -> bool {
        const BEL: u8 = 0x07;
        const CAN: u8 = 0x18;
        const SUB: u8 = 0x1a;
        const ESC: u8 = 0x1b;
        match (&mut self.0, byte) {
            // In every state of the parser.
            (_, ESC) => self.0 = ParserState::Escape,
            (_, CAN | SUB) => self.0 = ParserState::Other,
            (ParserState::Escape, b']') => self.0 = ParserState::Osc { length: 0 },
            // The parser waits for a printable ASCII character.
            (ParserState::Escape, b' '..=b'~') => self.0 = ParserState::Other,
            (ParserState::Osc { .. }, BEL) => self.0 = ParserState::Other,
            (ParserState::Osc { length }, _) => {
                // Cut between characters: the parser drops a title that is not
                // valid UTF-8.
                let continues_character = byte & 0b1100_0000 == 0b1000_0000;
                if *length + 3 >= MAX_OSC_BYTES && !continues_character {
                    *length = MAX_OSC_BYTES;
                }
                if *length == MAX_OSC_BYTES {
                    return false;
                }
                *length += 1;
            }
            _ => {}
        }
        true
    }
}

/// Passes everything on to `Term`, but limits what it stores and keeps the view
/// in place.
pub(crate) struct LimitedTerm<'a, T>(pub(crate) &'a mut Term<T>);

impl<T> LimitedTerm<'_, T> {
    /// Whether the cell that `Term` would add a zero-width character to is full.
    fn cell_is_full(&self) -> bool {
        let grid = self.0.grid();
        let row = &grid[grid.cursor.point.line];
        let mut column = grid.cursor.point.column;
        if !grid.cursor.input_needs_wrap {
            column.0 = column.saturating_sub(1);
        }
        if row[column].flags.contains(Flags::WIDE_CHAR_SPACER) {
            column.0 = column.saturating_sub(1);
        }
        row[column]
            .zerowidth()
            .is_some_and(|characters| characters.len() >= MAX_ZERO_WIDTH_CHARS)
    }

    /// Runs an operation that may move lines up, and keeps the lines in view
    /// that the user has scrolled back to.
    ///
    /// `Term` moves the view along with every such operation, but only lines
    /// that leave the top of the screen enter the history. Any other operation
    /// would shift the view, even beyond the start of the history.
    fn move_lines_up(&mut self, operation: impl FnOnce(&mut Term<T>)) {
        let first_row = |term: &Term<T>| std::ptr::from_ref(&term.grid()[Line(0)]);
        let (offset, row) = (self.0.grid().display_offset(), first_row(self.0));
        operation(self.0);
        let moved = self.0.grid().display_offset() as i32 - offset as i32;
        // The history is a ring: the first line is stored elsewhere once it grew.
        if moved != 0 && first_row(self.0) == row {
            self.0.grid_mut().scroll_display(Scroll::Delta(-moved));
        }
    }
}

/// `Term` starts with this mode, but only a program that asks for it shall get
/// cursor keys from the mouse wheel.
pub(crate) fn disable_alternate_scroll<T: EventListener>(term: &mut Term<T>) {
    term.unset_private_mode(NamedPrivateMode::AlternateScroll.into());
}

macro_rules! pass_on {
    ($($method:ident($($argument:ident: $type:ty),*);)*) => {
        $(fn $method(&mut self, $($argument: $type),*) {
            self.0.$method($($argument),*);
        })*
    };
}

// The trait does nothing by default, so a method that is missing here would
// silently stop working.
#[deny(clippy::missing_trait_methods)]
impl<T: EventListener> Handler for LimitedTerm<'_, T> {
    fn input(&mut self, character: char) {
        if character.width() == Some(0) && self.cell_is_full() {
            return;
        }
        self.move_lines_up(|term| term.input(character));
    }

    fn reset_state(&mut self) {
        self.0.reset_state();
        disable_alternate_scroll(self.0);
    }

    fn linefeed(&mut self) {
        self.move_lines_up(|term| term.linefeed());
    }

    fn newline(&mut self) {
        self.move_lines_up(|term| term.newline());
    }

    fn scroll_up(&mut self, lines: usize) {
        self.move_lines_up(|term| term.scroll_up(lines));
    }

    fn delete_lines(&mut self, count: usize) {
        self.move_lines_up(|term| term.delete_lines(count));
    }

    /// `Term` can store a title thousands of times.
    fn set_title(&mut self, title: Option<String>) {
        self.0.set_title(title.map(|title| {
            title
                .chars()
                .filter(|character| !character.is_control())
                .take(MAX_TITLE_CHARS)
                .collect()
        }));
    }

    /// Without a mode for a blinking cursor, the chosen cursor decides, even one
    /// that blinks: many programs unset the mode when they end, set or not. One that
    /// the program wants steady stays so.
    fn unset_private_mode(&mut self, mode: PrivateMode) {
        if mode != NamedPrivateMode::BlinkingCursor.into() {
            return self.0.unset_private_mode(mode);
        }
        let CursorStyle { shape, blinking } = self.0.cursor_style();
        if !blinking {
            return;
        }
        self.0.set_cursor_style(None);
        let chosen = self.0.cursor_style();
        if chosen.shape != shape {
            self.0
                .set_cursor_style(Some(CursorStyle { shape, ..chosen }));
        }
    }

    /// To answer whether the cursor blinks, `Term` keeps the chosen one as if the program
    /// had asked for it, which then no longer follows the settings.
    fn report_private_mode(&mut self, mode: PrivateMode) {
        let style = self.0.cursor_style();
        self.0.report_private_mode(mode);
        if mode == NamedPrivateMode::BlinkingCursor.into() {
            self.0.set_cursor_style(None);
            if self.0.cursor_style() != style {
                self.0.set_cursor_style(Some(style));
            }
        }
    }

    /// Nothing shows links, and `Term` would keep one per cell.
    fn set_hyperlink(&mut self, _link: Option<Hyperlink>) {}

    pass_on! {
        set_cursor_style(style: Option<CursorStyle>);
        set_cursor_shape(shape: CursorShape);
        goto(line: i32, column: usize);
        goto_line(line: i32);
        goto_col(column: usize);
        insert_blank(count: usize);
        move_up(lines: usize);
        move_down(lines: usize);
        identify_terminal(intermediate: Option<char>);
        device_status(kind: usize);
        move_forward(columns: usize);
        move_backward(columns: usize);
        move_down_and_cr(lines: usize);
        move_up_and_cr(lines: usize);
        put_tab(count: u16);
        backspace();
        carriage_return();
        bell();
        substitute();
        set_horizontal_tabstop();
        scroll_down(lines: usize);
        insert_blank_lines(count: usize);
        erase_chars(count: usize);
        delete_chars(count: usize);
        move_backward_tabs(count: u16);
        move_forward_tabs(count: u16);
        save_cursor_position();
        restore_cursor_position();
        clear_line(mode: LineClearMode);
        clear_screen(mode: ClearMode);
        clear_tabs(mode: TabulationClearMode);
        set_tabs(interval: u16);
        reverse_index();
        terminal_attribute(attribute: Attr);
        set_mode(mode: Mode);
        unset_mode(mode: Mode);
        report_mode(mode: Mode);
        set_private_mode(mode: PrivateMode);
        set_scrolling_region(top: usize, bottom: Option<usize>);
        set_keypad_application_mode();
        unset_keypad_application_mode();
        set_active_charset(index: CharsetIndex);
        configure_charset(index: CharsetIndex, charset: StandardCharset);
        set_color(index: usize, color: Rgb);
        dynamic_color_sequence(prefix: String, index: usize, terminator: &str);
        reset_color(index: usize);
        clipboard_store(clipboard: u8, base64: &[u8]);
        clipboard_load(clipboard: u8, terminator: &str);
        decaln();
        push_title();
        pop_title();
        text_area_size_pixels();
        text_area_size_chars();
        set_mouse_cursor_icon(icon: CursorIcon);
        report_keyboard_mode();
        push_keyboard_mode(mode: KeyboardModes);
        pop_keyboard_modes(count: u16);
        set_keyboard_mode(mode: KeyboardModes, behavior: KeyboardModesApplyBehavior);
        set_modify_other_keys(mode: ModifyOtherKeys);
        report_modify_other_keys();
        set_scp(path: ScpCharPath, mode: ScpUpdateMode);
    }
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::vte::{Params, Parser, Perform};

    use super::*;

    /// What the parser of `vte` makes of some output.
    #[derive(Default)]
    struct Recorder {
        /// Everything but the content of an OSC.
        actions: Vec<String>,
        osc_contents: Vec<Vec<u8>>,
    }

    impl Perform for Recorder {
        fn print(&mut self, character: char) {
            self.actions.push(format!("print {character:?}"));
        }

        fn execute(&mut self, byte: u8) {
            self.actions.push(format!("execute {byte}"));
        }

        fn put(&mut self, byte: u8) {
            self.actions.push(format!("put {byte}"));
        }

        fn unhook(&mut self) {
            self.actions.push("unhook".into());
        }

        fn hook(&mut self, params: &Params, _: &[u8], _: bool, action: char) {
            self.actions.push(format!("hook {params:?} {action}"));
        }

        fn csi_dispatch(&mut self, params: &Params, _: &[u8], _: bool, action: char) {
            self.actions.push(format!("csi {params:?} {action}"));
        }

        fn esc_dispatch(&mut self, _: &[u8], _: bool, byte: u8) {
            self.actions.push(format!("esc {byte}"));
        }

        fn osc_dispatch(&mut self, params: &[&[u8]], bell_terminated: bool) {
            self.actions.push(format!("osc {bell_terminated}"));
            self.osc_contents.push(params.concat());
        }
    }

    fn record(output: &[u8]) -> Recorder {
        let mut recorder = Recorder::default();
        Parser::new().advance(&mut recorder, output);
        recorder
    }

    #[test]
    fn cuts_nothing_but_the_content_of_long_osc_sequences() {
        // A fixed linear congruential generator, so that a failure is repeatable.
        let mut state = 7u32;
        let mut random = move |limit: usize| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as usize % limit
        };
        let long_text = "aü".repeat(1_500);
        let fragments: [&[u8]; 12] = [
            b"\x1b",
            b"]",
            b"\x1b]",
            b"\x1bP1;2",
            b"\x1bX",
            b"\x1b^",
            b"\x1b_",
            b"\x1b#",
            b"\x1b[1;",
            b"\x07",
            b"\x1b\\",
            long_text.as_bytes(),
        ];
        let mut cut = 0;
        for _ in 0..1_000 {
            let mut output = Vec::new();
            for _ in 0..30 {
                match random(3) {
                    0 => output.push(random(256) as u8),
                    _ => output.extend(fragments[random(fragments.len())]),
                }
            }
            // Ends an OSC, so that its content is recorded.
            output.push(0x18);
            let mut limit = OscLimit::default();
            let admitted: Vec<u8> = output
                .iter()
                .copied()
                .filter(|&byte| limit.admits(byte))
                .collect();

            let (expected, actual) = (record(&output), record(&admitted));
            assert_eq!(actual.actions, expected.actions);
            for (actual, expected) in actual.osc_contents.iter().zip(&expected.osc_contents) {
                assert!(actual.len() <= MAX_OSC_BYTES);
                assert!(expected.starts_with(actual));
                if actual != expected {
                    cut += 1;
                }
            }
        }
        assert!(cut > 100, "only {cut} sequences were long enough");
    }
}
