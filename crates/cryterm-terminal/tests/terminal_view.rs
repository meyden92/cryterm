use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::BTreeSet,
    rc::Rc,
    sync::{Arc, Mutex},
    time::Duration,
};

use cryterm_terminal::{
    Backspace, Copy, CursorShape, CursorStyle, Monitor, MonitorElement, Paste, TerminalSettings,
    TerminalSize, TerminalView, TerminalViewEvent, UserInput,
};
use cryterm_ui::{terminal_themes, tokens};
use gpui_kit::{
    AnyWindowHandle, AppContext, Bounds, ClipboardItem, Context, DevicePixels, ElementInputHandler,
    Entity, Focusable, Font, FontId, FontMetrics, FontRun, GlyphId, Hsla, InputEvent, KeyDownEvent,
    KeyUpEvent, Keystroke, LineLayout, MouseButton, MouseDownEvent, NoopTextSystem,
    OperatingSystem, Pixels, PlatformInfo, PlatformInput, PlatformTarget, PlatformTextSystem,
    Point, Render, RenderGlyphParams, Result, ScrollDelta, ScrollEvent, Size, TestAppContext,
    TestDispatcher, TextRenderingMode, VisualTestContext, Window, WindowBounds, WindowOptions, div,
    point,
    prelude::*,
    px, rgb, size,
    test::{ClickOptions, TestEventExt, TestInput, TestWindowExt},
};

/// A focused terminal in a window without a screen.
struct Fixture {
    window: AnyWindowHandle,
    view: Entity<TerminalView>,
    events: Rc<RefCell<Vec<TerminalViewEvent>>>,
    /// What a program gets for the events, as its terminal is when they arrive.
    bytes: Rc<RefCell<Vec<u8>>>,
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
        Self::focused(window, view, cx)
    }

    fn focused(
        window: AnyWindowHandle,
        view: Entity<TerminalView>,
        cx: &mut TestAppContext,
    ) -> Self {
        let events = Rc::new(RefCell::new(Vec::new()));
        let bytes = Rc::new(RefCell::new(Vec::new()));
        cx.update(|cx| {
            let (events, sent) = (events.clone(), bytes.clone());
            cx.subscribe(&view, move |view, event: &TerminalViewEvent, cx| {
                events.borrow_mut().push(event.clone());
                sent.borrow_mut().extend(match event {
                    TerminalViewEvent::Input(input) => view
                        .read(cx)
                        .bytes_for(input, cx)
                        .expect("input is only reported when there are bytes for it"),
                    TerminalViewEvent::Scrolled(bytes) | TerminalViewEvent::Reply(bytes) => {
                        bytes.clone()
                    }
                    _ => Vec::new(),
                });
            })
            .detach();
        });
        let fixture = Self {
            window,
            view,
            events,
            bytes,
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
        for event in self.events.take() {
            if let TerminalViewEvent::Resized(_) | TerminalViewEvent::TitleChanged(_) = event {
                panic!("expected input, got {event:?}");
            }
        }
        String::from_utf8(self.bytes.take()).expect("the input is UTF-8")
    }

    fn assert_keys(&self, keys: &[(&'static str, &str)], cx: &mut TestAppContext) {
        for (key, bytes) in keys {
            self.press(key, cx);
            assert_eq!(self.sent(), *bytes, "{key}");
        }
    }

    /// Turns the mouse wheel, back into the history when `lines` are positive.
    fn turn_wheel(&self, lines: f32, cx: &mut TestAppContext) {
        self.scroll(ScrollDelta::Lines(point(0., lines)), cx);
    }

    fn scroll(&self, delta: ScrollDelta, cx: &mut TestAppContext) {
        self.update(cx, |_, window, cx| window.scroll("terminal", delta, cx));
    }

    /// The first visible line, to see where the view is.
    fn first_line(&self, cx: &mut TestAppContext) -> String {
        let text = self.view.read_with(cx, |view, _| view.screen_text());
        text.lines().next().unwrap_or_default().to_owned()
    }

    fn drag(&self, from: Point<Pixels>, to: Point<Pixels>, cx: &mut TestAppContext) {
        self.update(cx, |_, window, cx| window.drag(from, to, cx));
    }

    fn click(&self, position: Point<Pixels>, count: usize, cx: &mut TestAppContext) {
        let options = ClickOptions::new().with_offset(position).with_count(count);
        self.update(cx, |_, window, cx| {
            window.click_with_options("terminal", options, cx)
        });
    }

    /// What is in the clipboard after copying. It held "before".
    fn copied(&self, cx: &mut TestAppContext) -> String {
        cx.write_to_clipboard(ClipboardItem::new_string("before".into()));
        self.update(cx, |_, window, cx| {
            window.dispatch_action(Box::new(Copy), cx)
        });
        cx.run_until_parked();
        clipboard(cx)
    }

    fn set(&self, settings: TerminalSettings, cx: &mut TestAppContext) {
        self.view
            .update(cx, |view, cx| view.set_settings(settings, cx));
    }

    fn resize_window(&self, size: Size<Pixels>, cx: &mut TestAppContext) {
        cx.simulate_window_resize(self.window, size);
        self.update(cx, |_, window, cx| window.render_frame(cx));
    }
}

fn clipboard(cx: &TestAppContext) -> String {
    let item = cx.read_from_clipboard();
    item.and_then(|item| item.text()).unwrap_or_default()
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
async fn sends_the_chosen_character_for_backspace_and_the_other_one_with_ctrl(
    cx: &mut TestAppContext,
) {
    let terminal = Fixture::open(cx).await;
    let settings = TerminalSettings {
        backspace: Backspace::ControlH,
        ..Default::default()
    };
    terminal.set(settings, cx);
    for os in DESKTOPS {
        run_on(os, cx);
        terminal.assert_keys(
            &[
                ("backspace", "\x08"),
                ("ctrl-backspace", "\x7f"),
                ("alt-backspace", "\x1b\x08"),
                ("ctrl-alt-backspace", "\x1b\x7f"),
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
            TerminalViewEvent::Reply(b"\x1b[1;6R".to_vec()),
            TerminalViewEvent::TitleChanged(Some("vim".into())),
            TerminalViewEvent::TitleChanged(None),
        ]
    );
    let text = terminal.view.read_with(cx, |view, _| view.screen_text());
    assert!(text.starts_with("hello\n"));
}

/// Another terminal than the one that has reported the input.
#[gpui_kit::test]
async fn translates_the_same_input_for_the_program_in_each_terminal(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    let other = terminal.update(cx, |_, window, cx| {
        cx.new(|cx| TerminalView::new(window, cx))
    });
    other.update(cx, |view, cx| view.feed(b"\x1b[?1h\x1b[?2004h", cx));
    cx.write_to_clipboard(ClipboardItem::new_string("one\ntwo".into()));
    terminal.press("up", cx);
    compose(&terminal, cx, |input, cx| input.commit_text("ê", cx));
    terminal.update(cx, |_, window, cx| {
        window.dispatch_action(Box::new(Paste), cx)
    });
    cx.run_until_parked();

    let inputs: Vec<UserInput> = terminal
        .events
        .take()
        .into_iter()
        .map(|event| match event {
            TerminalViewEvent::Input(input) => input,
            other => panic!("expected input, got {other:?}"),
        })
        .collect();
    let bytes_in = |view: &Entity<TerminalView>| -> Vec<String> {
        view.read_with(cx, |view, cx| {
            let bytes = inputs.iter().filter_map(|input| view.bytes_for(input, cx));
            bytes
                .map(|bytes| String::from_utf8(bytes).expect("the bytes are UTF-8"))
                .collect()
        })
    };
    assert_eq!(bytes_in(&terminal.view), ["\x1b[A", "ê", "one\rtwo"]);
    assert_eq!(
        bytes_in(&other),
        ["\x1bOA", "ê", "\x1b[200~one\rtwo\x1b[201~"]
    );
}

/// Runs `enter` for each input and compares what the program gets.
fn assert_entered(terminal: &Fixture, inputs: &[(UserInput, &str)], cx: &mut TestAppContext) {
    for (input, bytes) in inputs {
        let entered = input.clone();
        terminal.view.update(cx, |view, cx| view.enter(entered, cx));
        cx.run_until_parked();
        assert_eq!(terminal.sent(), *bytes, "{input:?} {bytes:?}");
    }
}

#[gpui_kit::test]
async fn inserts_a_snippet_without_running_it(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    let insert = |text: &str| UserInput::Insert(text.to_owned());
    let one_line = "echo \"Äpfel 🍏\"\t$HOME";
    let several = "one\n\ttwo\r\nthree\n\n";
    assert_entered(
        &terminal,
        &[
            (insert(one_line), one_line),
            (insert("ls\n\r\n"), "ls"),
            // The shell would run the first lines.
            (insert(several), ""),
            (insert("\nls"), ""),
            (insert("\n"), ""),
        ],
        cx,
    );
    let can_insert = |text: &str, cx: &mut TestAppContext| {
        terminal.view.read_with(cx, |view, _| view.can_insert(text))
    };
    assert!(can_insert("ls\n", cx));
    assert!(!can_insert(several, cx));

    terminal.feed("\x1b[?2004h", cx);
    assert!(can_insert(several, cx));
    assert_entered(
        &terminal,
        &[
            (insert("ls\n"), "\x1b[200~ls\x1b[201~"),
            (insert(several), "\x1b[200~one\r\ttwo\rthree\x1b[201~"),
            // Cannot end the frame.
            (insert("a\x1b[201~\nb"), "\x1b[200~a[201~\rb\x1b[201~"),
            (insert("\n"), ""),
        ],
        cx,
    );
}

#[gpui_kit::test]
async fn ignores_enter_until_it_is_released_and_pressed_again(cx: &mut TestAppContext) {
    run_on(OperatingSystem::Linux, cx);
    let terminal = Fixture::open(cx).await;
    let dispatch = |event: PlatformInput, cx: &mut TestAppContext| {
        terminal.update(cx, |_, window, cx| window.dispatch_event(event, cx));
        terminal.sent()
    };
    let keystroke = Keystroke::parse("enter").unwrap();
    // As X11 tells of a key that is held.
    let down = || KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    };
    let up = || KeyUpEvent {
        keystroke: keystroke.clone(),
    };
    terminal
        .view
        .update(cx, |view, _| view.ignore_enter_until_released());
    assert_eq!(dispatch(down().to_platform_input(), cx), "");
    assert_eq!(dispatch(down().to_platform_input(), cx), "");
    assert_eq!(dispatch(up().to_platform_input(), cx), "");
    assert_eq!(dispatch(down().to_platform_input(), cx), "\r");
    assert_eq!(dispatch(down().to_platform_input(), cx), "\r");
}

#[gpui_kit::test]
async fn runs_a_snippet_as_one_block(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    let run = |text: &str| UserInput::Run(text.to_owned());
    assert_entered(
        &terminal,
        &[
            (run("ls\n"), "ls\r"),
            (run("read a\r\necho $a\n"), "{\rread a\recho $a\r}\r"),
            (run("\n"), ""),
        ],
        cx,
    );
    terminal.feed("\x1b[?2004h", cx);
    assert_entered(
        &terminal,
        &[
            (run("ls"), "\x1b[200~ls\x1b[201~\r"),
            (
                run("read a\necho $a\n"),
                "\x1b[200~read a\recho $a\x1b[201~\r",
            ),
        ],
        cx,
    );
}

#[gpui_kit::test]
async fn never_makes_up_for_a_snippet_while_input_was_disabled(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    let enable = |enabled, cx: &mut TestAppContext| {
        terminal
            .view
            .update(cx, |view, cx| view.set_input_enabled(enabled, cx));
    };
    let inputs = [
        (UserInput::Insert("one".into()), ""),
        (UserInput::Run("two".into()), ""),
    ];
    enable(false, cx);
    assert_entered(&terminal, &inputs, cx);
    enable(true, cx);
    terminal.settle(cx);
    assert_eq!(terminal.sent(), "");
}

/// `{:?}` of an event may end up in a log.
#[gpui_kit::test]
async fn keeps_what_was_entered_out_of_debug_output(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    compose(&terminal, cx, |input, cx| input.commit_text("hunter2", cx));
    for input in [UserInput::Insert, UserInput::Run] {
        let input = input("hunter2".into());
        terminal.view.update(cx, |view, cx| view.enter(input, cx));
    }
    cx.run_until_parked();
    let events = terminal.events.take();
    assert_eq!(
        format!("{events:?}"),
        "[Input(Text), Input(Insert), Input(Run)]"
    );
}

#[gpui_kit::test]
async fn shows_an_earlier_history_without_any_event(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    let history = "one\x1b]2;title\x07\x1b]52;c;aGk=\x07\x1b]52;c;?\x07\x1b[c\x1b[6n\
                   \x1b]11;?\x07\x1b[?1h\x1b[?2004h\r\ntwo";
    terminal
        .view
        .update(cx, |view, cx| view.show_history(history.as_bytes(), cx));
    terminal.feed("$", cx);
    terminal.settle(cx);
    assert_eq!(*terminal.events.borrow(), []);
    assert_eq!(clipboard(cx), "");
    let text = terminal.view.read_with(cx, |view, _| view.screen_text());
    assert!(text.starts_with("one\ntwo\n$\n"));
    // Its modes ended with it.
    terminal.assert_keys(&[("up", "\x1b[A")], cx);
}

#[gpui_kit::test]
async fn sizes_a_terminal_that_is_not_drawn_like_one_that_is(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    let drawn = terminal.view.read_with(cx, |view, _| view.size());
    let hidden = terminal.update(cx, |_, window, cx| {
        cx.new(|cx| TerminalView::new(window, cx))
    });
    let sizes = Rc::new(RefCell::new(Vec::new()));
    let seen = sizes.clone();
    terminal.update(cx, |_, window, cx| {
        cx.subscribe(&hidden, move |_, event: &TerminalViewEvent, _| {
            seen.borrow_mut().push(event.clone())
        })
        .detach();
        hidden.update(cx, |view, cx| {
            let area = size(px(800.), px(600.));
            assert_eq!(view.size_in(area, window), drawn);
            let smaller = TerminalSize {
                columns: 30,
                ..drawn
            };
            view.set_size(smaller, cx);
            view.set_size(drawn, cx);
            assert_eq!(view.size(), drawn);
        });
    });
    cx.run_until_parked();
    assert_eq!(*sizes.borrow(), [], "still changing");
    terminal.settle(cx);
    assert_eq!(*sizes.borrow(), [TerminalViewEvent::Resized(drawn)]);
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

const FOREGROUND: u32 = tokens::TEXT.to_hex();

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
    assert_eq!(
        filled(&terminal, tokens::SURFACE.to_hex(), cx),
        [[0., 0., 800., 600.]]
    );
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

/// The lines 1 to 100. The last 31 fit into the window, so 70 is at its top.
fn hundred_lines() -> String {
    let lines: Vec<String> = (1..=100).map(|number| number.to_string()).collect();
    lines.join("\r\n")
}

#[gpui_kit::test]
async fn scrolls_with_wheel_trackpad_and_keyboard(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    terminal.feed(hundred_lines(), cx);
    assert_eq!(terminal.first_line(cx), "70");
    terminal.turn_wheel(3., cx);
    assert_eq!(terminal.first_line(cx), "67");
    terminal.turn_wheel(-1., cx);
    assert_eq!(terminal.first_line(cx), "68");

    // A trackpad moves by less than a line of 19 pixels at a time.
    let pixels = |y| ScrollDelta::Pixels(point(px(0.), px(y)));
    terminal.scroll(pixels(10.), cx);
    assert_eq!(terminal.first_line(cx), "68");
    terminal.scroll(pixels(10.), cx);
    assert_eq!(terminal.first_line(cx), "67");
    // Turning back starts from anew.
    terminal.scroll(pixels(15.), cx);
    terminal.scroll(pixels(-19.), cx);
    assert_eq!(terminal.first_line(cx), "68");

    terminal.press("shift-pageup", cx);
    assert_eq!(terminal.first_line(cx), "37");
    terminal.press("shift-pagedown", cx);
    assert_eq!(terminal.first_line(cx), "68");
    for _ in 0..5 {
        terminal.press("shift-pageup", cx);
    }
    assert_eq!(terminal.first_line(cx), "1");
    assert_eq!(terminal.sent(), "", "scrolling is not input");
}

/// Windows can be told to scroll a screen per notch, and reports `u32::MAX` lines.
#[gpui_kit::test]
async fn scrolls_at_most_a_screen_at_once(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    terminal.feed(hundred_lines(), cx);
    let notch = u32::MAX as f32;
    for (lines, first_line) in [(notch, "39"), (1., "38"), (-notch, "69"), (-1., "70")] {
        terminal.turn_wheel(lines, cx);
        assert_eq!(terminal.first_line(cx), first_line, "{lines}");
    }
}

#[gpui_kit::test]
async fn wheel_sends_at_most_a_screen_of_arrow_keys_at_once(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    terminal.feed("\x1b[?1049h\x1b[?1007h", cx);
    // Not `u32::MAX`: without a limit that would be gigabytes of keys.
    for (lines, keys) in [
        (1_000., "\x1b[A".repeat(31)),
        (1., "\x1b[A".into()),
        (-1_000., "\x1b[B".repeat(31)),
        (-1., "\x1b[B".into()),
    ] {
        terminal.turn_wheel(lines, cx);
        assert_eq!(terminal.sent(), keys, "{lines}");
    }
}

#[gpui_kit::test]
async fn only_input_of_the_user_returns_to_the_end(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    terminal.feed(hundred_lines(), cx);
    let scroll_back = |cx: &mut TestAppContext| {
        terminal.turn_wheel(20., cx);
        assert_eq!(terminal.first_line(cx), "50");
    };

    scroll_back(cx);
    // Output, a reply to it, and keys that send nothing leave the view alone.
    terminal.feed("\x1b[6n", cx);
    assert_eq!(terminal.sent(), "\x1b[31;4R");
    terminal.press("cmd-k", cx);
    assert_eq!(terminal.first_line(cx), "50");
    for key in ["a", "up", "ctrl-c"] {
        terminal.press(key, cx);
        assert_eq!(terminal.first_line(cx), "70", "{key}");
        scroll_back(cx);
    }
    // Unfinished text is shown at the cursor.
    compose(&terminal, cx, |input, cx| {
        input.compose_text(None, "^", None, cx)
    });
    assert_eq!(terminal.first_line(cx), "70");
    compose(&terminal, cx, |input, cx| input.commit_text("ê", cx));

    scroll_back(cx);
    terminal
        .view
        .update(cx, |view, cx| view.set_input_enabled(false, cx));
    terminal.press("a", cx);
    assert_eq!(terminal.first_line(cx), "50");
    terminal.press("shift-pagedown", cx);
    assert_eq!(terminal.first_line(cx), "70", "the history stays readable");
}

#[gpui_kit::test]
async fn wheel_sends_arrow_keys_on_the_alternate_screen(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    let mut turn = |setup: &str| {
        terminal.feed(setup, cx);
        terminal.turn_wheel(2., cx);
        terminal.turn_wheel(-1., cx);
        terminal.sent()
    };
    assert_eq!(turn("\x1b[?1049h"), "", "the program did not ask for it");
    assert_eq!(
        turn("\x1b[?1049l\x1b[?1007h"),
        "",
        "the main screen has a history"
    );
    assert_eq!(turn("\x1b[?1049h"), "\x1b[A\x1b[A\x1b[B");
    assert_eq!(turn("\x1b[?1h"), "\x1bOA\x1bOA\x1bOB");
    assert_eq!(turn("\x1b[?1007l"), "");
    // Only a program that asks for it gets them, also after a reset.
    assert_eq!(turn("\x1bc\x1b[?1049h"), "");
    terminal.press("shift-pageup", cx);
    assert_eq!(terminal.sent(), "\x1b[5;2~");
}

/// The left and the right part of a cell, on either side of its middle.
fn left_of(column: usize, line: usize) -> Point<Pixels> {
    let (width, height) = CELL;
    point(
        px((column as f32 + 0.25) * width),
        px((line as f32 + 0.5) * height),
    )
}

fn right_of(column: usize, line: usize) -> Point<Pixels> {
    left_of(column, line) + point(px(CELL.0 / 2.), px(0.))
}

#[gpui_kit::test]
async fn copies_the_characters_dragged_over(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    terminal.feed("one two  \r\n漢字 three\r\n\r\nfour", cx);
    for (from, to, text) in [
        (left_of(4, 0), right_of(6, 0), "two"),
        (right_of(6, 0), left_of(4, 0), "two"),
        // Only characters whose middle the pointer has passed.
        (right_of(0, 0), left_of(2, 0), "n"),
        (left_of(4, 0), right_of(1, 1), "two\n漢"),
        (right_of(3, 3), left_of(5, 1), "three\n\nfour"),
        // Beyond the window.
        (left_of(5, 1), point(px(2_000.), px(28.)), "three"),
    ] {
        terminal.drag(from, to, cx);
        assert_eq!(terminal.copied(cx), text, "{from:?} to {to:?}");
    }
    assert_eq!(terminal.sent(), "", "selecting is not input");
}

#[gpui_kit::test]
async fn selects_words_and_lines_with_two_and_three_clicks(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    terminal.feed("cat /etc/hosts-1 (old)\r\n\r\ndone\r\n", cx);
    terminal.click(left_of(7, 0), 2, cx);
    assert_eq!(terminal.copied(cx), "/etc/hosts-1");
    terminal.click(left_of(7, 0), 3, cx);
    assert_eq!(terminal.copied(cx), "cat /etc/hosts-1 (old)");

    // Dragging on goes word by word and line by line.
    for (count, text) in [
        (2, "/etc/hosts-1 (old"),
        (3, "cat /etc/hosts-1 (old)\n\ndone"),
    ] {
        let end = if count == 2 {
            left_of(19, 0)
        } else {
            left_of(1, 2)
        };
        terminal.update(cx, |_, window, cx| {
            window.render_frame(cx);
            window.dispatch_event(
                MouseDownEvent {
                    button: MouseButton::Left,
                    position: left_of(7, 0),
                    click_count: count,
                    ..Default::default()
                }
                .to_platform_input(),
                cx,
            );
            window.pointer_move(end, Some(MouseButton::Left), cx);
            window.pointer_up(end, MouseButton::Left, cx);
        });
        assert_eq!(terminal.copied(cx), text);
    }
}

#[gpui_kit::test]
async fn copies_wrapped_lines_as_one(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    let long = "0123456789".repeat(25);
    terminal.feed(format!("{long}\r\nend"), cx);
    terminal.drag(left_of(0, 0), right_of(2, 3), cx);
    assert_eq!(terminal.copied(cx), format!("{long}\nend"));
    for count in [2, 3] {
        terminal.click(left_of(50, 1), count, cx);
        assert_eq!(terminal.copied(cx), long);
    }

    // A wide character leaves the last column empty when it wraps.
    let start = "x".repeat(99);
    terminal.feed(format!("\x1b[2J\x1b[3J\x1b[H{start}漢y"), cx);
    terminal.drag(left_of(0, 0), right_of(2, 1), cx);
    assert_eq!(terminal.copied(cx), format!("{start}漢y"));
    terminal.drag(left_of(0, 0), right_of(99, 0), cx);
    assert_eq!(terminal.copied(cx), start);
}

#[gpui_kit::test]
async fn copying_without_a_selection_keeps_the_clipboard(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    let select = |cx: &mut TestAppContext| {
        terminal.feed("\x1b[H\x1b[2Jsome text", cx);
        terminal.click(left_of(1, 0), 2, cx);
        assert_eq!(terminal.copied(cx), "some");
    };
    assert_eq!(terminal.copied(cx), "before");
    terminal.click(left_of(50, 5), 2, cx);
    assert_eq!(terminal.copied(cx), "before", "an empty place");

    select(cx);
    terminal.click(left_of(1, 0), 1, cx);
    assert_eq!(terminal.copied(cx), "before", "a click");
    select(cx);
    terminal.press("a", cx);
    assert_eq!(terminal.copied(cx), "before", "input");
    for height in [400., 600.] {
        select(cx);
        terminal.resize_window(size(px(800.), px(height)), cx);
        assert_eq!(terminal.copied(cx), "before", "a new size");
    }
}

#[gpui_kit::test]
async fn keeps_the_selected_text_while_lines_move(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    terminal.feed(hundred_lines(), cx);
    terminal.drag(left_of(0, 0), right_of(1, 1), cx);
    assert_eq!(terminal.copied(cx), "70\n71");
    terminal.feed("\r\nmore".repeat(200), cx);
    terminal.turn_wheel(50., cx);
    assert_eq!(terminal.copied(cx), "70\n71");
}

#[gpui_kit::test]
async fn highlights_the_selection(cx: &mut TestAppContext) {
    const SELECTION: u32 = tokens::TERMINAL_SELECTION.to_hex();
    let terminal = Fixture::open(cx).await;
    terminal.feed("ab漢\x1b[41mc\x1b[m\r\nd\x1b[?25l", cx);
    assert_eq!(filled(&terminal, SELECTION, cx), [[0.; 4]; 0]);
    // Either half of a wide character selects all of it.
    terminal.drag(left_of(1, 0), right_of(2, 0), cx);
    assert_eq!(filled(&terminal, SELECTION, cx), [[8., 0., 32., 19.]]);
    terminal.drag(left_of(3, 0), right_of(3, 0), cx);
    assert_eq!(filled(&terminal, SELECTION, cx), [[16., 0., 32., 19.]]);
    terminal.drag(left_of(1, 0), right_of(0, 1), cx);
    let selection = filled(&terminal, SELECTION, cx);
    for column in 0..100 {
        let x = column * 8 + 4;
        assert_eq!(covers(&selection, x, 9), column >= 1, "column {column}");
        assert_eq!(covers(&selection, x, 28), column == 0, "column {column}");
    }
}

/// Something else may take the place of the view while the button is held.
#[gpui_kit::test]
async fn stops_selecting_when_it_loses_the_keyboard(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    terminal.feed(hundred_lines(), cx);
    terminal.update(cx, |_, window, cx| {
        window.pointer_down(right_of(1, 2), MouseButton::Left, cx);
        window.pointer_move(point(px(2.), px(-1.)), Some(MouseButton::Left), cx);
        window.render_frame(cx);
    });
    terminal.settle(cx);
    let line = terminal.first_line(cx);
    assert_ne!(line, "77", "it scrolls");
    terminal.update(cx, |_, window, cx| {
        window.blur(cx);
        window.render_frame(cx);
    });
    let line = terminal.first_line(cx);
    terminal.settle(cx);
    assert_eq!(terminal.first_line(cx), line);
}

#[gpui_kit::test]
async fn scrolls_while_dragging_beyond_the_edge(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    terminal.feed(hundred_lines(), cx);
    let hold_at = |position, cx: &mut TestAppContext| {
        terminal.update(cx, |_, window, cx| {
            window.pointer_move(position, Some(MouseButton::Left), cx)
        });
        terminal.settle(cx);
    };
    // A click on the outermost pixels is not a drag.
    terminal.turn_wheel(5., cx);
    terminal.update(cx, |_, window, cx| {
        window.pointer_down(point(px(2.), px(0.)), MouseButton::Left, cx)
    });
    terminal.settle(cx);
    assert_eq!(terminal.first_line(cx), "65");
    terminal.turn_wheel(-5., cx);

    terminal.update(cx, |_, window, cx| {
        window.pointer_down(right_of(1, 2), MouseButton::Left, cx)
    });
    hold_at(left_of(0, 5), cx);
    assert_eq!(terminal.first_line(cx), "70", "inside of the window");
    // The pointer rests, and the view goes on until the first line.
    hold_at(point(px(2.), px(-190.)), cx);
    for _ in 0..10 {
        terminal.settle(cx);
    }
    assert_eq!(terminal.first_line(cx), "1");
    let up_to_72: Vec<String> = (1..=72).map(|number| number.to_string()).collect();
    assert_eq!(terminal.copied(cx), up_to_72.join("\n"));

    // The last pixel counts as beyond the edge, as a window may fill the screen.
    hold_at(point(px(2.), px(588.)), cx);
    assert_ne!(terminal.first_line(cx), "1");
    hold_at(point(px(2.), px(800.)), cx);
    for _ in 0..10 {
        terminal.settle(cx);
    }
    assert_eq!(terminal.first_line(cx), "70");

    // Nothing moves on after the button is released.
    hold_at(point(px(2.), px(-1.)), cx);
    terminal.update(cx, |_, window, cx| {
        window.pointer_up(point(px(2.), px(-1.)), MouseButton::Left, cx)
    });
    let line = terminal.first_line(cx);
    terminal.settle(cx);
    assert_eq!(terminal.first_line(cx), line);
    let text = terminal.copied(cx);
    terminal.update(cx, |_, window, cx| {
        window.pointer_move(left_of(0, 5), None, cx)
    });
    assert_eq!(terminal.copied(cx), text);
}

async fn uses_the_shortcuts_of(os: OperatingSystem, cx: &mut TestAppContext) {
    run_on(os, cx);
    let terminal = Fixture::open(cx).await;
    let (copy, paste) = match os {
        OperatingSystem::Mac => ("cmd-c", "cmd-v"),
        _ => ("ctrl-shift-c", "ctrl-shift-v"),
    };
    terminal.feed("some text\x1b[?2004h", cx);
    terminal.click(left_of(1, 0), 2, cx);
    terminal.press(copy, cx);
    assert_eq!(clipboard(cx), "some");
    terminal.press(paste, cx);
    assert_eq!(terminal.sent(), "\x1b[200~some\x1b[201~");

    cx.write_to_clipboard(ClipboardItem::new_string("before".into()));
    // Without a selection the shortcut does nothing at all.
    terminal.press(copy, cx);
    assert_eq!(
        (clipboard(cx), terminal.sent()),
        ("before".into(), "".into())
    );
    terminal.click(left_of(1, 0), 2, cx);
    terminal.press("ctrl-c", cx);
    assert_eq!(terminal.sent(), "\x03", "interrupts despite a selection");
    assert_eq!(clipboard(cx), "before", "never copies");
    terminal.press("ctrl-v", cx);
    assert_eq!(terminal.sent(), "\x16");
}

#[gpui_kit::test]
async fn uses_the_shortcuts_of_macos(cx: &mut TestAppContext) {
    uses_the_shortcuts_of(OperatingSystem::Mac, cx).await;
}

#[gpui_kit::test]
async fn uses_the_shortcuts_of_windows(cx: &mut TestAppContext) {
    uses_the_shortcuts_of(OperatingSystem::Windows, cx).await;
}

#[gpui_kit::test]
async fn uses_the_shortcuts_of_linux(cx: &mut TestAppContext) {
    uses_the_shortcuts_of(OperatingSystem::Linux, cx).await;
}

#[gpui_kit::test]
async fn pastes_the_clipboard_as_input(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    let paste = |text: &str, cx: &mut TestAppContext| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
        terminal.update(cx, |_, window, cx| {
            window.dispatch_action(Box::new(Paste), cx)
        });
        cx.run_until_parked();
        terminal.sent()
    };
    terminal.feed(hundred_lines(), cx);
    terminal.turn_wheel(5., cx);
    assert_eq!(paste("one\ntwo\x1b[201~", cx), "one\rtwo[201~");
    assert_eq!(terminal.first_line(cx), "70", "returns to the end");
    terminal.feed("\x1b[?2004h", cx);
    assert_eq!(
        paste("one\ntwo\x1b[201~", cx),
        "\x1b[200~one\rtwo[201~\x1b[201~"
    );
    terminal
        .view
        .update(cx, |view, cx| view.set_input_enabled(false, cx));
    assert_eq!(paste("one", cx), "");
}

/// A terminal and, right of it, its monitor in two sizes.
struct MonitoredTerminal {
    terminal: Entity<TerminalView>,
    monitor: Entity<Monitor>,
}

/// How wide the part of the window right of the terminal is.
const MONITORS_WIDTH: f32 = 400.;

/// The areas of the monitors: left edge from the terminal, width and height.
const MONITORS: [[f32; 3]; 2] = [[0., 200., 304.], [200., 200., 76.]];

impl Render for MonitoredTerminal {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let monitors = MONITORS.map(|[left, width, height]| {
            div()
                .absolute()
                .left(px(left))
                .w(px(width))
                .h(px(height))
                .child(MonitorElement::new(self.monitor.clone()))
        });
        div()
            .size_full()
            .flex()
            .child(div().flex_1().h_full().child(self.terminal.clone()))
            .child(
                div()
                    .relative()
                    .w(px(MONITORS_WIDTH))
                    .h_full()
                    .children(monitors),
            )
    }
}

/// A focused terminal of 50 x 32 cells, 400 x 608 pixels, beside its monitor.
async fn open_monitored(cx: &mut TestAppContext) -> Fixture {
    cx.update(gpui_kit::init);
    let (window, root) = cx
        .update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                let terminal = cx.new(|cx| TerminalView::new(window, cx));
                let monitor = cx.new(|cx| Monitor::new(&terminal, cx));
                cx.new(|_| MonitoredTerminal { terminal, monitor })
            })
        })
        .await
        .expect("open a window");
    let view = root.read_with(cx, |root, _| root.terminal.clone());
    let terminal = Fixture::focused(window, view, cx);
    resize_monitored(&terminal, 400., cx);
    terminal.settle(cx);
    terminal.events.take();
    terminal
}

fn resize_monitored(terminal: &Fixture, terminal_width: f32, cx: &mut TestAppContext) {
    let window = size(px(terminal_width + MONITORS_WIDTH), px(608.));
    terminal.resize_window(window, cx);
}

#[gpui_kit::test]
async fn monitor_shows_the_screen_scaled_down(cx: &mut TestAppContext) {
    let terminal = open_monitored(cx).await;
    terminal.feed(
        "\r\n  \x1b[48;2;1;2;3m    \x1b[m\x1b[38;2;4;5;6m██\x1b[m",
        cx,
    );
    terminal.settle(cx);
    // Half and an eighth of the size of the terminal, rounded to whole pixels.
    assert_eq!(
        filled(&terminal, 0x010203, cx),
        [
            [16., 19., 48., 38.],
            [408., 9., 424., 19.],
            [602., 2., 606., 5.]
        ]
    );
    // Only rectangles can be read back, so these characters stand in for all.
    let characters = filled(&terminal, 0x040506, cx);
    for (x, y) in [(48, 19), (63, 37), (424, 9), (431, 18), (606, 2), (607, 4)] {
        assert!(covers(&characters, x, y), "pixel {x}, {y}");
    }
    assert_eq!(
        filled(&terminal, FOREGROUND, cx),
        [
            [64., 19., 72., 38.],
            [432., 9., 436., 19.],
            [608., 2., 609., 5.]
        ],
        "the cursor"
    );
    assert_eq!(
        filled(&terminal, tokens::SURFACE.to_hex(), cx),
        [
            [0., 0., 400., 608.],
            [400., 0., 600., 304.],
            [600., 0., 800., 76.]
        ]
    );
}

#[gpui_kit::test]
async fn monitor_shows_the_cursor_in_the_shape_the_program_wants(cx: &mut TestAppContext) {
    let terminal = open_monitored(cx).await;
    for (shape, cursors) in [
        (
            "\x1b[4 q",
            [
                [8., 17., 16., 19.],
                [404., 8., 408., 9.],
                [601., 1., 602., 2.],
            ],
        ),
        (
            "\x1b[6 q",
            [
                [8., 0., 10., 19.],
                [404., 0., 405., 9.],
                [601., 0., 602., 2.],
            ],
        ),
    ] {
        terminal.feed(format!("\x1b[1;2H{shape}"), cx);
        terminal.settle(cx);
        assert_eq!(filled(&terminal, FOREGROUND, cx), cursors);
    }
}

/// Shows only a monitor and counts how often it is drawn.
struct CountingMonitor {
    monitor: Entity<Monitor>,
    draws: Rc<Cell<usize>>,
}

impl Render for CountingMonitor {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        self.draws.set(self.draws.get() + 1);
        MonitorElement::new(self.monitor.clone())
    }
}

#[gpui_kit::test]
async fn monitor_collects_quick_changes_into_one_picture(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    let draws = Rc::new(Cell::new(0));
    let (window, _) = cx
        .update(|cx| {
            let monitor = cx.new(|cx| Monitor::new(&terminal.view, cx));
            let draws = draws.clone();
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| CountingMonitor { monitor, draws })
            })
        })
        .await
        .expect("open a window");
    let monitor = Fixture {
        window,
        view: terminal.view.clone(),
        events: Rc::default(),
        bytes: Rc::default(),
    };
    let shown = |color, cx: &mut TestAppContext| !filled(&monitor, color, cx).is_empty();
    terminal.settle(cx);

    draws.set(0);
    for number in 1..=20 {
        terminal.feed(format!("\x1b[H\x1b[48;2;0;0;{number}m \x1b[m"), cx);
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(9));
    }
    cx.executor().advance_clock(Duration::from_millis(19));
    cx.run_until_parked();
    assert_eq!(draws.get(), 0, "199 ms after the first change");
    cx.executor().advance_clock(Duration::from_millis(1));
    cx.run_until_parked();
    assert_eq!(draws.get(), 1);
    assert!(shown(20, cx), "the last state");

    // Later changes get a picture of their own, and without any there is none.
    terminal.feed("\x1b[H\x1b[48;2;0;0;21m \x1b[m", cx);
    terminal.settle(cx);
    assert!(shown(21, cx));
    draws.set(0);
    terminal.settle(cx);
    assert_eq!(draws.get(), 0);
}

#[gpui_kit::test]
async fn monitor_follows_the_size_of_the_terminal_without_output(cx: &mut TestAppContext) {
    let terminal = open_monitored(cx).await;
    terminal.feed("\x1b[?25l\x1b[48;2;1;2;3m  \x1b[m", cx);
    terminal.settle(cx);
    assert_eq!(filled(&terminal, 0x010203, cx)[1], [400., 0., 408., 9.]);
    // Twice as many columns, so half the scale.
    resize_monitored(&terminal, 800., cx);
    terminal.settle(cx);
    assert_eq!(filled(&terminal, 0x010203, cx)[1], [800., 0., 804., 5.]);
}

#[gpui_kit::test]
async fn monitor_fits_a_full_screen_of_200_columns_into_its_area(cx: &mut TestAppContext) {
    let terminal = open_monitored(cx).await;
    resize_monitored(&terminal, 1_600., cx);
    let size = terminal.view.read_with(cx, |view, _| view.size());
    assert_eq!((size.columns, size.rows), (200, 32));
    let background = "\x1b[48;2;1;2;3m";
    // Every cell is drawn on, the last ones with a cursor and an underline.
    let line = format!("{}漢字🦀\x1b[4:3m╋█", "text ".repeat(38));
    let screen = [line.as_str(); 32].join("\r\n");
    terminal.feed(
        format!("\x1b[?1049h{background}\x1b[2J\x1b[H{screen}\x1b[4 q"),
        cx,
    );
    terminal.settle(cx);

    // An eighth of the size leaves the rest of either area empty.
    let covered = filled(&terminal, 0x010203, cx);
    for (left, width) in [(1_600, 200), (1_800, 200)] {
        for x in 0..width {
            for y in 0..76 {
                assert!(covers(&covered, left + x, y), "pixel {x}, {y}");
            }
        }
        assert!(!covers(&covered, left, 76));
    }
    let painted: Vec<_> = terminal.update(cx, |_, window, _| {
        let quads = window.painted_quads();
        let underlines = window.painted_underlines();
        quads
            .iter()
            .map(|quad| quad.bounds.intersect(&quad.content_mask.bounds))
            .chain(
                underlines
                    .iter()
                    .map(|line| line.bounds.intersect(&line.content_mask.bounds)),
            )
            .map(|bounds| {
                [
                    bounds.left().as_f32(),
                    bounds.top().as_f32(),
                    bounds.right().as_f32(),
                    bounds.bottom().as_f32(),
                ]
            })
            .collect()
    });
    for [left, top, right, bottom] in painted {
        let inside = |[area_left, width, height]: [f32; 3]| {
            left >= 1_600. + area_left
                && top >= 0.
                && right <= 1_600. + area_left + width
                && bottom <= height
        };
        // Whatever begins right of the terminal belongs to a monitor.
        assert!(
            left < 1_600. || MONITORS.into_iter().any(inside),
            "{left}, {top}, {right}, {bottom} is outside of the monitors"
        );
    }
}

#[gpui_kit::test]
async fn monitor_neither_resizes_the_terminal_nor_sends_input(cx: &mut TestAppContext) {
    let terminal = open_monitored(cx).await;
    let size = terminal.view.read_with(cx, |view, _| view.size());
    assert_eq!((size.columns, size.rows), (50, 32));
    // On the terminal the wheel would send cursor keys.
    terminal.feed("\x1b[?1049h\x1b[?1007hword", cx);
    terminal.settle(cx);
    for position in [point(px(402.), px(5.)), point(px(602.), px(2.))] {
        terminal.update(cx, |_, window, cx| {
            window.drag(position, position + point(px(20.), px(0.)), cx);
            window.dispatch_event(
                ScrollEvent {
                    position,
                    delta: ScrollDelta::Lines(point(0., 3.)),
                    ..Default::default()
                }
                .to_platform_input(),
                cx,
            );
        });
    }
    terminal.settle(cx);
    assert_eq!(*terminal.events.borrow(), []);
    assert_eq!(terminal.view.read_with(cx, |view, _| view.size()), size);
    assert_eq!(terminal.copied(cx), "before", "nothing is selected");
    terminal.assert_keys(&[("a", "a")], cx);
}

/// Two terminals side by side, each 400 pixels wide.
struct TwoTerminals([Entity<TerminalView>; 2]);

impl Render for TwoTerminals {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let halves = self.0.clone();
        let halves = halves.map(|terminal| div().w(px(400.)).h_full().child(terminal));
        div().size_full().flex().children(halves)
    }
}

#[gpui_kit::test]
async fn terminals_in_one_window_have_settings_of_their_own(cx: &mut TestAppContext) {
    const LIGHT: &terminal_themes::TerminalColors = &terminal_themes::SOLARIZED_LIGHT;
    cx.update(gpui_kit::init);
    let (window, root) = cx
        .update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                let views = [(); 2].map(|_| cx.new(|cx| TerminalView::new(window, cx)));
                cx.new(|_| TwoTerminals(views))
            })
        })
        .await
        .expect("open a window");
    let [left, right] = root.read_with(cx, |root, _| root.0.clone());
    let left = Fixture::focused(window, left, cx);
    let right = Fixture::focused(window, right, cx);
    right.resize_window(size(px(800.), px(608.)), cx);
    let settings = TerminalSettings {
        colors: LIGHT,
        font_size: px(28.),
        cursor: CursorStyle {
            shape: CursorShape::Underline,
            blinks: false,
        },
        ..Default::default()
    };
    right.set(settings, cx);
    for terminal in [&left, &right] {
        terminal.feed("\x1b[41m \x1b[m\x1b[1;1H", cx);
    }
    let sizes = [&left, &right].map(|terminal| {
        // The headless font is as wide as 17 whole pixels at size 28, and 37 high.
        filled(terminal, FOREGROUND, cx);
        let size = terminal.view.read_with(cx, |view, _| view.size());
        (size.columns, size.rows)
    });
    assert_eq!(sizes, [(50, 32), (23, 16)]);
    let mut areas = |color: tokens::Color| filled(&left, color.to_hex(), cx);
    assert_eq!(areas(tokens::SURFACE), [[0., 0., 400., 608.]]);
    assert_eq!(areas(LIGHT.background), [[400., 0., 800., 608.]]);
    assert_eq!(areas(LIGHT.ansi[1]), [[400., 0., 417., 37.]]);
    // The strokes grow with the font.
    assert_eq!(areas(LIGHT.cursor), [[400., 33., 417., 37.]]);
}

#[gpui_kit::test]
async fn a_new_theme_recolors_the_history_but_nothing_a_program_has_set(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    // A color of the palette, one of the program and a redefined one.
    terminal.feed(
        "\x1b]4;2;#010203\x07\x1b[41m \x1b[48;2;4;5;6m \x1b[42m \x1b[m",
        cx,
    );
    terminal.feed("\r\n".repeat(50), cx);
    let settings = TerminalSettings {
        colors: &terminal_themes::NORD,
        ..Default::default()
    };
    terminal.set(settings, cx);
    terminal.turn_wheel(20., cx);
    let nord_red = terminal_themes::NORD.ansi[1].to_hex();
    for (column, color) in [nord_red, 0x040506, 0x010203].into_iter().enumerate() {
        let left = column as f32 * CELL.0;
        assert_eq!(filled(&terminal, color, cx), [[left, 0., left + 8., 19.]]);
    }
}

#[gpui_kit::test]
async fn highlights_the_selection_in_the_color_of_the_theme(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    let settings = TerminalSettings {
        colors: &terminal_themes::DRACULA,
        ..Default::default()
    };
    terminal.set(settings, cx);
    terminal.feed("abc", cx);
    terminal.drag(left_of(1, 0), right_of(1, 0), cx);
    let selection = terminal_themes::DRACULA.selection.to_hex();
    assert_eq!(filled(&terminal, selection, cx), [[8., 0., 16., 19.]]);
}

#[gpui_kit::test]
async fn reports_the_last_of_many_font_sizes_once(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    let with_font_size = |font_size| TerminalSettings {
        font_size: px(font_size),
        ..Default::default()
    };
    for font_size in 8..=28 {
        terminal.set(with_font_size(font_size as f32), cx);
        terminal.update(cx, |_, window, cx| window.render_frame(cx));
    }
    terminal.settle(cx);
    let current = |cx: &mut TestAppContext| terminal.view.read_with(cx, |view, _| view.size());
    let last = current(cx);
    assert_eq!((last.columns, last.rows), (47, 16));
    assert_eq!(terminal.events.take(), [TerminalViewEvent::Resized(last)]);

    // The largest size in no space at all.
    terminal.set(with_font_size(32.), cx);
    terminal.resize_window(size(px(1.), px(1.)), cx);
    terminal.feed("漢字\r\n漢", cx);
    terminal.update(cx, |_, window, cx| window.render_frame(cx));
    let smallest = current(cx);
    assert_eq!((smallest.columns, smallest.rows), (2, 1));
}

#[gpui_kit::test]
async fn the_chosen_cursor_applies_until_a_program_wants_another(cx: &mut TestAppContext) {
    const BLOCK: Edges = [0., 0., 8., 19.];
    const BAR: Edges = [0., 0., 2., 19.];
    const UNDERLINE: Edges = [0., 17., 8., 19.];
    let terminal = Fixture::open(cx).await;
    let with_shape = |shape| TerminalSettings {
        cursor: CursorStyle {
            shape,
            blinks: false,
        },
        ..Default::default()
    };
    terminal.feed("\x1b]2;title\x07", cx);
    cx.run_until_parked();
    terminal.events.take();
    let cursor = |cx: &mut TestAppContext| filled(&terminal, FOREGROUND, cx);

    terminal.set(with_shape(CursorShape::Bar), cx);
    assert_eq!(cursor(cx), [BAR]);
    terminal.feed("\x1b[4 q", cx);
    assert_eq!(cursor(cx), [UNDERLINE]);
    terminal.set(with_shape(CursorShape::Block), cx);
    assert_eq!(cursor(cx), [UNDERLINE]);
    terminal.feed("\x1b[0 q", cx);
    assert_eq!(cursor(cx), [BLOCK]);
    terminal.set(with_shape(CursorShape::Underline), cx);
    terminal.view.update(cx, |view, cx| view.restart(cx));
    assert_eq!(cursor(cx), [UNDERLINE]);

    // Not even with the next output.
    terminal.feed("a", cx);
    terminal.settle(cx);
    assert_eq!(*terminal.events.borrow(), [], "no new title");
}

#[gpui_kit::test]
async fn monitor_shows_the_theme_of_its_terminal(cx: &mut TestAppContext) {
    let terminal = open_monitored(cx).await;
    terminal.feed("\x1b[41m  ", cx);
    let settings = TerminalSettings {
        colors: &terminal_themes::GRUVBOX_LIGHT,
        ..Default::default()
    };
    terminal.set(settings, cx);
    terminal.settle(cx);
    let red = terminal_themes::GRUVBOX_LIGHT.ansi[1].to_hex();
    assert_eq!(filled(&terminal, red, cx)[1], [400., 0., 408., 9.]);
    let background = terminal_themes::GRUVBOX_LIGHT.background.to_hex();
    assert_eq!(filled(&terminal, background, cx)[1], [400., 0., 600., 304.]);
}

/// Fonts by the number in their name, which says how many times as wide they are, and
/// which of them text was laid out in.
#[derive(Default)]
struct NumberedFonts(Mutex<BTreeSet<usize>>);

impl PlatformTextSystem for NumberedFonts {
    fn font_id(&self, font: &Font) -> Result<FontId> {
        let number = font.family.strip_prefix("Font ");
        Ok(FontId(number.map_or(0, |number| number.parse().unwrap())))
    }

    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        let used = runs.iter().map(|run| run.font_id.0);
        self.0.lock().unwrap().extend(used);
        let mut line = NoopTextSystem.layout_line(text, font_size, runs);
        line.width *= runs[0].font_id.0.max(1) as f32;
        line
    }

    fn add_fonts(&self, _: Vec<Cow<'static, [u8]>>) -> Result<()> {
        Ok(())
    }

    fn all_font_names(&self) -> Vec<String> {
        Vec::new()
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        NoopTextSystem.font_metrics(font_id)
    }

    fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
        NoopTextSystem.typographic_bounds(font_id, glyph_id)
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        NoopTextSystem.advance(font_id, glyph_id)
    }

    fn glyph_for_char(&self, font_id: FontId, character: char) -> Option<GlyphId> {
        NoopTextSystem.glyph_for_char(font_id, character)
    }

    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        NoopTextSystem.glyph_raster_bounds(params)
    }

    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        NoopTextSystem.rasterize_glyph(params, bounds)
    }

    fn recommended_rendering_mode(&self, font_id: FontId, size: Pixels) -> TextRenderingMode {
        NoopTextSystem.recommended_rendering_mode(font_id, size)
    }
}

#[test]
fn a_terminal_and_its_monitor_have_the_chosen_font() {
    let fonts = Arc::new(NumberedFonts::default());
    let dispatcher = TestDispatcher::new(0);
    let mut cx = TestAppContext::build_with_text_system(dispatcher, None, fonts.clone());
    let foreground = cx.foreground_executor().clone();
    let terminal = foreground.block_test(open_monitored(&mut cx));
    for (number, cell_width, columns) in [(1, 8., 50), (2, 17., 23)] {
        fonts.0.lock().unwrap().clear();
        let settings = TerminalSettings {
            font: format!("Font {number}").into(),
            ..Default::default()
        };
        terminal.set(settings, &mut cx);
        terminal.feed(format!("\r{number}\x1b[48;2;1;2;3m \x1b[m"), &mut cx);
        terminal.settle(&mut cx);
        assert_eq!(*fonts.0.lock().unwrap(), BTreeSet::from([number]));
        let size = terminal.view.read_with(&cx, |view, _| view.size());
        assert_eq!(size.columns, columns);
        let [left, _, right, _] = filled(&terminal, 0x010203, &mut cx)[0];
        assert_eq!([left, right], [cell_width, 2. * cell_width]);
    }
}

#[gpui_kit::test]
async fn preview_looks_like_a_terminal_with_the_keyboard_but_takes_nothing(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    let (window, view) = cx
        .update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| TerminalView::preview("$ ls\r\na\x02bc\x03d\r\n$ ", window, cx))
            })
        })
        .await
        .expect("open a window");
    let preview = Fixture::focused(window, view, cx);
    preview.update(cx, |_, window, cx| window.blur(cx));
    let settings = TerminalSettings {
        colors: &terminal_themes::NORD,
        ..Default::default()
    };
    preview.set(settings, cx);
    let selection =
        |cx: &mut TestAppContext| filled(&preview, terminal_themes::NORD.selection.to_hex(), cx);
    let cursor =
        |cx: &mut TestAppContext| filled(&preview, terminal_themes::NORD.cursor.to_hex(), cx);
    // Every new size starts anew.
    for width in [400., 160., 800.] {
        preview.resize_window(size(px(width), px(300.)), cx);
        assert_eq!(selection(cx), [[8., 19., 24., 38.]]);
        assert_eq!(cursor(cx), [[16., 38., 24., 57.]], "filled");
    }

    preview.settle(cx);
    preview.events.take();
    preview.update(cx, |view, window, cx| {
        window.render_frame(cx);
        window.dispatch_keystroke(Keystroke::parse("tab").expect("a valid keystroke"), cx);
        assert!(!view.focus_handle(cx).is_focused(window));
        // Even if it had the keyboard.
        window.focus(&view.focus_handle(cx), cx);
        window.render_frame(cx);
    });
    preview.press("a->a", cx);
    preview.press("enter", cx);
    preview.drag(left_of(0, 0), right_of(3, 0), cx);
    assert_eq!(selection(cx), [[8., 19., 24., 38.]]);
    assert_eq!(*preview.events.borrow(), []);
}

fn blinking(shape: CursorShape) -> TerminalSettings {
    TerminalSettings {
        cursor: CursorStyle {
            shape,
            blinks: true,
        },
        ..Default::default()
    }
}

fn wait(milliseconds: u64, cx: &mut TestAppContext) {
    cx.executor()
        .advance_clock(Duration::from_millis(milliseconds));
    cx.run_until_parked();
}

fn shows_cursor(terminal: &Fixture, cx: &mut TestAppContext) -> bool {
    !filled(terminal, FOREGROUND, cx).is_empty()
}

#[gpui_kit::test]
async fn blinks_in_every_shape(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    for shape in [CursorShape::Block, CursorShape::Bar, CursorShape::Underline] {
        terminal.set(blinking(shape), cx);
        terminal.feed("\r", cx);
        for _ in 0..3 {
            assert!(shows_cursor(&terminal, cx));
            wait(499, cx);
            assert!(shows_cursor(&terminal, cx));
            wait(1, cx);
            assert!(!shows_cursor(&terminal, cx));
            wait(499, cx);
            assert!(!shows_cursor(&terminal, cx));
            wait(1, cx);
        }
    }
}

#[gpui_kit::test]
async fn shows_the_cursor_while_something_happens(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    terminal.set(blinking(CursorShape::Block), cx);
    let hide = |cx: &mut TestAppContext| {
        assert!(shows_cursor(&terminal, cx));
        wait(500, cx);
        assert!(!shows_cursor(&terminal, cx));
    };
    hide(cx);
    terminal.press("up", cx);
    assert!(shows_cursor(&terminal, cx));
    // For a whole turn after the last output, however often that comes.
    for _ in 0..5 {
        wait(400, cx);
        terminal.feed("\r", cx);
        assert!(shows_cursor(&terminal, cx));
    }
    wait(499, cx);
    hide(cx);
}

#[gpui_kit::test]
async fn blinks_as_the_program_wants_until_it_resets_that(cx: &mut TestAppContext) {
    let terminal = Fixture::open(cx).await;
    let blinks = |output: &str, cx: &mut TestAppContext| {
        terminal.feed(output, cx);
        assert!(shows_cursor(&terminal, cx));
        wait(500, cx);
        !shows_cursor(&terminal, cx)
    };
    for (output, expected) in [("", false), ("\x1b[5 q", true), ("\x1b[0 q", false)] {
        assert_eq!(blinks(output, cx), expected, "{output:?}");
    }
    assert!(blinks("\x1b[?12h", cx));
    assert!(!blinks("\x1b[?12l", cx));

    // A program that only asks does not want anything.
    terminal.feed("\x1b[?12$p", cx);
    terminal.set(blinking(CursorShape::Block), cx);
    assert!(blinks("", cx));
    assert!(!blinks("\x1b[2 q\x1b[?12$p", cx));
    assert!(
        !blinks("\x1b[?12l", cx),
        "the program still wants it steady"
    );
    assert!(blinks("\x1b[0 q", cx));
    // What `endwin` of ncurses sends, so that every program ends with it.
    assert!(blinks("\x1b[?12l\x1b[?25h", cx));
    terminal.set(blinking(CursorShape::Bar), cx);
    assert!(blinks("", cx));
    // The shape is not that mode's business.
    terminal.feed("\x1b[4 q\x1b[?12l", cx);
    assert_eq!(filled(&terminal, FOREGROUND, cx), [[0., 17., 8., 19.]]);

    terminal.feed("\x1b[?25l", cx);
    assert!(!shows_cursor(&terminal, cx));
    wait(500, cx);
    assert!(!shows_cursor(&terminal, cx));
}

/// Shows a terminal, unless it is hidden, and counts how often it is drawn.
struct CountingTerminal {
    terminal: Entity<TerminalView>,
    is_hidden: bool,
    draws: Rc<Cell<usize>>,
}

impl Render for CountingTerminal {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        self.draws.set(self.draws.get() + 1);
        div()
            .size_full()
            .children((!self.is_hidden).then(|| self.terminal.clone()))
    }
}

#[gpui_kit::test]
async fn only_a_terminal_with_the_keyboard_draws_again_to_blink(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let draws = Rc::new(Cell::new(0));
    let (window, root) = cx
        .update(|cx| {
            let draws = draws.clone();
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                let terminal = cx.new(|cx| TerminalView::new(window, cx));
                cx.new(|_| CountingTerminal {
                    terminal,
                    is_hidden: false,
                    draws,
                })
            })
        })
        .await
        .expect("open a window");
    let view = root.read_with(cx, |root, _| root.terminal.clone());
    let terminal = Fixture::focused(window, view, cx);
    let changes = Rc::new(Cell::new(0));
    cx.update(|cx| {
        let changes = changes.clone();
        cx.observe(&terminal.view, move |_, _| changes.set(changes.get() + 1))
            .detach();
    });
    let draws_in_three_seconds = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        draws.set(0);
        changes.set(0);
        for _ in 0..30 {
            wait(100, cx);
        }
        // Whoever observes the terminal, such as a monitor, has nothing to do.
        assert_eq!(changes.get(), 0);
        draws.get()
    };
    assert_eq!(draws_in_three_seconds(cx), 0, "it does not blink");
    terminal.set(blinking(CursorShape::Block), cx);
    assert_eq!(draws_in_three_seconds(cx), 6);
    let set_input_enabled = |enabled, cx: &mut TestAppContext| {
        let view = &terminal.view;
        view.update(cx, |view, cx| view.set_input_enabled(enabled, cx));
    };
    set_input_enabled(false, cx);
    assert_eq!(draws_in_three_seconds(cx), 0, "nobody can type");
    set_input_enabled(true, cx);

    // Like a tab that the user leaves and comes back to.
    terminal.feed("\r", cx);
    let show = |is_shown: bool, cx: &mut TestAppContext| {
        terminal.update(cx, |view, window, cx| {
            root.update(cx, |root, cx| {
                root.is_hidden = !is_shown;
                cx.notify();
            });
            match is_shown {
                true => window.focus(&view.focus_handle(cx), cx),
                false => window.blur(cx),
            }
        });
        cx.run_until_parked();
    };
    show(false, cx);
    wait(700, cx);
    show(true, cx);
    assert!(shows_cursor(&terminal, cx));

    terminal.update(cx, |_, window, cx| window.blur(cx));
    assert_eq!(draws_in_three_seconds(cx), 0, "without the keyboard");
    terminal.update(cx, |view, window, cx| {
        window.focus(&view.focus_handle(cx), cx);
    });
    assert_eq!(draws_in_three_seconds(cx), 6);
    VisualTestContext::from_window(window, cx).deactivate_window();
    assert_eq!(draws_in_three_seconds(cx), 0, "in an inactive window");
    assert!(shows_cursor(&terminal, cx), "at least its outline");
}

#[gpui_kit::test]
async fn preview_blinks_without_the_keyboard(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (window, view) = cx
        .update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| TerminalView::preview("", window, cx))
            })
        })
        .await
        .expect("open a window");
    let preview = Fixture::focused(window, view, cx);
    preview.update(cx, |_, window, cx| window.blur(cx));
    preview.set(blinking(CursorShape::Block), cx);
    for shown in [true, false, true, false] {
        assert_eq!(shows_cursor(&preview, cx), shown);
        wait(500, cx);
    }
    VisualTestContext::from_window(window, cx).deactivate_window();
    for _ in 0..3 {
        assert!(shows_cursor(&preview, cx));
        wait(500, cx);
    }
}
