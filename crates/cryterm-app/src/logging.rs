//! The log of the app, which must never contain the output of a Host or a key.
//!
//! Single names from the SSH protocol that a Host chooses, like that of an
//! unknown request, do appear: russh logs them at `info` and `warn`, escaped.

use tracing::{Level, Subscriber};
use tracing_subscriber::{
    EnvFilter,
    filter::{LevelFilter, filter_fn},
    fmt::MakeWriter,
    layer::SubscriberExt,
};

/// Logs to `writer` at the level that `directives`, the content of `RUST_LOG`,
/// asks for, `info` by default. `colored` is for a writer that ends in a
/// terminal.
pub fn subscriber<W>(directives: &str, writer: W, colored: bool) -> impl Subscriber + Send + Sync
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
    // Names the Sync Server if its certificate is for another one.
    let no_names_of_servers =
        filter_fn(|metadata| !metadata.target().starts_with("rustls_platform_verifier"));
    tracing_subscriber::registry()
        .with(level)
        .with(no_details_of_dependencies)
        .with(no_names_of_servers)
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(colored)
                .with_writer(writer),
        )
}
