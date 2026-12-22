//! The log of the app, which must never contain what a Host sends or a key.

use std::io::{IsTerminal, stderr};

use tracing::{Level, Subscriber};
use tracing_subscriber::{
    EnvFilter,
    filter::{LevelFilter, filter_fn},
    fmt::MakeWriter,
    layer::SubscriberExt,
};

/// Logs to `writer` at the level that `directives`, the content of `RUST_LOG`,
/// asks for, `info` by default.
pub fn subscriber<W>(directives: &str, writer: W) -> impl Subscriber + Send + Sync
where
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    let level = EnvFilter::builder()
        .with_default_directive(LevelFilter::INFO.into())
        .parse_lossy(directives);
    // Below `info`, alacritty_terminal and vte log the output of the Host, and
    // russh logs packets. A filter of its own, because `RUST_LOG` could
    // override a directive, and for all dependencies, because a new one or an
    // update may do the same.
    let no_details_of_dependencies = filter_fn(|metadata| {
        *metadata.level() <= Level::INFO || metadata.target().starts_with("cryterm")
    });
    tracing_subscriber::registry()
        .with(level)
        .with(no_details_of_dependencies)
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(stderr().is_terminal())
                .with_writer(writer),
        )
}
