use std::{
    env,
    io::{self, IsTerminal},
    process::exit,
};

use cryterm_app::{LaunchTarget, USAGE, logging};
use gpui_kit::{QuitMode, platform::application};
use tracing_subscriber::util::SubscriberInitExt;

fn main() {
    let directives = env::var("RUST_LOG").unwrap_or_default();
    logging::subscriber(&directives, io::stderr, io::stderr().is_terminal()).init();
    let target = LaunchTarget::from_args(env::args_os().skip(1)).unwrap_or_else(|error| {
        eprintln!("error: {error}\n\n{USAGE}");
        exit(2);
    });

    // macOS keeps an app running without windows by default.
    application()
        .with_assets(cryterm_ui::Assets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx| {
            cryterm_app::init(cx);
            let window = cryterm_app::open_main_window(Vec::new(), target, cx);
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
