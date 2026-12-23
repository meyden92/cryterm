//! What dependencies log at `debug` and `trace` contains the output of the
//! Host, and some name a server, so `RUST_LOG` must not be able to ask for it.

mod support;

use cryterm_app::logging;
use cryterm_terminal::{Terminal, TerminalSize};
use support::log::Log;
use tracing_subscriber::util::SubscriberInitExt;

#[test]
fn keeps_the_output_of_the_host_out_of_the_log_at_any_level() {
    let log = Log::default();
    let writer = log.clone();
    let directives = "trace,vte=trace,alacritty_terminal=trace,russh=trace";
    logging::subscriber(directives, move || writer.clone(), false).init();

    let mut terminal = Terminal::new(TerminalSize {
        columns: 80,
        rows: 24,
        pixel_width: 640,
        pixel_height: 384,
    });
    // An unknown mode and a title, which alacritty_terminal both logs.
    terminal.feed(b"\x1b[?9876h\x1b]2;top-secret\x07");
    tracing::trace!(target: "cryterm_app", "own message");
    tracing::info!(target: "russh", "message of a dependency");
    tracing::error!(target: "rustls_platform_verifier::verification", "sync.example.org");

    let log = log.text();
    assert!(log.contains("own message"), "{log}");
    assert!(log.contains("message of a dependency"), "{log}");
    assert!(!log.contains("top-secret"), "{log}");
    assert!(!log.contains("9876"), "{log}");
    assert!(!log.contains("sync.example.org"), "{log}");
}
