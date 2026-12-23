use std::{
    env,
    io::{self, IsTerminal},
    path::PathBuf,
    process::exit,
};

use cryterm_app::{Host, LaunchTarget, USAGE, logging};
use gpui_kit::{QuitMode, platform::application};
use tracing_subscriber::util::SubscriberInitExt;

fn main() {
    let directives = env::var("RUST_LOG").unwrap_or_default();
    logging::subscriber(&directives, io::stderr, io::stderr().is_terminal()).init();
    // Debuggers need what this takes away.
    if cfg!(not(debug_assertions))
        && let Err(error) = secmem_proc::harden_process()
    {
        tracing::warn!("other programs may be able to read the memory of CryTerm: {error}");
    }
    let target = LaunchTarget::from_args(env::args_os().skip(1)).unwrap_or_else(|error| {
        eprintln!("error: {error}\n\n{USAGE}");
        exit(2);
    });
    let hosts = example_hosts();
    let data_dir = data_dir();

    // macOS keeps an app running without windows by default.
    application()
        .with_assets(cryterm_ui::Assets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx| {
            cryterm_app::init(cx);
            let window = cryterm_app::open_main_window(hosts, target, data_dir, cx);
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

/// The folder of the Vault.
fn data_dir() -> PathBuf {
    #[cfg(debug_assertions)]
    if let Some(dir) = env::var_os("CRYTERM_DATA_DIR") {
        return dir.into();
    }
    let Some(dir) = dirs::data_dir() else {
        eprintln!("error: the system names no folder for the data of the user");
        exit(2);
    };
    dir.join("CryTerm")
}

/// The example Hosts, if the environment names a key file for them.
#[cfg(debug_assertions)]
fn example_hosts() -> Vec<Host> {
    let Some(key_file) = env::var_os("CRYTERM_EXAMPLE_HOSTS") else {
        return Vec::new();
    };
    cryterm_app::example_hosts::load(key_file.as_ref()).unwrap_or_else(|error| {
        eprintln!("error: {error}");
        exit(2);
    })
}

#[cfg(not(debug_assertions))]
fn example_hosts() -> Vec<Host> {
    Vec::new()
}
