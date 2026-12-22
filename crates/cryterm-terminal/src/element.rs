use alacritty_terminal::vte::ansi::{CursorShape, Rgb};
use cryterm_ui::tokens;
use gpui_kit::{
    App, BorderStyle, Bounds, ContentMask, Element, ElementId, ElementInputHandler, Entity,
    Focusable, Font, FontFeatures, FontStyle, FontWeight, GlobalElementId, Hsla,
    InspectorElementId, LayoutId, MouseButton, MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels,
    Point, ShapedLine, Size, StrikethroughStyle, Style, TextAlign, TextRun, UnderlineStyle, Window,
    component::ActiveTheme, fill, font, outline, point, px, relative, rgb, size,
};

use crate::{
    TerminalView,
    glyphs::{self, Shape},
    terminal::{CellStyle, ScreenCell, Terminal},
};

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

fn terminal_font(cx: &App) -> Font {
    Font {
        features: FontFeatures::disable_ligatures(),
        ..font(cx.theme().mono_font_family.clone())
    }
}

/// The size of a cell, in whole pixels of the screen so that neighbors touch.
fn cell_size(font: &Font, window: &Window) -> Size<Pixels> {
    let text_system = window.text_system();
    let font_id = text_system.resolve_font(font);
    let width = text_system.em_layout_width(font_id, FONT_SIZE);
    let height =
        text_system.ascent(font_id, FONT_SIZE) + text_system.descent(font_id, FONT_SIZE).abs();
    let scale = window.scale_factor();
    let pixels = |length: f32| px(length.max(1.) / scale);
    size(
        pixels((f32::from(width) * scale).round()),
        pixels((f32::from(height) * scale).ceil()),
    )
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
                    .chain(cell.zero_width)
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
}

impl Painter {
    fn cells(&self, line: usize, column: usize, columns: usize) -> Bounds<Pixels> {
        let offset = point(
            self.cell.width * column as f32,
            self.cell.height * line as f32,
        );
        let size = size(self.cell.width * columns as f32, self.cell.height);
        Bounds::new(self.origin + offset, size)
    }

    /// The visible cells as runs. A filled cursor sets the colors of its cell.
    fn runs(&self, terminal: &Terminal, filled_cursor: bool, window: &Window) -> Vec<Run> {
        let scale = window.scale_factor();
        let pixels = |length: Pixels| (f32::from(length) * scale).round() as i32;
        let (width, height) = (pixels(self.cell.width), pixels(self.cell.height));
        let cursor = terminal.cursor().filter(|_| filled_cursor);
        let mut runs: Vec<Run> = Vec::new();
        for mut cell in terminal.cells() {
            if let Some(cursor) = cursor
                && (cursor.position.line, cursor.position.column) == (cell.line, cell.column)
            {
                cell.style.background = Some(cursor.color);
                cell.style.foreground = terminal.background();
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
        let ascent = window.text_system().ascent(font_id, FONT_SIZE);
        if let Some(color) = run.style.underline {
            let style = UnderlineStyle {
                thickness: px(1.),
                color: Some(hsla(color)),
                wavy: run.style.wavy_underline,
            };
            let below_text = point(px(0.), ascent + px(1.));
            window.paint_underline(bounds.origin + below_text, bounds.size.width, &style);
        }
        if run.style.strikethrough {
            let style = StrikethroughStyle {
                thickness: px(1.),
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
            .shape_line(text.to_owned().into(), FONT_SIZE, &[run], cell_width)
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

    fn paint_cursor(&self, terminal: &Terminal, focused: bool, window: &mut Window) {
        let Some(cursor) = terminal.cursor() else {
            return;
        };
        let position = cursor.position;
        let cell = self.cells(position.line, position.column, position.columns);
        let color = hsla(cursor.color);
        match cursor.shape {
            // The cell itself is filled.
            CursorShape::Block if focused => {}
            CursorShape::Block | CursorShape::HollowBlock => {
                window.paint_quad(outline(cell, color, BorderStyle::Solid));
            }
            CursorShape::Underline => {
                let top = point(cell.left(), cell.bottom() - CURSOR_THICKNESS);
                let size = size(cell.size.width, CURSOR_THICKNESS);
                window.paint_quad(fill(Bounds::new(top, size), color));
            }
            CursorShape::Beam => {
                let size = size(CURSOR_THICKNESS, cell.size.height);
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
        let style = Style {
            size: size(relative(1.).into(), relative(1.).into()),
            ..Style::default()
        };
        (window.request_layout(style, None, cx), ())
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
        let cell = cell_size(&terminal_font(cx), window);
        self.view.update(cx, |view, cx| view.fit(bounds, cell, cx));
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
        let focus_handle = self.view.focus_handle(cx);
        let input_handler = ElementInputHandler::new(bounds, self.view.clone());
        window.handle_input(&focus_handle, input_handler, cx);
        self.follow_pointer(window);

        let focused = focus_handle.is_focused(window) && window.is_window_active();
        let scale = window.scale_factor();
        let snap = |position: Pixels| px((f32::from(position) * scale).round() / scale);
        let font = terminal_font(cx);
        let painter = Painter {
            origin: bounds.origin.map(snap),
            cell: cell_size(&font, window),
            font,
        };
        self.view.clone().update(cx, |view, cx| {
            let terminal = view.terminal();
            let marked_text = view.marked_text();
            let filled_cursor = focused
                && marked_text.is_none()
                && terminal
                    .cursor()
                    .is_some_and(|cursor| cursor.shape == CursorShape::Block);
            let runs = painter.runs(terminal, filled_cursor, window);
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                window.paint_quad(fill(bounds, hsla(terminal.background())));
                for run in &runs {
                    if let Some(background) = run.style.background {
                        let cells = painter.cells(run.line, run.column, run.columns);
                        window.paint_quad(fill(cells, hsla(background)));
                    }
                }
                for run in &runs {
                    painter.paint_run(run, window, cx);
                }
                match marked_text {
                    Some(text) => painter.paint_marked_text(text, terminal, bounds, window, cx),
                    None => painter.paint_cursor(terminal, focused, window),
                }
            });
        });
    }
}
