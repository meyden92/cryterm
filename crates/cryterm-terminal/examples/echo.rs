//! Shows the terminal view without a connection: a fixed output first, with
//! enough lines to scroll through and to select from, then every input as the
//! bytes it sends. The monitor of the terminal is beside it.

use cryterm_terminal::{Monitor, MonitorElement, TerminalView, TerminalViewEvent};
use cryterm_ui::tokens;
use gpui_kit::{
    Context, Entity, Focusable, Hsla, IntoElement, QuitMode, Render, Window, WindowOptions, div,
    prelude::*, px,
};

const DEMO: &str = concat!(
    "\x1b]2;CryTerm echo\x07",
    "\x1b[1mbold\x1b[0m \x1b[3mitalic\x1b[0m \x1b[4munderlined\x1b[0m \x1b[4:3mcurly\x1b[0m ",
    "\x1b[9mstruck through\x1b[0m \x1b[7minverse\x1b[0m \x1b[2mdim\x1b[0m\r\n",
    "\x1b[31mred \x1b[32mgreen \x1b[33myellow \x1b[34mblue \x1b[35mmagenta \x1b[36mcyan\x1b[0m ",
    "\x1b[38;5;208m256 colors\x1b[0m \x1b[38;2;255;105;180m24 bit\x1b[0m ",
    "\x1b[41m \x1b[42m \x1b[43m \x1b[44m \x1b[45m \x1b[46m \x1b[0m\r\n\r\n",
    "┌──────┬──────┐ ╔══════╦══════╗ ┏━━━━━━┳━━━━━━┓ ╭──────╮ ╲╱\r\n",
    "│ 漢字 │ ab   │ ║ 🦀🚀 ║ ab   ║ ┃ é  ü ┃ ab   ┃ │ ┄┄┈┈ │ ╱╲\r\n",
    "├──────┼──────┤ ╠══════╬══════╣ ┣━━━━━━╋━━━━━━┫ │ ┆ ┋  │ ╳╳\r\n",
    "└──────┴──────┘ ╚══════╩══════╝ ┗━━━━━━┻━━━━━━┛ ╰──────╯\r\n",
    "▁▂▃▄▅▆▇█▉▊▋▌▍▎▏ ░░▒▒▓▓██ ▖▗▘▝▚▞▙▛▜▟ ▀▄▀▄\r\n",
    "👩‍💻 ❤️ 🇩🇪 日本語 a\u{308}o\u{308} ê @|[]{}\\~\r\n\r\n",
    "Type to see the bytes that are sent. Bracketed paste is on.\r\n\x1b[?2004h",
);

/// Numbered lines with words to select. Every tenth is long enough to wrap.
fn history() -> String {
    (1..=500)
        .map(|number| {
            let words =
                "word /path/to/file-1 (in brackets) ".repeat(if number % 10 == 0 { 12 } else { 1 });
            format!("line {number}: {words}\r\n")
        })
        .collect()
}

fn sent(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    format!("\"{}\" {bytes:02x?}\r\n", text.escape_debug())
}

struct Echo {
    terminal: Entity<TerminalView>,
    monitor: Entity<Monitor>,
}

impl Render for Echo {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let monitor = div()
            .h(px(160.))
            .border_1()
            .border_color(tokens::BORDER)
            .child(MonitorElement::new(self.monitor.clone()));
        div()
            .size_full()
            .flex()
            .child(div().flex_1().h_full().child(self.terminal.clone()))
            .child(
                div()
                    .w(tokens::SIDE_PANEL_WIDTH)
                    .h_full()
                    .p(tokens::SPACE_M)
                    .bg(Hsla::from(tokens::BACKGROUND))
                    .child(monitor),
            )
    }
}

fn main() {
    gpui_kit::application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx| {
            cryterm_ui::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                let view = cx.new(|cx| TerminalView::new(window, cx));
                cx.subscribe(&view, |view, event: &TerminalViewEvent, cx| {
                    let line = match event {
                        TerminalViewEvent::Input(input) => {
                            let bytes = view.read(cx).bytes_for(input, cx);
                            sent(&bytes.unwrap_or_default())
                        }
                        TerminalViewEvent::Scrolled(bytes) => sent(bytes),
                        TerminalViewEvent::Reply(bytes) => format!("reply: {}", sent(bytes)),
                        TerminalViewEvent::Resized(size) => format!(
                            "{} x {} cells, {} x {} pixels\r\n",
                            size.columns, size.rows, size.pixel_width, size.pixel_height
                        ),
                        TerminalViewEvent::TitleChanged(title) => {
                            format!("title: {}\r\n", title.as_deref().unwrap_or("none"))
                        }
                    };
                    view.update(cx, |view, cx| view.feed(line.as_bytes(), cx));
                })
                .detach();
                view.update(cx, |view, cx| {
                    view.feed(history().as_bytes(), cx);
                    view.feed(DEMO.as_bytes(), cx);
                });
                window.focus(&view.focus_handle(cx), cx);
                let monitor = cx.new(|cx| Monitor::new(&view, cx));
                cx.new(|_| Echo {
                    terminal: view,
                    monitor,
                })
            })
            .detach();
            cx.activate(true);
        });
}
