use std::{cell::RefCell, rc::Rc, time::Duration};

use cryterm_terminal::{TerminalView, TerminalViewEvent};
use gpui_kit::{
    AnyWindowHandle, AppContext, Bounds, ElementInputHandler, Entity, Focusable, Hsla, InputEvent,
    KeyDownEvent, Keystroke, OperatingSystem, Pixels, PlatformInfo, PlatformTarget, Size,
    TestAppContext, Window, WindowBounds, WindowOptions, point, px, rgb, size,
    test::{TestInput, TestWindowExt},
};

/// A focused terminal in a window without a screen.
struct Fixture {
    window: AnyWindowHandle,
    view: Entity<TerminalView>,
    events: Rc<RefCell<Vec<TerminalViewEvent>>>,
}

impl Fixture {
    async fn open(cx: &mut TestAppContext) -> Self {
        cx.update(gpui_kit::init);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(0.), px(0.)),
                size(px(800.), px(600.)),
            ))),
            ..Default::default()
        };
        let (window, view) = cx
            .update(|cx| {
                gpui_kit::open_window(options, cx, |window, cx| {
                    cx.new(|cx| TerminalView::new(window, cx))
                })
            })
            .await
            .expect("open a window");
        let events = Rc::new(RefCell::new(Vec::new()));
        cx.update(|cx| {
            let events = events.clone();
            cx.subscribe(&view, move |_, event: &TerminalViewEvent, _| {
                events.borrow_mut().push(event.clone())
            })
            .detach();
        });
        let fixture = Self {
            window,
            view,
            events,
        };
        // One logical pixel per screen pixel keeps the numbers below whole.
        cx.simulate_window_scale_factor_change(window, 1.);
        fixture.update(cx, |view, window, cx| {
            window.activate_window();
            window.focus(&view.focus_handle(cx), cx);
            window.render_frame(cx);
        });
        fixture.settle(cx);
        fixture.events.take();
        fixture
    }

    fn update<R>(
        &self,
        cx: &mut TestAppContext,
        change: impl FnOnce(&Entity<TerminalView>, &mut Window, &mut gpui_kit::App) -> R,
    ) -> R {
        cx.update_window(self.window, |_, window, cx| change(&self.view, window, cx))
            .expect("the window is open")
    }

    /// Lets every timer of the view run out.
    fn settle(&self, cx: &mut TestAppContext) {
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
    }

    fn feed(&self, bytes: impl AsRef<[u8]>, cx: &mut TestAppContext) {
        self.view
            .update(cx, |view, cx| view.feed(bytes.as_ref(), cx));
    }

    /// Presses a key like the operating system does: text the view leaves alone
    /// goes on to its input handler. The syntax is `alt-l->@` for a key that
    /// types a character.
    fn press(&self, key: &'static str, cx: &mut TestAppContext) {
        let keystroke = Keystroke::parse(key).expect("a valid keystroke");
        self.update(cx, |_, window, cx| {
            window.render_frame(cx);
            window.dispatch_keystroke(keystroke, cx);
        });
    }

    /// Everything the view has sent since the last call, joined.
    fn sent(&self) -> String {
        let bytes = self
            .events
            .take()
            .into_iter()
            .flat_map(|event| match event {
                TerminalViewEvent::Input(bytes) => bytes,
                other => panic!("expected input, got {other:?}"),
            })
            .collect();
        String::from_utf8(bytes).expect("the input is UTF-8")
    }

    fn assert_keys(&self, keys: &[(&'static str, &str)], cx: &mut TestAppContext) {
        for (key, bytes) in keys {
            self.press(key, cx);
            assert_eq!(self.sent(), *bytes, "{key}");
        }
    }

    fn resize_window(&self, size: Size<Pixels>, cx: &mut TestAppContext) {
        cx.simulate_window_resize(self.window, size);
        self.update(cx, |_, window, cx| window.render_frame(cx));
    }
}

fn run_on(os: OperatingSystem, cx: &mut TestAppContext) {
    cx.set_platform_info(PlatformInfo {
        os,
        target: PlatformTarget::Native,
    });
}

const DESKTOPS: [OperatingSystem; 3] = [
    OperatingSystem::Mac,
    OperatingSystem::Windows,
    OperatingSystem::Linux,
];

#[gpui_kit::test]
async fn sends_typed_text_once(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    for os in DESKTOPS {
        run_on(os, cx);
        terminal.assert_keys(
            &[
                ("a", "a"),
                ("shift-a->A", "A"),
                ("ö->ö", "ö"),
                ("space", " "),
                ("ê->ê", "ê"),
            ],
            cx,
        );
    }
}

#[gpui_kit::test]
async fn sends_the_usual_bytes_for_special_keys(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    for os in DESKTOPS {
        run_on(os, cx);
        terminal.assert_keys(
            &[
                ("enter", "\r"),
                ("shift-enter", "\r"),
                ("alt-enter", "\x1b\r"),
                ("tab", "\t"),
                ("shift-tab", "\x1b[Z"),
                ("escape", "\x1b"),
                ("backspace", "\x7f"),
                ("ctrl-backspace", "\x08"),
                ("alt-backspace", "\x1b\x7f"),
                ("up", "\x1b[A"),
                ("down", "\x1b[B"),
                ("right", "\x1b[C"),
                ("left", "\x1b[D"),
                ("home", "\x1b[H"),
                ("end", "\x1b[F"),
                ("insert", "\x1b[2~"),
                ("delete", "\x1b[3~"),
                ("pageup", "\x1b[5~"),
                ("pagedown", "\x1b[6~"),
                ("ctrl-right", "\x1b[1;5C"),
                ("alt-left", "\x1b[1;3D"),
                ("shift-up", "\x1b[1;2A"),
                ("ctrl-shift-end", "\x1b[1;6F"),
                ("ctrl-delete", "\x1b[3;5~"),
                ("f1", "\x1bOP"),
                ("f4", "\x1bOS"),
                ("f5", "\x1b[15~"),
                ("f6", "\x1b[17~"),
                ("f10", "\x1b[21~"),
                ("f11", "\x1b[23~"),
                ("f12", "\x1b[24~"),
                ("f15", "\x1b[28~"),
                ("f20", "\x1b[34~"),
                ("shift-f1", "\x1b[1;2P"),
                ("ctrl-f5", "\x1b[15;5~"),
            ],
            cx,
        );
    }
}

#[gpui_kit::test]
async fn sends_application_cursor_keys_when_the_program_wants_them(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    terminal.feed("\x1b[?1h", cx);
    terminal.assert_keys(
        &[
            ("up", "\x1bOA"),
            ("left", "\x1bOD"),
            ("home", "\x1bOH"),
            ("end", "\x1bOF"),
            ("ctrl-up", "\x1b[1;5A"),
        ],
        cx,
    );
    terminal.feed("\x1b[?1l", cx);
    terminal.assert_keys(&[("up", "\x1b[A")], cx);
}

#[gpui_kit::test]
async fn sends_control_characters_for_ctrl_combinations(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    for os in DESKTOPS {
        run_on(os, cx);
        terminal.assert_keys(
            &[
                ("ctrl-a", "\x01"),
                ("ctrl-c", "\x03"),
                ("ctrl-d", "\x04"),
                ("ctrl-z", "\x1a"),
                ("ctrl-shift-r", "\x12"),
                ("ctrl-space", "\0"),
                // Windows reports the space it would type.
                ("ctrl-space-> ", "\0"),
                ("ctrl-[", "\x1b"),
                ("ctrl-\\", "\x1c"),
                ("ctrl-]", "\x1d"),
                ("ctrl-_", "\x1f"),
                // Digits stand in where a layout has the brackets behind AltGr.
                ("ctrl-3", "\x1b"),
                ("ctrl-4", "\x1c"),
                ("ctrl-7", "\x1f"),
                ("ctrl-alt-a", "\x1b\x01"),
                ("ctrl-ö", ""),
            ],
            cx,
        );
    }
}

#[gpui_kit::test]
async fn sends_alt_combinations_when_alt_types_nothing_of_its_own(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    run_on(OperatingSystem::Mac, cx);
    terminal.assert_keys(&[("alt-b", "\x1bb"), ("alt-shift-b", "\x1bB")], cx);
    // Windows and Linux report the plain character along with Alt.
    for os in [OperatingSystem::Windows, OperatingSystem::Linux] {
        run_on(os, cx);
        terminal.assert_keys(
            &[
                ("alt-b->b", "\x1bb"),
                ("alt-shift-b->B", "\x1bB"),
                ("alt-odiaeresis->ö", "\x1bö"),
                ("alt-.->.", "\x1b."),
                ("alt-space-> ", "\x1b "),
            ],
            cx,
        );
    }
}

/// The German layout, as each platform reports it.
#[gpui_kit::test]
async fn types_the_characters_behind_option_and_alt_gr(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;

    run_on(OperatingSystem::Mac, cx);
    terminal.assert_keys(
        &[
            ("alt-l->@", "@"),
            ("alt-7->|", "|"),
            ("alt-5->[", "["),
            ("alt-6->]", "]"),
            ("alt-8->{", "{"),
            ("alt-9->}", "}"),
            ("alt-/->\\", "\\"),
            ("alt-n->~", "~"),
        ],
        cx,
    );

    // Linux resolves AltGr itself and reports no modifier.
    run_on(OperatingSystem::Linux, cx);
    for character in ["@", "|", "[", "]", "{", "}", "\\", "~"] {
        terminal.update(cx, |_, window, cx| window.input(character, cx));
        assert_eq!(terminal.sent(), character);
    }

    // Windows reports Ctrl and Alt, and delivers the character separately.
    run_on(OperatingSystem::Windows, cx);
    for (key, character) in [
        ("ctrl-alt-q->@", "@"),
        ("ctrl-alt-<->|", "|"),
        ("ctrl-alt-8->[", "["),
        ("ctrl-alt-9->]", "]"),
        ("ctrl-alt-7->{", "{"),
        ("ctrl-alt-0->}", "}"),
        ("ctrl-alt-ß->\\", "\\"),
        ("ctrl-alt-+->~", "~"),
    ] {
        let event = KeyDownEvent {
            keystroke: Keystroke::parse(key).expect("a valid keystroke"),
            is_held: false,
            prefer_character_input: true,
        };
        let view = terminal.view.clone();
        terminal.update(cx, |_, window, cx| {
            let result = window.dispatch_event(event.to_platform_input(), cx);
            assert!(
                result.propagate,
                "Windows only types {key} if it is left alone"
            );
            let handler = ElementInputHandler::new(Bounds::default(), view);
            TestInput::new(handler, window).commit_text(character, cx);
        });
        assert_eq!(terminal.sent(), character, "{key}");
    }
}

#[gpui_kit::test]
async fn leaves_shortcuts_with_the_command_key_to_the_app(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    terminal.assert_keys(&[("cmd-k", ""), ("cmd-left", ""), ("cmd-enter", "")], cx);
}

#[gpui_kit::test]
async fn repeats_a_held_key(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    for os in DESKTOPS {
        run_on(os, cx);
        for (key, bytes) in [("j->j", "j"), ("down", "\x1b[B")] {
            let keystroke = Keystroke::parse(key).expect("a valid keystroke");
            let handled = terminal.update(cx, |_, window, cx| {
                let event = KeyDownEvent {
                    keystroke,
                    is_held: true,
                    prefer_character_input: false,
                };
                !window
                    .dispatch_event(event.to_platform_input(), cx)
                    .propagate
            });
            // Only macOS would open its accent popup for a repeated character.
            let expected = if os == OperatingSystem::Mac || key == "down" {
                bytes
            } else {
                ""
            };
            assert_eq!(terminal.sent(), expected, "{key} on {os:?}");
            assert_eq!(handled, !expected.is_empty(), "{key} on {os:?}");
        }
    }
}

/// Runs `steps` against the input handler, as the platform does while the user
/// composes a character.
fn compose(
    terminal: &Fixture,
    cx: &mut TestAppContext,
    steps: impl FnOnce(&mut TestInput, &mut gpui_kit::App),
) {
    let view = terminal.view.clone();
    terminal.update(cx, |_, window, cx| {
        let handler = ElementInputHandler::new(Bounds::default(), view);
        steps(&mut TestInput::new(handler, window), cx);
    });
}

#[gpui_kit::test]
async fn sends_a_dead_key_and_its_letter_as_one_character(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    compose(&terminal, cx, |input, cx| {
        input.compose_text(None, "^", Some(1..1), cx);
        assert_eq!(input.marked_text_range(cx), Some(0..1));
    });
    assert_eq!(terminal.sent(), "", "nothing is sent before the letter");
    compose(&terminal, cx, |input, cx| {
        input.commit_text("ê", cx);
        assert_eq!(input.marked_text_range(cx), None);
        input.unmark_text(cx);
    });
    assert_eq!(terminal.sent(), "ê");
}

#[gpui_kit::test]
async fn sends_composed_text_only_once_it_is_finished(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    compose(&terminal, cx, |input, cx| {
        input.compose_text(None, "に", None, cx);
        input.compose_text(None, "日本🦀", None, cx);
        assert_eq!(input.marked_text_range(cx), Some(0..4));
    });
    assert_eq!(terminal.sent(), "");

    // Ending the composition accepts its text.
    compose(&terminal, cx, |input, cx| input.unmark_text(cx));
    assert_eq!(terminal.sent(), "日本🦀");

    // An empty composition cancels it.
    compose(&terminal, cx, |input, cx| {
        input.compose_text(None, "x", None, cx);
        input.compose_text(None, "", None, cx);
        input.unmark_text(cx);
        input.commit_text("", cx);
    });
    terminal.settle(cx);
    assert_eq!(*terminal.events.borrow(), []);
}

#[gpui_kit::test]
async fn drops_unfinished_text_when_it_loses_the_focus(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    compose(&terminal, cx, |input, cx| {
        input.compose_text(None, "^", None, cx)
    });
    terminal.update(cx, |_, window, cx| {
        window.blur(cx);
        window.render_frame(cx);
    });
    terminal.settle(cx);
    compose(&terminal, cx, |input, cx| input.unmark_text(cx));
    assert_eq!(terminal.sent(), "");
}

#[gpui_kit::test]
async fn sends_nothing_while_input_is_disabled(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    let enable = |enabled, cx: &mut TestAppContext| {
        terminal
            .view
            .update(cx, |view, cx| view.set_input_enabled(enabled, cx));
    };
    compose(&terminal, cx, |input, cx| {
        input.compose_text(None, "^", None, cx)
    });
    enable(false, cx);
    terminal.assert_keys(&[("a", ""), ("enter", ""), ("ctrl-c", "")], cx);
    compose(&terminal, cx, |input, cx| {
        assert_eq!(input.marked_text_range(cx), None);
        input.compose_text(None, "^", None, cx);
        input.unmark_text(cx);
        input.commit_text("ê", cx);
    });
    assert_eq!(terminal.sent(), "");

    // A program still gets its answers.
    terminal.feed("\x1b[5n", cx);
    assert_eq!(terminal.sent(), "\x1b[0n");
    enable(true, cx);
    terminal.assert_keys(&[("a", "a"), ("enter", "\r")], cx);
}

#[gpui_kit::test]
async fn passes_on_replies_and_titles(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    terminal.feed("hello\x07\x1b[6n\x1b]2;vim\x07\x1b]2;\x07", cx);
    assert_eq!(
        terminal.events.take(),
        [
            TerminalViewEvent::Input(b"\x1b[1;6R".to_vec()),
            TerminalViewEvent::TitleChanged(Some("vim".into())),
            TerminalViewEvent::TitleChanged(None),
        ]
    );
    let text = terminal.view.read_with(cx, |view, _| view.screen_text());
    assert!(text.starts_with("hello\n"));
}

#[gpui_kit::test]
async fn takes_the_focus_when_clicked(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    terminal.update(cx, |view, window, cx| {
        window.blur(cx);
        window.render_frame(cx);
        assert!(!view.focus_handle(cx).is_focused(window));
        window.drag(point(px(50.), px(50.)), point(px(50.), px(50.)), cx);
        assert!(view.focus_handle(cx).is_focused(window));
    });
}

#[gpui_kit::test]
async fn reports_only_the_last_of_many_quick_size_changes(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    let current = |cx: &mut TestAppContext| terminal.view.read_with(cx, |view, _| view.size());
    let start = current(cx);
    // The headless font is 0.6 em wide: 8.4 px at size 14, so 8 whole pixels.
    assert_eq!((start.columns, start.pixel_width), (100, 800));

    for width in (200..=400).rev() {
        terminal.resize_window(size(px(width as f32), px(300.)), cx);
        cx.run_until_parked();
    }
    assert_eq!(*terminal.events.borrow(), [], "still changing");
    terminal.settle(cx);
    let end = current(cx);
    assert_eq!((end.columns, end.pixel_width), (25, 200));
    assert!(end.rows < start.rows);
    assert_eq!(terminal.events.take(), [TerminalViewEvent::Resized(end)]);

    // Not a cell more, so not a new size.
    terminal.resize_window(size(px(203.), px(301.)), cx);
    terminal.settle(cx);
    assert_eq!(*terminal.events.borrow(), []);

    // There and back again.
    terminal.resize_window(size(px(500.), px(300.)), cx);
    terminal.resize_window(size(px(200.), px(300.)), cx);
    terminal.settle(cx);
    assert_eq!(*terminal.events.borrow(), []);
}

#[gpui_kit::test]
async fn reports_its_first_size(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let sizes = Rc::new(RefCell::new(Vec::new()));
    let seen = sizes.clone();
    let opening = cx.update(|cx| {
        gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
            let view = cx.new(|cx| TerminalView::new(window, cx));
            cx.subscribe(&view, move |_, event: &TerminalViewEvent, _| {
                seen.borrow_mut().push(event.clone())
            })
            .detach();
            view
        })
    });
    let (window, view) = opening.await.expect("open a window");
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .expect("the window is open");
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    let size = view.read_with(cx, |view, _| view.size());
    assert_eq!(*sizes.borrow(), [TerminalViewEvent::Resized(size)]);
}

#[gpui_kit::test]
async fn survives_a_tiny_window(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    terminal.feed("漢字 🦀 \x1b[4mtext\x1b[m\r\n".repeat(50), cx);
    for (width, height) in [(0., 0.), (1., 1.), (15., 3.), (0., 500.), (500., 0.)] {
        terminal.resize_window(size(px(width), px(height)), cx);
        terminal.feed("漢字🦀\x1b[999;999H漢", cx);
        terminal.update(cx, |_, window, cx| window.render_frame(cx));
    }
    terminal.resize_window(size(px(1.), px(1.)), cx);
    terminal.settle(cx);
    let size = terminal.view.read_with(cx, |view, _| view.size());
    assert_eq!((size.columns, size.rows), (2, 1));
    assert_eq!(
        terminal.events.take().last(),
        Some(&TerminalViewEvent::Resized(size))
    );
}

/// The cell of the headless font at size 14.
const CELL: (f32, f32) = (8., 19.);

const FOREGROUND: u32 = 0xd4d7dd;

/// A painted rectangle: left, top, right and bottom edge.
type Edges = [f32; 4];

/// The rectangles filled with `color` in the current frame.
fn filled(terminal: &Fixture, color: u32, cx: &mut TestAppContext) -> Vec<Edges> {
    let background = Hsla::from(rgb(color)).into();
    terminal.update(cx, |_, window, cx| {
        window.render_frame(cx);
        window
            .painted_quads()
            .iter()
            .filter(|quad| quad.background == background)
            .map(|quad| {
                let visible = quad.bounds.intersect(&quad.content_mask.bounds);
                let (origin, size) = (visible.origin, visible.size);
                [
                    origin.x.as_f32(),
                    origin.y.as_f32(),
                    (origin.x + size.width).as_f32(),
                    (origin.y + size.height).as_f32(),
                ]
            })
            .collect()
    })
}

/// Whether one of `rectangles` covers the screen pixel at `x`, `y`.
fn covers(rectangles: &[Edges], x: usize, y: usize) -> bool {
    let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
    rectangles
        .iter()
        .any(|&[left, top, right, bottom]| (left..right).contains(&x) && (top..bottom).contains(&y))
}

#[gpui_kit::test]
async fn paints_backgrounds_over_whole_cells(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    terminal.feed("\x1b[?25l\r\na\x1b[48;2;1;2;3mb漢\x1b[m", cx);
    assert_eq!(filled(&terminal, 0x010203, cx), [[8., 19., 32., 38.]]);
    // The whole terminal has the background of the color scheme.
    assert_eq!(filled(&terminal, 0x16181d, cx), [[0., 0., 800., 600.]]);
}

#[gpui_kit::test]
async fn fills_the_block_cursor_only_with_focus(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    terminal.feed("a漢\x1b[1;2H", cx);
    assert_eq!(filled(&terminal, FOREGROUND, cx), [[8., 0., 24., 19.]]);

    terminal.update(cx, |_, window, cx| window.blur(cx));
    let outline = filled(&terminal, FOREGROUND, cx);
    for x in 0..32 {
        for y in 0..24 {
            let inside = (8..24).contains(&x) && y < 19;
            let hollow = (9..23).contains(&x) && (1..18).contains(&y);
            assert_eq!(covers(&outline, x, y), inside && !hollow, "pixel {x}, {y}");
        }
    }
}

#[gpui_kit::test]
async fn draws_the_cursor_in_the_shape_the_program_wants(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    terminal.feed("ab\x1b[1;2H\x1b[4 q", cx);
    assert_eq!(filled(&terminal, FOREGROUND, cx), [[8., 17., 16., 19.]]);
    terminal.feed("\x1b[6 q", cx);
    assert_eq!(filled(&terminal, FOREGROUND, cx), [[8., 0., 10., 19.]]);
    terminal.feed("\x1b[?25l", cx);
    assert_eq!(filled(&terminal, FOREGROUND, cx), [[0.; 4]; 0]);
}

#[gpui_kit::test]
async fn joins_box_and_block_characters_without_gaps(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    let (width, height) = (CELL.0 as usize, CELL.1 as usize);
    let mut draw = |text: &str| {
        terminal.feed(format!("\x1b[?25l\x1b[2J\x1b[H{text}"), cx);
        filled(&terminal, FOREGROUND, cx)
    };

    let blocks = draw("██\r\n▀▄");
    for x in 0..2 * width {
        for y in 0..2 * height {
            // The third quarter belongs to the upper, the last to the lower half.
            let half = height + height.div_ceil(2);
            let expected = y < height || (x < width) == (y < half);
            assert_eq!(covers(&blocks, x, y), expected, "block pixel {x}, {y}");
        }
    }

    // The lines run through the middle of the frame's cells.
    for frame in [
        "┌┬┐\r\n├┼┤\r\n└┴┘",
        "╔╦╗\r\n╠╬╣\r\n╚╩╝",
        "┏┳┓\r\n┣╋┫\r\n┗┻┛",
    ] {
        let lines = draw(frame);
        // Double lines are open between their strokes, in the middle of a cell.
        let open = |line: usize, position: usize, cell: usize| {
            line == 1 && (position % cell) == cell.div_ceil(2) - 1
        };
        for row in 0..3 {
            let (from, to) = (width / 2, 2 * width + width / 2);
            for x in from..to {
                let y = row * height;
                assert!(
                    open(row, x, width) || (y..y + height).any(|y| covers(&lines, x, y)),
                    "{frame} has a gap in row {row} at {x}"
                );
            }
        }
        for column in 0..3 {
            let (from, to) = (height / 2, 2 * height + height / 2);
            for y in from..to {
                let x = column * width;
                assert!(
                    open(column, y, height) || (x..x + width).any(|x| covers(&lines, x, y)),
                    "{frame} has a gap in column {column} at {y}"
                );
            }
        }
        for (x, y) in [(0, 0), (3 * width - 1, 0), (0, 3 * height - 1)] {
            assert!(
                !covers(&lines, x, y),
                "{frame} is painted outside, at {x}, {y}"
            );
        }
    }
}

#[gpui_kit::test]
async fn underlines_and_strikes_out_text(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    terminal.feed("a\x1b[4;31mbc\x1b[0;4:3md\x1b[0;9me", cx);
    let lines: Vec<_> = terminal.update(cx, |_, window, cx| {
        window.render_frame(cx);
        window
            .painted_underlines()
            .iter()
            .map(|line| {
                (
                    line.bounds.origin.x.as_f32(),
                    line.color,
                    line.wavy.as_bool(),
                )
            })
            .collect()
    });
    assert_eq!(
        lines,
        [
            (8., rgb(0xe5616c).into(), false),
            (24., rgb(FOREGROUND).into(), true),
            (32., rgb(FOREGROUND).into(), false),
        ]
    );
}

#[gpui_kit::test]
async fn shows_unfinished_text_at_the_cursor(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    terminal.feed("abc", cx);
    let underlines = |cx: &mut TestAppContext| {
        terminal.update(cx, |_, window, cx| {
            window.render_frame(cx);
            let lines = window.painted_underlines();
            lines
                .iter()
                .map(|line| line.bounds.origin.x.as_f32())
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(underlines(cx), [0.; 0]);
    compose(&terminal, cx, |input, cx| {
        input.compose_text(None, "^", None, cx)
    });
    assert_eq!(underlines(cx), [24.]);
    compose(&terminal, cx, |input, cx| input.commit_text("ê", cx));
    assert_eq!(underlines(cx), [0.; 0]);
}
