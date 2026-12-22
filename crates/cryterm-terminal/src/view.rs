use std::{ops::Range, time::Duration};

use gpui_kit::{
    App, Bounds, Context, EntityInputHandler, EventEmitter, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, Pixels, Point, Render, Role, Size, Subscription, Task, TestSupportExt,
    UTF16Selection, Window, div, point, prelude::*,
};

use crate::{
    Terminal, TerminalEvent, TerminalSize,
    element::TerminalElement,
    keys::{KEY_CONTEXT, key_bytes, reserve_keys},
};

/// How long size changes are collected before the last one is reported.
const RESIZE_INTERVAL: Duration = Duration::from_millis(50);

/// What the view asks of its owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalViewEvent {
    /// Bytes to send to the program, typed by the user or as a reply.
    Input(Vec<u8>),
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
    /// Text of a dead key or input method that is not finished yet.
    marked_text: Option<String>,
    cell_size: Size<Pixels>,
    reported_size: TerminalSize,
    pending_report: Option<Task<()>>,
    _subscriptions: [Subscription; 3],
}

impl TerminalView {
    /// The terminal has 80 columns and 24 rows until it is first drawn.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        reserve_keys(cx);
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
                cx.notify();
            }),
            cx.observe_window_activation(window, |_, _, cx| cx.notify()),
        ];
        Self {
            terminal: Terminal::new(size),
            focus_handle,
            input_enabled: true,
            marked_text: None,
            cell_size: Size::default(),
            reported_size: size,
            pending_report: None,
            _subscriptions: subscriptions,
        }
    }

    /// Shows output of the program. A character or control sequence may be
    /// split across calls.
    pub fn feed(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        for event in self.terminal.feed(bytes) {
            match event {
                TerminalEvent::Reply(bytes) => cx.emit(TerminalViewEvent::Input(bytes)),
                TerminalEvent::TitleChanged(title) => {
                    cx.emit(TerminalViewEvent::TitleChanged(title))
                }
                TerminalEvent::Bell => {}
            }
        }
        cx.notify();
    }

    /// Whether the user can type. Replies to the program are sent either way.
    pub fn set_input_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.input_enabled = enabled;
        self.marked_text = None;
        cx.notify();
    }

    /// The size of the terminal, which may be ahead of the last
    /// [`TerminalViewEvent::Resized`].
    pub fn size(&self) -> TerminalSize {
        self.terminal.size()
    }

    /// The visible lines, separated by `\n`, without spaces at their ends.
    pub fn screen_text(&self) -> String {
        self.terminal.screen_text()
    }

    pub(crate) fn terminal(&self) -> &Terminal {
        &self.terminal
    }

    pub(crate) fn marked_text(&self) -> Option<&str> {
        self.marked_text.as_deref()
    }

    /// Fits the terminal into `area`.
    pub(crate) fn fit(
        &mut self,
        area: Size<Pixels>,
        cell_size: Size<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.cell_size = cell_size;
        // The tolerance keeps a cell that fits exactly despite rounding.
        let cells = |length: Pixels, cell: Pixels| (length / cell + 0.01) as u16;
        let columns = cells(area.width, cell_size.width).max(2);
        let rows = cells(area.height, cell_size.height).max(1);
        let size = TerminalSize {
            columns,
            rows,
            pixel_width: f32::from(cell_size.width * f32::from(columns)) as u16,
            pixel_height: f32::from(cell_size.height * f32::from(rows)) as u16,
        };
        if size == self.terminal.size() {
            return;
        }
        self.terminal.resize(size);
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
        let size = self.terminal.size();
        if size != self.reported_size {
            self.reported_size = size;
            cx.emit(TerminalViewEvent::Resized(size));
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.input_enabled {
            return;
        }
        let os = cx.platform_info().os;
        if let Some(bytes) = key_bytes(event, self.terminal.application_cursor_keys(), os) {
            cx.stop_propagation();
            cx.emit(TerminalViewEvent::Input(bytes));
        }
    }

    fn send_text(&self, text: &str, cx: &mut Context<Self>) {
        if self.input_enabled && !text.is_empty() {
            cx.emit(TerminalViewEvent::Input(text.as_bytes().to_vec()));
        }
    }
}

impl EventEmitter<TerminalViewEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("terminal")
            .test_support()
            .role(Role::Terminal)
            .aria_label("Terminal")
            .size_full()
            .cursor_text()
            .track_focus(&self.focus_handle)
            .key_context(KEY_CONTEXT)
            .on_key_down(cx.listener(Self::key_down))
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
            self.send_text(&text, cx);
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
        self.send_text(text, cx);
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
        let column = cursor.column + range.start;
        let offset = point(
            self.cell_size.width * column as f32,
            self.cell_size.height * cursor.line as f32,
        );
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
