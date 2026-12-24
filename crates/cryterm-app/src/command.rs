use cryterm_vault::{Host, HostId, IdentityId, KeyId, PortForwardId};
use gpui_kit::{
    Action, App, AppContext, EntityId, KeyBinding, Keystroke, Menu, MenuItem, OperatingSystem,
    assets::IconName, base::Root,
};

use crate::{AppWindow, QuickTarget};

/// What the user can do from everywhere in the app.
#[derive(Clone, PartialEq)]
pub enum Command {
    OpenCommandPalette,
    /// Opens the Command Palette with nothing but the Hosts.
    NewSession,
    /// Opens another Session with the Host that the window is about.
    OpenAnotherSession,
    /// Opens the form for a new Host.
    NewHost,
    /// Shows what can be taken over from an SSH config.
    ImportHosts,
    /// Gives the keyboard to the question whether the Host may use a key.
    AnswerKeyRequest,
    /// Closes the shown tab, unless it is the Vault.
    CloseTab,
    ToggleSidePanel,
    /// Shows the Area with this index in [`AREAS`](crate::AREAS).
    ShowArea(usize),
    /// Shows the SSH keys in the Area "Keys".
    ShowKeys,
    /// Shows the Identity there.
    ShowIdentity(IdentityId),
    /// Opens the form for a new Identity there.
    NewIdentity,
    /// Opens the form for a new Port Forward.
    NewPortForward,
    /// Shows the confirmed host keys of this address there.
    ShowHostKeys {
        address: String,
        port: u16,
        jump_host: Option<HostId>,
    },
    /// Shows the Host instead if nobody can log in to it.
    Connect(HostId),
    /// Connects to the Host that the user has saved for it, or else as in
    /// [`Self::ConnectWith`], but asks for the key if there are several.
    QuickConnect(QuickTarget),
    /// Connects with this key, or without one, and saves no Host.
    ConnectWith(QuickTarget, Option<KeyId>),
    ShowSession(EntityId),
    /// Starts or stops the Port Forward. Shows it instead if it cannot start.
    TogglePortForward(PortForwardId),
    /// Closes the Vault and leaves nothing but the lock screen.
    Lock,
    /// Ends the app, but asks before that if a Session is connected, if a Port Forward
    /// is running or if something would be lost.
    Quit,
}

impl Command {
    /// Shows the confirmed keys of the Host.
    pub(crate) fn show_host_keys(host: &Host) -> Self {
        Self::ShowHostKeys {
            address: host.address.clone(),
            port: host.port,
            jump_host: host.jump_host,
        }
    }

    /// The keys that are bound to it on this system.
    pub(crate) fn keys(&self, cx: &App) -> Option<Keystroke> {
        let entry = COMMANDS.iter().find(|entry| entry.command == *self)?;
        let keys = Keystroke::parse(entry.shortcut.as_ref()?.keys(cx));
        Some(keys.expect("the shortcut has been bound"))
    }
}

/// Runs a command in the main window, whatever has the keyboard.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = cryterm, no_json)]
pub struct Run(pub Command);

/// A command that is always the same, unlike those for one Host or Session.
pub struct CommandEntry {
    pub command: Command,
    pub title: &'static str,
    /// It has to be in [`cryterm_ui::Assets`].
    pub icon: IconName,
    pub shortcut: Option<Shortcut>,
    /// Whether the Command Palette offers it, because it would do something when
    /// chosen there now.
    pub is_offered: fn(&AppWindow, &App) -> bool,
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
        is_offered: |_, _| false,
    },
    CommandEntry {
        command: Command::NewSession,
        title: "New session",
        icon: IconName::Plus,
        shortcut: None,
        is_offered: |_, _| true,
    },
    CommandEntry {
        command: Command::OpenAnotherSession,
        title: "Open another session",
        icon: IconName::Copy,
        shortcut: None,
        is_offered: |window, cx| window.host_with_session(cx).is_some(),
    },
    CommandEntry {
        command: Command::NewHost,
        title: "New host",
        icon: IconName::Server,
        shortcut: None,
        is_offered: |_, _| true,
    },
    CommandEntry {
        command: Command::ImportHosts,
        title: "Import hosts",
        icon: IconName::Import,
        shortcut: None,
        is_offered: |_, _| true,
    },
    CommandEntry {
        command: Command::NewPortForward,
        title: "New port forward",
        icon: IconName::ArrowLeftRight,
        shortcut: None,
        is_offered: |_, _| true,
    },
    CommandEntry {
        command: Command::AnswerKeyRequest,
        title: "Answer key request",
        icon: IconName::KeyRound,
        shortcut: None,
        is_offered: |window, cx| {
            let sessions = window.sessions().read(cx);
            sessions
                .active()
                .is_some_and(|tab| tab.read(cx).wants_key(cx))
        },
    },
    CommandEntry {
        command: Command::CloseTab,
        title: "Close tab",
        icon: IconName::Close,
        shortcut: Some(Shortcut {
            mac: "cmd-w",
            other: "ctrl-shift-w",
        }),
        is_offered: |window, cx| window.sessions().read(cx).active().is_some(),
    },
    CommandEntry {
        command: Command::ToggleSidePanel,
        title: "Toggle side panel",
        icon: IconName::PanelRight,
        shortcut: Some(Shortcut {
            mac: "cmd-b",
            other: "ctrl-shift-b",
        }),
        is_offered: |window, cx| window.side_panel(cx).is_some(),
    },
    CommandEntry {
        command: Command::Lock,
        title: "Lock vault",
        icon: IconName::Lock,
        shortcut: Some(Shortcut {
            mac: "cmd-l",
            other: "ctrl-shift-l",
        }),
        is_offered: |_, _| true,
    },
    CommandEntry {
        command: Command::Quit,
        title: "Quit CryTerm",
        icon: IconName::Power,
        shortcut: Some(Shortcut {
            mac: "cmd-q",
            other: "ctrl-shift-q",
        }),
        is_offered: |_, _| true,
    },
];

/// Binds the shortcuts, fills the menu and handles [`Run`]. Dialogs lie beside
/// the content of the window, so a handler there would miss the commands given in
/// one.
pub(crate) fn init(cx: &mut App) {
    let bindings = COMMANDS.iter().filter_map(|entry| {
        let keys = entry.shortcut.as_ref()?.keys(cx);
        Some(KeyBinding::new(keys, Run(entry.command.clone()), None))
    });
    let bindings: Vec<_> = bindings.collect();
    cx.bind_keys(bindings);
    // Shows the keys that are bound by now. Only macOS has this menu.
    cx.set_menus(menus());
    cx.on_action(|Run(command), cx| {
        let command = command.clone();
        // The window is not free before the action has been dispatched.
        cx.defer(move |cx| run(command, cx));
    });
}

fn menus() -> [Menu; 2] {
    let items = |quits: bool| {
        let entries = COMMANDS.iter();
        let entries = entries.filter(move |entry| (entry.command == Command::Quit) == quits);
        entries.map(|entry| MenuItem::action(entry.title, Run(entry.command.clone())))
    };
    [
        Menu::new("CryTerm").items(items(true)),
        Menu::new("Commands").items(items(false)),
    ]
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
