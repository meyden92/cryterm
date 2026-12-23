//! The CryTerm desktop app.

mod app_window;
mod areas;
mod background;
mod command;
mod command_palette;
mod delete_key_dialog;
#[cfg(debug_assertions)]
pub mod example_hosts;
mod first_click;
mod form_dialog;
mod host;
mod hosts_area;
mod key_details;
mod key_import;
mod keys_area;
mod last_used;
mod launch;
mod lock_screen;
pub mod logging;
mod monitor_tile;
mod name_form;
mod new_password_form;
mod passphrase_form;
mod recovery_code_view;
mod running_time;
mod secret_clipboard;
mod session_tab;
mod sessions;
mod settings_area;
mod setup;
mod side_panel;
mod start_over_form;
mod vault_form;
mod vault_state;

pub use app_window::AppWindow;
pub use host::{Host, Hosts};
pub use launch::{LaunchError, LaunchTarget, USAGE};
pub use secret_clipboard::{ClipboardUnreachable, SecretClipboard, SystemClipboard};
pub use session_tab::{SessionState, SessionTab};
pub use sessions::Sessions;
pub use vault_state::{VaultEvent, VaultPhase, VaultState};

use std::path::PathBuf;

use gpui_kit::{
    App, AppContext, BorrowAppContext, Task, TitlebarOptions, WindowBounds, WindowDecorations,
    WindowHandle, WindowOptions, base::Root, component::TitleBar, px, size,
};

use crate::{
    areas::{AREAS, AreaContext},
    command::{COMMANDS, Command, Run},
    host::HostId,
    secret_clipboard::RealClipboard,
};

/// Prepares the user interface and the commands. When the app quits, all sessions
/// end, and what is still being written is finished. Call it once, before opening
/// a window.
pub fn init(cx: &mut App) {
    cryterm_ui::init(cx);
    command::init(cx);
    cx.set_global(SecretClipboard::new(Box::<RealClipboard>::default(), cx));
    cx.on_app_quit(|cx| {
        // GPUI waits for this only for a fraction of a second.
        let ended = session_tab::end_all(cx);
        cx.update_global::<SecretClipboard, _>(|clipboard, cx| clipboard.clear(cx));
        background::finish_before_quitting(cx);
        ended
    })
    .detach();
}

/// Opens the main window with [`AppWindow`] as its content. Once the Vault in
/// `data_dir` is open, it offers the Hosts and opens a Session with the target,
/// which is not one of them.
///
/// GPUI opens windows on a later turn of the event loop, so the result is a
/// task. Dropping it while it is pending cancels the request.
pub fn open_main_window(
    hosts: Vec<Host>,
    target: Option<LaunchTarget>,
    data_dir: PathBuf,
    cx: &mut App,
) -> Task<anyhow::Result<WindowHandle<Root>>> {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(1280.), px(800.)), cx)),
        window_min_size: Some(size(px(880.), px(540.))),
        titlebar: Some(TitlebarOptions {
            title: Some("CryTerm".into()),
            ..TitleBar::title_bar_options()
        }),
        // Otherwise Linux adds a title bar of its own above ours. The other
        // systems ignore it.
        window_decorations: Some(WindowDecorations::Client),
        ..TitleBar::window_options()
    };
    cx.open_window(options, |window, cx| {
        let app_window = cx.new(|cx| AppWindow::new(hosts, target, data_dir, window, cx));
        cx.new(|cx| Root::new(app_window, window, cx))
    })
}
