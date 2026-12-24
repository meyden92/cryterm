use std::{fmt, ops::Range, time::Duration};

use alacritty_terminal::{index::Side, selection::SelectionType};
use gpui_kit::{
    App, Bounds, ClipboardItem, Context, Entity, EntityInputHandler, EventEmitter, FocusHandle,
    Focusable, IntoElement, KeyDownEvent, KeyUpEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    Pixels, Point, Render, Role, ScrollDelta, ScrollEvent, Size, Subscription, Task,
    TestSupportExt, TouchPhase, UTF16Selection, Window, div, point, prelude::*, px,
};

use crate::{
    HeldKey, Terminal, TerminalEvent, TerminalSettings, TerminalSize,
    blink::Blink,
    element::{TerminalElement, cell_size},
    keys::{
        Copy, INPUT_KEY_CONTEXT, KEY_CONTEXT, Paste, bind_keys, key_bytes, pages_to_scroll,
        wheel_bytes,
    },
    terminal::ScreenPosition,
};

/// How long size changes are collected before the last one is reported.
const RESIZE_INTERVAL: Duration = Duration::from_millis(50);

/// How often the view scrolls while the pointer selects beyond its edge.
const EDGE_SCROLL_INTERVAL: Duration = Duration::from_millis(50);

const LINE_BREAKS: [char; 2] = ['\r', '\n'];

/// What the user has entered. Which bytes stand for it depends on the program that
/// gets it, see [`TerminalView::bytes_for`].
#[derive(Clone, PartialEq, Eq)]
pub enum UserInput {
    Key(KeyDownEvent),
    /// Text of the keyboard layout or an input method.
    Text(String),
    /// Text of the clipboard, with everything it contains.
    Paste(String),
    /// A Snippet that must not run by itself.
    Insert(String),
    /// A Snippet that runs at once, several lines as one block.
    Run(String),
}

/// Leaves out what was entered, because it can be a password.
impl fmt::Debug for UserInput {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str(match self {
            Self::Key(_) => "Key",
            Self::Text(_) => "Text",
            Self::Paste(_) => "Paste",
            Self::Insert(_) => "Insert",
            Self::Run(_) => "Run",
        })
    }
}

/// What the view asks of its owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalViewEvent {
    /// The user has entered something that the program gets bytes for.
    Input(UserInput),
    /// The cursor keys that stand for turning the wheel over this terminal.
    Scrolled(Vec<u8>),
    /// What the terminal answers to the program.
    Reply(Vec<u8>),
    /// The size the program has to be told.
    Resized(TerminalSize),
    /// The new title, or `None` when the program has reset it.
    TitleChanged(Option<String>),
}

/// Shows a [`Terminal`] and turns the keys pressed in it into input.
///
/// It fills its parent and adapts the terminal to that size. GPUI Kit must be
/// initialized before the first view is created.
pub struct TerminalView {
    terminal: Terminal,
    focus_handle: FocusHandle,
    input_enabled: bool,
    /// What it ignores until the key is released.
    held_key: HeldKey,
    /// Text of a dead key or input method that is not finished yet.
    marked_text: Option<String>,
    /// The top left corner of the first cell in the window.
    origin: Point<Pixels>,
    cell_size: Size<Pixels>,
    selecting: Option<Selecting>,
    /// The part of a line that the wheel has turned since the last whole one.
    scroll_remainder: f32,
    reported_size: TerminalSize,
    output_length: u64,
    pending_report: Option<Task<()>>,
    blink: Entity<Blink>,
    /// The text of a preview.
    preview: Option<String>,
    _subscriptions: [Subscription; 3],
}

/// The left mouse button is held to select text.
struct Selecting {
    /// Where the pointer is, once it has moved.
    pointer: Option<Point<Pixels>>,
    /// Scrolls on while the pointer rests beyond the edge.
    _edge_scrolling: Task<()>,
}

impl TerminalView {
    /// The terminal has 80 columns and 24 rows until it is first drawn.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        bind_keys(cx);
        let size = TerminalSize {
            columns: 80,
            rows: 24,
            pixel_width: 0,
            pixel_height: 0,
        };
        let focus_handle = cx.focus_handle();
        let subscriptions = [
            cx.on_focus(&focus_handle, window, |_, _, cx| cx.notify()),
            cx.on_blur(&focus_handle, window, |view, _, cx| {
                view.marked_text = None;
                // The release of the button or the key may go elsewhere.
                view.selecting = None;
                view.held_key = HeldKey::default();
                // Without the keyboard it may not be drawn, and then come back hidden.
                view.restart_blinking(cx);
                cx.notify();
            }),
            cx.observe_window_activation(window, |_, _, cx| cx.notify()),
        ];
        Self {
            terminal: Terminal::new(size),
            focus_handle,
            input_enabled: true,
            held_key: HeldKey::default(),
            marked_text: None,
            origin: Point::default(),
            cell_size: Size::default(),
            selecting: None,
            scroll_remainder: 0.,
            reported_size: size,
            output_length: 0,
            pending_report: None,
            blink: cx.new(|_| Blink::default()),
            preview: None,
            _subscriptions: subscriptions,
        }
    }

    /// Draws `text`, the output of a program, like a terminal with the keyboard,
    /// but takes neither keys nor the mouse. The part between the characters
    /// `\x02` and `\x03` is selected.
    pub fn preview(text: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut view = Self::new(window, cx);
        view.preview = Some(text.to_owned());
        view.terminal.show_sample(text);
        view
    }

    /// Changes how the terminal looks and what Backspace sends, at any time.
    pub fn set_settings(&mut self, settings: TerminalSettings, cx: &mut Context<Self>) {
        if settings != *self.terminal.settings() {
            self.terminal.set_settings(settings);
            cx.notify();
        }
    }

    pub fn settings(&self) -> &TerminalSettings {
        self.terminal.settings()
    }

    /// Shows output of the program. A character or control sequence may be
    /// split across calls.
    pub fn feed(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        self.output_length += bytes.len() as u64;
        for event in self.terminal.feed(bytes) {
            match event {
                TerminalEvent::Reply(bytes) => cx.emit(TerminalViewEvent::Reply(bytes)),
                TerminalEvent::TitleChanged(title) => {
                    cx.emit(TerminalViewEvent::TitleChanged(title))
                }
                TerminalEvent::Bell => {}
            }
        }
        self.restart_blinking(cx);
        cx.notify();
    }

    /// How many bytes [`Self::feed`] has shown. As long as it is the same, so is the
    /// [history](Self::history).
    pub fn output_length(&self) -> u64 {
        self.output_length
    }

    /// Makes the view ready for another program, see [`Terminal::restart`].
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        self.terminal.restart();
        cx.notify();
    }

    /// Whether the user can type. Replies to the program are sent either way.
    pub fn set_input_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.input_enabled = enabled;
        self.marked_text = None;
        cx.notify();
    }

    pub fn is_input_enabled(&self) -> bool {
        self.input_enabled
    }

    /// What the program in this terminal expects for `input`, if anything.
    pub fn bytes_for(&self, input: &UserInput, cx: &App) -> Option<Vec<u8>> {
        let bytes = match input {
            UserInput::Key(event) => {
                let os = cx.platform_info().os;
                let backspace = self.terminal.settings().backspace;
                key_bytes(
                    event,
                    self.terminal.application_cursor_keys(),
                    backspace,
                    os,
                )?
            }
            UserInput::Text(text) => text.as_bytes().to_vec(),
            UserInput::Paste(text) => self.terminal.paste_bytes(text),
            UserInput::Insert(text) if self.can_insert(text) => {
                self.terminal.paste_bytes(without_line_end(text))
            }
            UserInput::Insert(_) => return None,
            UserInput::Run(text) => self.terminal.run_bytes(without_line_end(text)),
        };
        (!bytes.is_empty()).then_some(bytes)
    }

    /// Whether the text can be inserted without the program running a part of it.
    pub fn can_insert(&self, text: &str) -> bool {
        !without_line_end(text).contains(LINE_BREAKS) || self.terminal.takes_framed_paste()
    }

    /// Enters it as if the user had typed it here. Nothing happens while input is
    /// disabled.
    pub fn enter(&mut self, input: UserInput, cx: &mut Context<Self>) {
        if self.input_enabled && self.bytes_for(&input, cx).is_some() {
            self.prepare_for_input(cx);
            cx.emit(TerminalViewEvent::Input(input));
        }
    }

    /// Ignores Enter until the key is released. For whoever gives the terminal the
    /// keyboard while Enter is down: repeated, it would run what was only inserted.
    pub fn ignore_enter_until_released(&mut self) {
        self.held_key = HeldKey::new("enter");
    }

    /// The size of the terminal, which may be ahead of the last
    /// [`TerminalViewEvent::Resized`].
    pub fn size(&self) -> TerminalSize {
        self.terminal.size()
    }

    /// The size in the last [`TerminalViewEvent::Resized`]. A program that starts
    /// with it is told of every later change.
    pub fn reported_size(&self) -> TerminalSize {
        self.reported_size
    }

    /// The visible lines, separated by `\n`, without spaces at their ends.
    pub fn screen_text(&self) -> String {
        self.terminal.screen_text()
    }

    /// The line with the cursor, see [`Terminal::command_line`].
    pub fn command_line(&self) -> Option<String> {
        self.terminal.command_line()
    }

    /// The lines on the main screen and above it, see [`Terminal::history`].
    pub fn history(&mut self) -> Vec<u8> {
        self.terminal.history()
    }

    /// Shows the history of an earlier terminal, see [`Terminal::show_history`].
    /// Nothing in it causes an event.
    pub fn show_history(&mut self, history: &[u8], cx: &mut Context<Self>) {
        self.terminal.show_history(history);
        cx.notify();
    }

    /// The cell with the cursor in the window, unless the user has scrolled it away.
    pub fn cursor_bounds(&self) -> Option<Bounds<Pixels>> {
        let cursor = self.terminal.cursor_position()?;
        let origin = self.origin + self.offset_of(cursor.line, cursor.column);
        Some(Bounds::new(origin, self.cell_size))
    }

    /// Where the cell lies in the terminal.
    fn offset_of(&self, line: usize, column: usize) -> Point<Pixels> {
        point(
            self.cell_size.width * column as f32,
            self.cell_size.height * line as f32,
        )
    }

    pub(crate) fn terminal(&self) -> &Terminal {
        &self.terminal
    }

    pub(crate) fn blink(&self) -> &Entity<Blink> {
        &self.blink
    }

    pub(crate) fn is_preview(&self) -> bool {
        self.preview.is_some()
    }

    pub(crate) fn marked_text(&self) -> Option<&str> {
        self.marked_text.as_deref()
    }

    /// Fits the terminal into `area`.
    pub(crate) fn fit(&mut self, area: Bounds<Pixels>, window: &Window, cx: &mut Context<Self>) {
        self.origin = area.origin;
        self.cell_size = self.cell_size_in(window);
        self.set_size(size_of(area.size, self.cell_size), cx);
    }

    fn cell_size_in(&self, window: &Window) -> Size<Pixels> {
        let settings = self.terminal.settings();
        cell_size(&settings.font, settings.font_size, window)
    }

    /// The rows and columns this terminal would have in an area of that size.
    pub fn size_in(&self, area: Size<Pixels>, window: &Window) -> TerminalSize {
        size_of(area, self.cell_size_in(window))
    }

    /// Changes the size of a terminal that is not drawn. One that is drawn takes
    /// its size from its place in the window.
    pub fn set_size(&mut self, size: TerminalSize, cx: &mut Context<Self>) {
        let size = size.at_least_minimum();
        if size == self.terminal.size() {
            return;
        }
        self.terminal.resize(size);
        if let Some(text) = &self.preview {
            // The new size has ended the selection.
            self.terminal.show_sample(text);
        }
        if self.pending_report.is_none() {
            self.pending_report = Some(cx.spawn(async move |view, cx| {
                cx.background_executor().timer(RESIZE_INTERVAL).await;
                // The view may be gone by now.
                view.update(cx, |view, cx| view.report_size(cx)).ok();
            }));
        }
    }

    fn report_size(&mut self, cx: &mut Context<Self>) {
        self.pending_report = None;
        // Observers have missed the change, which came while drawing.
        cx.notify();
        let size = self.terminal.size();
        if size != self.reported_size {
            self.reported_size = size;
            cx.emit(TerminalViewEvent::Resized(size));
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.held_key.repeats(event, cx) {
            cx.stop_propagation();
            return;
        }
        if let Some(pages) = pages_to_scroll(&event.keystroke)
            && !self.terminal.on_alternate_screen()
        {
            cx.stop_propagation();
            self.scroll(pages * i32::from(self.terminal.size().rows), cx);
            return;
        }
        if !self.input_enabled {
            return;
        }
        let input = UserInput::Key(event.clone());
        // Any other key is left to the platform.
        if self.bytes_for(&input, cx).is_some() {
            cx.stop_propagation();
            self.enter(input, cx);
        }
    }

    fn scroll_wheel(&mut self, event: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let turned = match event.delta {
            ScrollDelta::Lines(lines) => lines.y,
            ScrollDelta::Pixels(pixels) => pixels.y / self.cell_size.height,
        };
        // Windows reports `u32::MAX` lines when set to scroll a screen per notch.
        let screen = f32::from(self.terminal.size().rows);
        let turned = turned.clamp(-screen, screen);
        let turned_back = turned * self.scroll_remainder < 0.;
        if event.touch_phase == TouchPhase::Started || turned_back {
            self.scroll_remainder = 0.;
        }
        self.scroll_remainder += turned;
        let lines = self.scroll_remainder.trunc();
        self.scroll_remainder -= lines;
        let lines = lines as i32;
        if lines == 0 {
            return;
        }
        if self.terminal.wheel_sends_cursor_keys() {
            if self.input_enabled {
                self.prepare_for_input(cx);
                let bytes = wheel_bytes(lines, self.terminal.application_cursor_keys());
                cx.emit(TerminalViewEvent::Scrolled(bytes));
            }
        } else {
            self.scroll(lines, cx);
        }
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let kind = match event.click_count {
            0 | 1 => SelectionType::Simple,
            2 => SelectionType::Semantic,
            _ => SelectionType::Lines,
        };
        let position = self.screen_position(event.position);
        self.terminal.start_selection(kind, position);
        self.selecting = Some(Selecting {
            pointer: None,
            _edge_scrolling: cx.spawn(async move |view, cx| {
                loop {
                    cx.background_executor().timer(EDGE_SCROLL_INTERVAL).await;
                    let scrolled = view.update(cx, |view, cx| view.scroll_at_edge(cx));
                    if scrolled.is_err() {
                        break;
                    }
                }
            }),
        });
        cx.notify();
    }

    /// Follows the pointer wherever it goes, also outside of the view.
    pub(crate) fn mouse_moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !event.dragging() {
            self.mouse_released();
        }
        if let Some(selecting) = &mut self.selecting {
            selecting.pointer = Some(event.position);
            self.select_to_pointer(cx);
        }
    }

    pub(crate) fn mouse_released(&mut self) {
        self.selecting = None;
    }

    fn scroll_at_edge(&mut self, cx: &mut Context<Self>) {
        let Some(pointer) = self.dragged_to() else {
            return;
        };
        let lines = self.lines_beyond_edge(pointer);
        if lines != 0 {
            self.scroll(lines, cx);
        }
    }

    fn dragged_to(&self) -> Option<Point<Pixels>> {
        self.selecting.as_ref()?.pointer
    }

    fn select_to_pointer(&mut self, cx: &mut Context<Self>) {
        if let Some(pointer) = self.dragged_to() {
            let position = self.screen_position(pointer);
            self.terminal.extend_selection(position);
            cx.notify();
        }
    }

    /// The cell at a point of the window, or the closest one.
    fn screen_position(&self, pointer: Point<Pixels>) -> ScreenPosition {
        let TerminalSize { columns, rows, .. } = self.terminal.size();
        let offset = pointer - self.origin;
        let x = (offset.x / self.cell_size.width).clamp(0., columns.into());
        let y = (offset.y / self.cell_size.height).max(0.);
        let column = (x as usize).min(usize::from(columns) - 1);
        ScreenPosition {
            line: (y as usize).min(usize::from(rows) - 1),
            column,
            side: if x - column as f32 >= 0.5 {
                Side::Right
            } else {
                Side::Left
            },
        }
    }

    /// How many lines to scroll at once for a pointer that far beyond the edge,
    /// back into the history when positive.
    fn lines_beyond_edge(&self, pointer: Point<Pixels>) -> i32 {
        let line_height = self.cell_size.height;
        // The pointer cannot leave a window that ends with the screen, so the
        // outermost pixels count as beyond the edge.
        let top = self.origin.y + px(1.);
        let bottom = self.origin.y + line_height * f32::from(self.terminal.size().rows) - px(1.);
        if pointer.y < top {
            1 + ((top - pointer.y) / line_height) as i32
        } else if pointer.y >= bottom {
            -1 - ((pointer.y - bottom) / line_height) as i32
        } else {
            0
        }
    }

    fn copy(&mut self, _: &Copy, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.terminal.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste(&mut self, _: &Paste, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.enter(UserInput::Paste(text), cx);
        }
    }

    fn scroll(&mut self, lines: i32, cx: &mut Context<Self>) {
        self.terminal.scroll(lines);
        self.select_to_pointer(cx);
        cx.notify();
    }

    /// Brings the place where input appears into view and ends the selection.
    fn prepare_for_input(&mut self, cx: &mut Context<Self>) {
        self.terminal.clear_selection();
        self.terminal.scroll_to_end();
        self.restart_blinking(cx);
        cx.notify();
    }

    /// Keeps the cursor in sight while something happens.
    fn restart_blinking(&self, cx: &mut Context<Self>) {
        self.blink.update(cx, |blink, _| blink.restart());
    }
}

/// The text of a Snippet without what would run it at its end.
fn without_line_end(text: &str) -> &str {
    text.trim_end_matches(LINE_BREAKS)
}

/// How many cells fit into an area, and how many pixels they cover.
fn size_of(area: Size<Pixels>, cell_size: Size<Pixels>) -> TerminalSize {
    // The tolerance keeps a cell that fits exactly despite rounding.
    let cells = |length: Pixels, cell: Pixels| (length / cell + 0.01) as u16;
    let mut size = TerminalSize {
        columns: cells(area.width, cell_size.width),
        rows: cells(area.height, cell_size.height),
        pixel_width: 0,
        pixel_height: 0,
    }
    .at_least_minimum();
    size.pixel_width = f32::from(cell_size.width * f32::from(size.columns)) as u16;
    size.pixel_height = f32::from(cell_size.height * f32::from(size.rows)) as u16;
    size
}

impl EventEmitter<TerminalViewEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.is_preview() {
            return div()
                .id("terminal-preview")
                .test_support()
                .role(Role::Image)
                .aria_label("Preview of the terminal")
                .size_full()
                .child(TerminalElement::new(cx.entity()));
        }
        div()
            .id("terminal")
            .test_support()
            .role(Role::Terminal)
            .aria_label("Terminal")
            .size_full()
            .cursor_text()
            .track_focus(&self.focus_handle)
            .key_context(if self.input_enabled {
                INPUT_KEY_CONTEXT
            } else {
                KEY_CONTEXT
            })
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(|view, event: &KeyUpEvent, _, _| {
                view.held_key.release(event);
            }))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_scroll(cx.listener(Self::scroll_wheel))
            .child(TerminalElement::new(cx.entity()))
    }
}

/// Receives the text of the platform's keyboard layouts and input methods.
///
/// A terminal has no text to edit, so the only document the platform sees is
/// the marked text, and the ranges it asks to replace do not matter.
impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _range: Range<usize>,
        _adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        // Without a selection the platform does not ask where to put the
        // window of an input method.
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_text
            .as_ref()
            .map(|text| 0..text.encode_utf16().count())
    }

    /// Ends the composition and accepts its text.
    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.marked_text.take() {
            self.enter(UserInput::Text(text), cx);
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_text = None;
        self.enter(UserInput::Text(text.to_owned()), cx);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_text =
            (self.input_enabled && !new_text.is_empty()).then(|| new_text.to_owned());
        if self.marked_text.is_some() {
            self.prepare_for_input(cx);
        }
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let cursor = self.terminal.cursor_position()?;
        let offset = self.offset_of(cursor.line, cursor.column + range.start);
        Some(Bounds::new(element_bounds.origin + offset, self.cell_size))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }

    fn accepts_text_input(&self, _window: &mut Window, _cx: &mut Context<Self>) -> bool {
        self.input_enabled
    }
}
