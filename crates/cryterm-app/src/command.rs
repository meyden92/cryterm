use gpui_kit::{
    Action, App, AppContext, EntityId, KeyBinding, OperatingSystem, assets::IconName, base::Root,
};

use crate::{AppWindow, HostId};

/// What the user can do from everywhere in the app.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    OpenCommandPalette,
    /// Opens the Command Palette with nothing but the Hosts.
    NewSession,
    /// Opens another Session with the Host that the window is about.
    OpenAnotherSession,
    /// Closes the shown tab, unless it is the Vault.
    CloseTab,
    /// Shows the Area with this index in [`AREAS`](crate::AREAS).
    ShowArea(usize),
    Connect(HostId),
    ShowSession(EntityId),
}

/// Runs a command in the main window, whatever has the keyboard.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = cryterm, no_json)]
pub struct Run(pub Command);

/// A command that is always the same, unlike those for one Host or Session.
pub struct CommandEntry {
    pub command: Command,
    pub title: &'static str,
    /// It has to be in [`cryterm_ui::Assets`].
    pub icon: IconName,
    pub shortcut: Option<Shortcut>,
    /// Whether it would do anything now. Otherwise the Command Palette leaves it
    /// out.
    pub is_possible: fn(&AppWindow, &App) -> bool,
}

/// The keys for a command. Ctrl without Shift belongs to the terminal.
pub struct Shortcut {
    pub mac: &'static str,
    /// On Windows and Linux.
    pub other: &'static str,
}

impl Shortcut {
    pub fn keys(&self, cx: &App) -> &'static str {
        match cx.platform_info().os {
            OperatingSystem::Mac => self.mac,
            _ => self.other,
        }
    }
}

/// All commands with a fixed place in the app. [`AppWindow`] runs them.
pub const COMMANDS: &[CommandEntry] = &[
    CommandEntry {
        command: Command::OpenCommandPalette,
        title: "Open command palette",
        icon: IconName::Search,
        shortcut: Some(Shortcut {
            mac: "cmd-k",
            other: "ctrl-shift-k",
        }),
        is_possible: |window, _| !window.palette_is_open(),
    },
    CommandEntry {
        command: Command::NewSession,
        title: "New session",
        icon: IconName::Plus,
        shortcut: None,
        is_possible: |_, _| true,
    },
    CommandEntry {
        command: Command::OpenAnotherSession,
        title: "Open another session",
        icon: IconName::Copy,
        shortcut: None,
        is_possible: |window, cx| window.host_with_session(cx).is_some(),
    },
    CommandEntry {
        command: Command::CloseTab,
        title: "Close tab",
        icon: IconName::Close,
        shortcut: Some(Shortcut {
            mac: "cmd-w",
            other: "ctrl-shift-w",
        }),
        is_possible: |window, cx| window.sessions().read(cx).active().is_some(),
    },
];

/// Binds the shortcuts and handles [`Run`]. Dialogs lie beside the content of
/// the window, so a handler there would miss the commands given in one.
pub(crate) fn init(cx: &mut App) {
    let bindings = COMMANDS.iter().filter_map(|entry| {
        let keys = entry.shortcut.as_ref()?.keys(cx);
        Some(KeyBinding::new(keys, Run(entry.command), None))
    });
    let bindings: Vec<_> = bindings.collect();
    cx.bind_keys(bindings);
    cx.on_action(|Run(command), cx| {
        let command = *command;
        // The window is not free before the action has been dispatched.
        cx.defer(move |cx| run(command, cx));
    });
}

fn run(command: Command, cx: &mut App) {
    let mut windows = cx.windows().into_iter();
    let Some(window) = windows.find_map(|window| window.downcast::<Root>()) else {
        return;
    };
    let result = cx.update_window(window.into(), |root, window, cx| {
        let root = root.downcast::<Root>().ok()?;
        let app_window = root.read(cx).view().clone().downcast::<AppWindow>().ok()?;
        app_window.update(cx, |app_window, cx| app_window.run(command, window, cx));
        Some(())
    });
    if let Err(error) = result {
        tracing::error!("failed to run a command: {error:#}");
    }
}
