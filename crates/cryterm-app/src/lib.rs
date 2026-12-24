//! The CryTerm desktop app.

mod app_window;
mod approval_dialog;
mod approval_texts;
mod areas;
mod auto_locker;
mod background;
mod backup_password_form;
mod backup_settings;
mod backup_texts;
mod closed_dialogs;
mod command;
mod command_palette;
mod command_text;
mod conflict_section;
mod connection_queue;
mod delete_key_dialog;
mod deleted_notice;
mod deletion_form;
mod devices_section;
mod disputed_way;
#[cfg(debug_assertions)]
pub mod example_hosts;
mod exists_dialog;
mod file_drag;
mod file_list;
mod file_pane;
mod file_place;
mod file_texts;
mod files_area;
mod files_settings;
mod first_click;
mod form_dialog;
mod forward_activity;
mod forwarding_area;
mod global_terminal_settings;
mod group_menu;
mod groups;
mod history_section;
mod host_choice;
mod host_files;
mod host_form;
mod host_import;
mod host_key_import;
mod host_keys_view;
mod hosts;
mod hosts_area;
mod hosts_choice;
mod identities;
mod identity_details;
mod identity_form;
mod import_change;
mod import_source;
mod import_ways;
mod join_view;
mod key_details;
mod key_export;
mod key_import;
mod key_requests;
mod key_store;
mod keys_area;
mod known_hosts;
mod last_used;
mod leave_sync;
mod local_shell;
mod lock_screen;
mod lock_settings;
pub mod logging;
mod login_dialog;
mod login_form;
mod login_owner;
mod login_way;
mod lost_secrets;
mod monitor_tile;
mod name_form;
mod new_password_form;
mod open_backup_form;
mod open_connections;
mod open_files;
mod open_tabs_keeper;
mod output;
mod panel_form;
mod passphrase_form;
mod permissions_form;
mod port_forward_details;
mod port_forward_form;
mod port_forwards;
mod production_settings;
mod programs;
mod question;
mod quick_target;
mod quick_unlock;
mod quick_unlock_settings;
mod recovery_code_form;
mod recovery_code_settings;
mod recovery_code_view;
mod renaming;
mod restore_form;
mod risk_bar;
mod risky_input;
mod route;
mod row_selection;
mod running_time;
mod runtime;
mod save_key_form;
mod save_workspace;
mod secret_clipboard;
mod session_pane;
mod sessions;
mod settings_area;
mod setup;
mod shell_pane;
mod shortcut_settings;
mod shortcuts;
mod side_panel;
mod sign_in_view;
mod snippet_details;
mod snippet_dialog;
mod snippet_form;
mod snippets;
mod snippets_area;
mod snippets_panel;
mod start_over_form;
mod started_forward;
mod suggestions;
mod sync_indicator;
mod sync_settings;
mod sync_state;
mod sync_texts;
mod tab_drag;
mod tag_chip;
mod tags_field;
mod terminal_dialog;
mod terminal_pane;
mod terminal_settings;
mod terminal_settings_form;
mod tiling;
mod transfer_list;
mod transfers;
mod trash_area;
mod turn_on_sync;
mod upload_view;
mod variables;
mod vault_form;
mod vault_state;
mod working_copies;
mod workspace_details;
mod workspace_tab;
mod workspaces;

pub use app_window::AppWindow;
pub use auto_locker::AutoLocker;
pub use connection_queue::{ConnectionQueue, Place, Start};
pub use file_pane::TrashForTests;
pub use host_files::{FilesState, Hold, HostFiles};
pub use host_import::SuggestedSshConfig;
pub use hosts::{Hosts, host_element_id};
pub use identities::Identities;
pub use key_store::{CredentialStore, KeyStore, KeyStoreError, StoredKeys};
pub use known_hosts::KnownHosts;
pub use port_forwards::PortForwards;
pub use programs::{program_for, remember_program};
pub use quick_target::{QuickTarget, QuickTargetError, parse_quick_target};
pub use quick_unlock::{
    Availability, QuickUnlock, QuickUnlockError, QuickUnlockQuestion, QuickUnlocker,
    SystemQuickUnlock,
};
pub use route::RouteError;
pub use secret_clipboard::{ClipboardUnreachable, SecretClipboard, SystemClipboard};
pub use session_pane::{Need, SessionPane, SessionState};
pub use sessions::Sessions;
pub use shell_pane::ShellPane;
pub use snippets::Snippets;
pub use started_forward::ForwardState;
pub use sync_state::{SyncEvent, SyncState};
pub use terminal_pane::{PaneTarget, TerminalPane};
pub use variables::{fill, variables};
pub use vault_state::{VaultEvent, VaultPhase, VaultState};
pub use workspace_tab::WorkspaceTab;
pub use workspaces::{Workspaces, workspace_element_id};

use std::path::PathBuf;

use gpui_kit::{
    App, AppContext, BorrowAppContext, Pixels, Size, Task, TitlebarOptions, WindowBounds,
    WindowDecorations, WindowHandle, WindowOptions, base::Root, component::TitleBar, px, size,
};

use crate::{
    areas::{AREAS, AreaContext},
    command::{COMMANDS, Command, Run},
    secret_clipboard::RealClipboard,
};

/// Prepares the user interface and the commands. When the app quits, all connections and
/// local shells end, and what is still being written is finished. Call it once, before opening
/// a window.
pub fn init(cx: &mut App) {
    cryterm_ui::init(cx);
    command::init(cx);
    file_pane::init(cx);
    cx.set_global(SecretClipboard::new(Box::<RealClipboard>::default(), cx));
    cx.on_app_quit(|cx| {
        // GPUI waits for this only for a fraction of a second.
        open_tabs_keeper::save_before_quitting(cx);
        shell_pane::end_all(cx);
        let ended = open_connections::end_all(cx);
        cx.update_global::<SecretClipboard, _>(|clipboard, cx| clipboard.clear(cx));
        background::finish_before_quitting(cx);
        ended
    })
    .detach();
}

const SMALLEST_WINDOW: Size<Pixels> = size(px(880.), px(540.));

/// Opens the main window with [`AppWindow`] as its content. Once the Vault in
/// `data_dir` is open, it offers the Hosts in it. Files of Hosts that other programs edit are
/// in the folder `working_copies`.
///
/// GPUI opens windows on a later turn of the event loop, so the result is a
/// task. Dropping it while it is pending cancels the request.
pub fn open_main_window(
    data_dir: PathBuf,
    working_copies: PathBuf,
    cx: &mut App,
) -> Task<anyhow::Result<WindowHandle<Root>>> {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(1280.), px(800.)), cx)),
        window_min_size: Some(SMALLEST_WINDOW),
        titlebar: Some(TitlebarOptions {
            title: Some("CryTerm".into()),
            ..TitleBar::title_bar_options()
        }),
        // Otherwise Linux adds a title bar of its own above ours. The other
        // systems ignore it.
        window_decorations: Some(WindowDecorations::Client),
        // Linux finds the name and icon of the app in the desktop entry with this name.
        app_id: Some("cryterm".into()),
        #[cfg(target_os = "linux")]
        icon: Some(window_icon()),
        ..TitleBar::window_options()
    };
    cx.open_window(options, |window, cx| {
        let app_window = cx.new(|cx| AppWindow::new(data_dir, working_copies, window, cx));
        cx.new(|cx| Root::new(app_window, window, cx))
    })
}

/// What X11 shows without a desktop entry.
#[cfg(target_os = "linux")]
fn window_icon() -> std::sync::Arc<image::RgbaImage> {
    let icon = image::load_from_memory(include_bytes!("../icons/CryTerm-256.png"));
    std::sync::Arc::new(icon.expect("the icon is a PNG").into_rgba8())
}
