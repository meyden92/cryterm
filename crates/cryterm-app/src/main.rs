// Otherwise Windows opens a console beside the window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{
    env,
    io::{self, IsTerminal},
    path::PathBuf,
    process::exit,
    sync::Arc,
};

use cryterm_app::{
    CredentialStore, QuickUnlocker, StoredKeys, SuggestedSshConfig, SystemQuickUnlock, logging,
};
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
    #[cfg(debug_assertions)]
    let example_hosts = example_hosts();
    let data_dir = data_dir();
    let working_copies = working_copies();

    // macOS keeps an app running without windows by default.
    application()
        .with_assets(cryterm_ui::Assets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx| {
            cryterm_app::init(cx);
            #[cfg(debug_assertions)]
            if let Some(example_hosts) = example_hosts {
                cx.set_global(example_hosts);
            }
            if let Some(home) = dirs::home_dir() {
                cx.set_global(SuggestedSshConfig(home.join(".ssh/config")));
            }
            cx.set_global(StoredKeys::new(Box::new(CredentialStore)));
            cx.set_global(QuickUnlocker::new(Arc::new(SystemQuickUnlock)));
            let window = cryterm_app::open_main_window(data_dir, working_copies, cx);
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

/// The folder for files of Hosts that other programs edit. No backup needs them.
fn working_copies() -> PathBuf {
    #[cfg(debug_assertions)]
    if let Some(dir) = env::var_os("CRYTERM_DATA_DIR") {
        return PathBuf::from(dir).join("working-copies");
    }
    let Some(dir) = dirs::cache_dir() else {
        eprintln!("error: the system names no folder for the cache of the user");
        exit(2);
    };
    dir.join("CryTerm").join("working-copies")
}

/// The example Hosts, if the environment names a key file for them.
#[cfg(debug_assertions)]
fn example_hosts() -> Option<cryterm_app::example_hosts::ExampleHosts> {
    let key_file = PathBuf::from(env::var_os("CRYTERM_EXAMPLE_HOSTS")?);
    match cryterm_app::example_hosts::ExampleHosts::load(&key_file) {
        Ok(hosts) => Some(hosts),
        Err(reason) => {
            let key_file = key_file.display();
            eprintln!("error: cannot use the key file {key_file}: {reason}");
            exit(2);
        }
    }
}
