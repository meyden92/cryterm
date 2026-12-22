use gpui_kit::{QuitMode, platform::application};
use tracing_subscriber::{EnvFilter, filter::LevelFilter};

fn main() {
    init_logging();

    // macOS keeps an app running without windows by default.
    application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx| {
            cryterm_app::init(cx);
            let window = cryterm_app::open_main_window(cx);
            cx.spawn(async move |cx| match window.await {
                Ok(_) => tracing::info!("main window opened"),
                Err(error) => {
                    tracing::error!("failed to open the main window: {error:#}");
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
}

/// Logs to stderr at the level set by `RUST_LOG`, `info` by default.
fn init_logging() {
    let filter = EnvFilter::builder()
        .with_default_directive(LevelFilter::INFO.into())
        .from_env_lossy();
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
}
