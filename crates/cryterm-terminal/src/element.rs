use alacritty_terminal::vte::ansi::{CursorShape, Rgb};
use cryterm_ui::tokens;
use gpui_kit::{
    App, BorderStyle, Bounds, ContentMask, Element, ElementId, ElementInputHandler, Entity,
    Focusable, Font, FontFeatures, FontStyle, FontWeight, GlobalElementId, Hsla,
    InspectorElementId, LayoutId, MouseButton, MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels,
    Point, ShapedLine, SharedString, Size, StrikethroughStyle, Style, TextAlign, TextRun,
    UnderlineStyle, Window, fill, font, outline, point, px, relative, rgb, size,
};

use crate::{
    Monitor, TerminalView,
    glyphs::{self, Shape},
    terminal::{CellStyle, Cursor, ScreenCell, Terminal, TerminalSize},
};

/// The font size at which strokes have their full thickness.
const FONT_SIZE: Pixels = tokens::FONT_SIZE_TERMINAL;

/// How thick cursors that do not fill their cell are.
const CURSOR_THICKNESS: Pixels = px(2.);

/// Draws the visible lines of a [`TerminalView`] and receives its text input.
pub(crate) struct TerminalElement {
    view: Entity<TerminalView>,
}

impl TerminalElement {
    pub(crate) fn new(view: Entity<TerminalView>) -> Self {
        Self { view }
    }

    /// Reports the mouse to the view even when it leaves it, which the handlers
    /// of a `div` do not.
    fn follow_pointer(&self, window: &mut Window) {
        let view = self.view.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if phase.bubble() {
                view.update(cx, |view, cx| view.mouse_moved(event, cx));
            }
        });
        let view = self.view.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase.bubble() && event.button == MouseButton::Left {
                view.update(cx, |view, _| view.mouse_released());
            }
        });
    }
}

fn terminal_font(family: &SharedString) -> Font {
    Font {
        features: FontFeatures::disable_ligatures(),
        ..font(family.clone())
    }
}

/// The size of a cell, in whole pixels of the screen so that neighbors touch.
pub(crate) fn cell_size(family: &SharedString, font_size: Pixels, window: &Window) -> Size<Pixels> {
    let text_system = window.text_system();
    let font_id = text_system.resolve_font(&terminal_font(family));
    let width = text_system.em_layout_width(font_id, font_size);
    let height =
        text_system.ascent(font_id, font_size) + text_system.descent(font_id, font_size).abs();
    let scale = window.scale_factor();
    let pixels = |length: f32| px(length.max(1.) / scale);
    size(
        pixels((f32::from(width) * scale).round()),
        pixels((f32::from(height) * scale).ceil()),
    )
}

fn fill_parent(window: &mut Window, cx: &mut App) -> LayoutId {
    let style = Style {
        size: size(relative(1.).into(), relative(1.).into()),
        ..Style::default()
    };
    window.request_layout(style, None, cx)
}

/// Neighboring cells of a line that look the same.
struct Run {
    line: usize,
    column: usize,
    columns: usize,
    style: CellStyle,
    pieces: Vec<Piece>,
}

/// What a run shows from `column` on.
struct Piece {
    column: usize,
    content: Content,
}

enum Content {
    /// One character per cell.
    Ascii(String),
    /// A single character, which may come from a font with other widths.
    Character(String),
    Shape(Shape),
}

impl Run {
    fn new(cell: &ScreenCell) -> Self {
        Self {
            line: cell.line,
            column: cell.column,
            columns: 0,
            style: cell.style,
            pieces: Vec::new(),
        }
    }

    fn continues_with(&self, cell: &ScreenCell) -> bool {
        self.line == cell.line
            && self.column + self.columns == cell.column
            && self.style == cell.style
    }

    /// Appends a cell of `width` x `height` screen pixels.
    fn push(&mut self, cell: &ScreenCell, width: i32, height: i32) {
        self.columns += cell.columns;
        if cell.style.hidden {
            return;
        }
        let content = if !cell.zero_width.is_empty() {
            Content::Character(
                std::iter::once(&cell.character)
                    .chain(&cell.zero_width)
                    .collect(),
            )
        } else if cell.character.is_ascii() {
            if let Some(Piece {
                content: Content::Ascii(text),
                ..
            }) = self.pieces.last_mut()
            {
                text.push(cell.character);
                return;
            }
            Content::Ascii(cell.character.into())
        } else if let Some(shape) = glyphs::shape(cell.character, width, height) {
            Content::Shape(shape)
        } else {
            Content::Character(cell.character.into())
        };
        self.pieces.push(Piece {
            column: cell.column,
            content,
        });
    }
}

/// Draws into the cells of a terminal.
struct Painter {
    origin: Point<Pixels>,
    cell: Size<Pixels>,
    font: Font,
    font_size: Pixels,
}

impl Painter {
    /// Scales a terminal of `size` so that it just fits into `area`. Its cells
    /// need not be whole pixels then.
    fn fitting(
        size: TerminalSize,
        area: Bounds<Pixels>,
        family: &SharedString,
        window: &Window,
    ) -> Self {
        let cell = cell_size(family, FONT_SIZE, window);
        let width = area.size.width / (cell.width * f32::from(size.columns));
        let height = area.size.height / (cell.height * f32::from(size.rows));
        let scale = width.min(height);
        // Every font size has its own glyphs in the cache, so there are only
        // steps, and the text must not outgrow its cells.
        let half_pixels = (f32::from(FONT_SIZE) * scale * 2.).floor().max(1.);
        Self {
            origin: area.origin,
            cell: cell.map(|length| length * scale),
            font: terminal_font(family),
            font_size: px(half_pixels / 2.),
        }
    }

    /// The thickness of a stroke that is `thickness` at [`FONT_SIZE`], but at
    /// least one pixel of the screen.
    fn stroke(&self, thickness: Pixels, window: &Window) -> Pixels {
        (thickness * (self.font_size / FONT_SIZE)).max(px(1. / window.scale_factor()))
    }

    fn cells(&self, line: usize, column: usize, columns: usize) -> Bounds<Pixels> {
        let offset = point(
            self.cell.width * column as f32,
            self.cell.height * line as f32,
        );
        let size = size(self.cell.width * columns as f32, self.cell.height);
        Bounds::new(self.origin + offset, size)
    }

    /// The visible cells as runs. A filled cursor sets the colors of its cell.
    fn runs(
        &self,
        cells: impl Iterator<Item = ScreenCell>,
        filled_cursor: Option<Cursor>,
        background: Rgb,
        window: &Window,
    ) -> Vec<Run> {
        let scale = window.scale_factor();
        // Rounds like `Window::paint_quad`, so that drawn characters meet even
        // when their cells are not whole pixels.
        let pixel = |position: Pixels| (f32::from(position) * scale - 0.5).ceil() as i32;
        let mut runs: Vec<Run> = Vec::new();
        for mut cell in cells {
            let bounds = self.cells(cell.line, cell.column, 1);
            let width = pixel(bounds.right()) - pixel(bounds.left());
            let height = pixel(bounds.bottom()) - pixel(bounds.top());
            if let Some(cursor) = filled_cursor
                && (cursor.position.line, cursor.position.column) == (cell.line, cell.column)
            {
                cell.style.background = Some(cursor.color);
                cell.style.foreground = background;
            }
            match runs.last_mut() {
                Some(run) if run.continues_with(&cell) => run.push(&cell, width, height),
                _ => {
                    let mut run = Run::new(&cell);
                    run.push(&cell, width, height);
                    runs.push(run);
                }
            }
        }
        runs
    }

    fn paint_runs(
        &self,
        runs: &[Run],
        area: Bounds<Pixels>,
        background: Rgb,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.paint_quad(fill(area, hsla(background)));
        for run in runs {
            if let Some(background) = run.style.background {
                let cells = self.cells(run.line, run.column, run.columns);
                window.paint_quad(fill(cells, hsla(background)));
            }
        }
        for run in runs {
            self.paint_run(run, window, cx);
        }
    }

    fn paint_run(&self, run: &Run, window: &mut Window, cx: &mut App) {
        let color = hsla(run.style.foreground);
        for piece in &run.pieces {
            let origin = self.cells(run.line, piece.column, 1).origin;
            match &piece.content {
                Content::Ascii(text) if text.trim_matches(' ').is_empty() => {}
                Content::Ascii(text) => {
                    let line = self.shape_text(text, run.style, Some(self.cell.width), window);
                    self.paint_text(&line, origin, window, cx);
                }
                Content::Character(text) => {
                    let line = self.shape_text(text, run.style, None, window);
                    self.paint_text(&line, origin, window, cx);
                }
                Content::Shape(shape) => paint_shape(shape, origin, color, window),
            }
        }
        self.paint_lines(run, window);
    }

    /// Underlines and strikes out whole cells, whatever is in them.
    fn paint_lines(&self, run: &Run, window: &mut Window) {
        let bounds = self.cells(run.line, run.column, run.columns);
        let font_id = window.text_system().resolve_font(&self.font);
        let ascent = window.text_system().ascent(font_id, self.font_size);
        let thickness = self.stroke(px(1.), window);
        if let Some(color) = run.style.underline {
            let style = UnderlineStyle {
                thickness,
                color: Some(hsla(color)),
                wavy: run.style.wavy_underline,
            };
            let below_text = point(px(0.), ascent + thickness);
            window.paint_underline(bounds.origin + below_text, bounds.size.width, &style);
        }
        if run.style.strikethrough {
            let style = StrikethroughStyle {
                thickness,
                color: Some(hsla(run.style.foreground)),
            };
            let through_text = point(px(0.), ascent * 0.7);
            window.paint_strikethrough(bounds.origin + through_text, bounds.size.width, &style);
        }
    }

    fn shape_text(
        &self,
        text: &str,
        style: CellStyle,
        cell_width: Option<Pixels>,
        window: &Window,
    ) -> ShapedLine {
        let mut font = self.font.clone();
        if style.bold {
            font.weight = FontWeight::BOLD;
        }
        if style.italic {
            font.style = FontStyle::Italic;
        }
        let run = TextRun {
            len: text.len(),
            font,
            color: hsla(style.foreground),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window
            .text_system()
            .shape_line(text.to_owned().into(), self.font_size, &[run], cell_width)
    }

    fn paint_text(
        &self,
        line: &ShapedLine,
        origin: Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let painted = line.paint(origin, self.cell.height, TextAlign::Left, None, window, cx);
        if let Err(error) = painted {
            tracing::error!(%error, "Failed to paint terminal text");
        }
    }

    fn paint_cursor(&self, cursor: Cursor, focused: bool, window: &mut Window) {
        let position = cursor.position;
        let cell = self.cells(position.line, position.column, position.columns);
        let color = hsla(cursor.color);
        let thickness = self.stroke(CURSOR_THICKNESS, window);
        match cursor.shape {
            // The cell itself is filled.
            CursorShape::Block if focused => {}
            CursorShape::Block | CursorShape::HollowBlock => {
                window.paint_quad(outline(cell, color, BorderStyle::Solid));
            }
            CursorShape::Underline => {
                let top = point(cell.left(), cell.bottom() - thickness);
                let size = size(cell.size.width, thickness);
                window.paint_quad(fill(Bounds::new(top, size), color));
            }
            CursorShape::Beam => {
                let size = size(thickness, cell.size.height);
                window.paint_quad(fill(Bounds::new(cell.origin, size), color));
            }
            CursorShape::Hidden => {}
        }
    }

    /// Shows the text of an unfinished dead key or input method at the cursor.
    fn paint_marked_text(
        &self,
        text: &str,
        terminal: &Terminal,
        area: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(position) = terminal.cursor_position() else {
            return;
        };
        let style = CellStyle {
            foreground: terminal.foreground(),
            background: None,
            bold: false,
            italic: false,
            underline: None,
            wavy_underline: false,
            strikethrough: false,
            hidden: false,
        };
        let line = self.shape_text(text, style, None, window);
        let mut bounds = self.cells(position.line, position.column, 1);
        bounds.size.width = line.width();
        // Keep the end of long text in view.
        bounds.origin.x = bounds
            .origin
            .x
            .min(area.right() - line.width())
            .max(area.left());
        window.paint_quad(fill(bounds, hsla(terminal.background())));
        self.paint_text(&line, bounds.origin, window, cx);
        let underline = UnderlineStyle {
            thickness: px(1.),
            color: Some(hsla(terminal.foreground())),
            wavy: false,
        };
        let below_text = point(bounds.left(), bounds.bottom() - px(2.));
        window.paint_underline(below_text, line.width(), &underline);
    }
}

fn hsla(Rgb { r, g, b }: Rgb) -> Hsla {
    rgb(u32::from_be_bytes([0, r, g, b])).into()
}

fn paint_shape(shape: &Shape, origin: Point<Pixels>, color: Hsla, window: &mut Window) {
    let scale = window.scale_factor();
    let at = |x: f32, y: f32| origin + point(px(x / scale), px(y / scale));
    for part in &shape.rectangles {
        let bounds = Bounds::from_corners(
            at(part.left as f32, part.top as f32),
            at(part.right as f32, part.bottom as f32),
        );
        window.paint_quad(fill(bounds, color.opacity(shape.opacity)));
    }
    if shape.curves.is_empty() {
        return;
    }
    let mut path = PathBuilder::stroke(px(shape.thickness as f32 / scale));
    for curve in &shape.curves {
        path.move_to(at(curve.from.0, curve.from.1));
        path.curve_to(
            at(curve.to.0, curve.to.1),
            at(curve.towards.0, curve.towards.1),
        );
    }
    match path.build() {
        Ok(path) => window.paint_path(path, color),
        Err(error) => tracing::error!(%error, "Failed to build a box character"),
    }
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (fill_parent(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.view
            .update(cx, |view, cx| view.fit(bounds, window, cx));
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        _prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let is_preview = self.view.read(cx).is_preview();
        let focus_handle = self.view.focus_handle(cx);
        if !is_preview {
            let input_handler = ElementInputHandler::new(bounds, self.view.clone());
            window.handle_input(&focus_handle, input_handler, cx);
            self.follow_pointer(window);
        }

        let focused = is_preview || focus_handle.is_focused(window) && window.is_window_active();
        let scale = window.scale_factor();
        let snap = |position: Pixels| px((f32::from(position) * scale).round() / scale);
        self.view.clone().update(cx, |view, cx| {
            let terminal = view.terminal();
            let settings = terminal.settings();
            let painter = Painter {
                origin: bounds.origin.map(snap),
                cell: cell_size(&settings.font, settings.font_size, window),
                font: terminal_font(&settings.font),
                font_size: settings.font_size,
            };
            let marked_text = view.marked_text();
            let cursor = terminal.cursor();
            let blinks = focused
                && window.is_window_active()
                && view.is_input_enabled()
                && cursor.is_some_and(|cursor| cursor.blinks);
            let is_shown = view.blink().update(cx, |blink, cx| {
                if !blinks {
                    blink.restart();
                }
                !blinks || blink.draw(cx)
            });
            let cursor = cursor.filter(|_| is_shown);
            let background = terminal.background();
            let filled_cursor = cursor.filter(|cursor| {
                focused && marked_text.is_none() && cursor.shape == CursorShape::Block
            });
            let runs = painter.runs(terminal.cells(), filled_cursor, background, window);
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                painter.paint_runs(&runs, bounds, background, window, cx);
                if let Some(text) = marked_text {
                    painter.paint_marked_text(text, terminal, bounds, window, cx);
                } else if let Some(cursor) = cursor {
                    painter.paint_cursor(cursor, focused, window);
                }
            });
        });
    }
}

/// Draws a [`Monitor`] as large as fits into the area it gets, which it fills.
///
/// It takes no input, and one monitor may be drawn at several places.
pub struct MonitorElement {
    monitor: Entity<Monitor>,
}

impl MonitorElement {
    pub fn new(monitor: Entity<Monitor>) -> Self {
        Self { monitor }
    }
}

impl Element for MonitorElement {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (fill_parent(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        _prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.monitor.clone().update(cx, |monitor, cx| {
            let picture = monitor.picture();
            let painter = Painter::fitting(picture.size, bounds, &picture.font, window);
            let filled_cursor = picture
                .cursor
                .filter(|cursor| cursor.shape == CursorShape::Block);
            let cells = picture.cells.iter().cloned();
            let runs = painter.runs(cells, filled_cursor, picture.background, window);
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                painter.paint_runs(&runs, bounds, picture.background, window, cx);
                if let Some(cursor) = picture.cursor {
                    painter.paint_cursor(cursor, true, window);
                }
            });
        });
    }
}
