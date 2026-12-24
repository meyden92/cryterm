use cryterm_vault::{
    Host, HostId, IdentityId, KeyId, PortForwardId, Shortcuts, Side, SnippetId, WorkspaceId,
};
use gpui_kit::{
    Action, App, AppContext, EntityId, Keystroke, Menu, MenuItem, OperatingSystem,
    assets::IconName, base::Root,
};

use crate::{
    AppWindow, PaneTarget, QuickTarget, TerminalPane, risk_bar,
    shortcuts::{self, ActiveShortcuts},
};

/// What the user can do from everywhere in the app.
#[derive(Clone, PartialEq)]
pub enum Command {
    OpenCommandPalette,
    /// Opens the Command Palette with nothing but what a new terminal can be for.
    NewSession,
    /// Opens a Local Shell in a new tab.
    NewLocalShell,
    /// Opens another Session with the Host that the window is about.
    OpenAnotherSession,
    /// Opens the form for a new Host.
    NewHost,
    /// Shows what can be taken over from an SSH config.
    ImportHosts,
    /// Gives the keyboard to the question whether the Host may use a key.
    AnswerKeyRequest,
    /// Lets the user choose what comes on the right of the active terminal.
    SplitRight,
    SplitBelow,
    /// Opens this on that side of the active terminal.
    Split(Side, PaneTarget),
    /// Gives the active terminal a tab of its own.
    MoveToNewTab,
    /// Activates the terminal on this side of the active one.
    GoToTerminal(Side),
    /// Shows the active terminal large and the others as a list, or all of them again.
    ToggleFocusMode,
    /// Sends what the user enters in one terminal of the tab to all of them, or only there
    /// again.
    ToggleBroadcast,
    /// Keeps the terminals of the shown tab in the Vault as a Workspace.
    SaveWorkspace,
    /// Shows the tab of this Workspace, or opens one with everything in it.
    OpenWorkspace(WorkspaceId),
    /// Closes the active terminal, and with the last one its tab.
    CloseTerminal,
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
    /// Inserts it into the active terminal, or shows it if there is none that takes
    /// input.
    InsertSnippet(SnippetId),
    /// Opens the form for a new Snippet.
    NewSnippet,
    /// Connects to the Host that the user has saved for it, or else as in
    /// [`Self::ConnectWith`], but asks for the key if there are several.
    QuickConnect(QuickTarget, Option<Side>),
    /// Connects with this key, or without one, and saves no Host. With a side, the
    /// terminal comes there beside the active one, or else into a new tab.
    ConnectWith(QuickTarget, Option<KeyId>, Option<Side>),
    /// Shows the files of this Host in the Area "Files", or else the Host if nobody can log
    /// in to it.
    BrowseFiles(HostId),
    /// Shows this terminal and its tab.
    ShowTerminal(EntityId),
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
        cx.global::<ActiveShortcuts>().keys(entry.id).cloned()
    }
}

/// Runs a command in the main window, whatever has the keyboard.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = cryterm, no_json)]
pub struct Run(pub Command);

/// A command that is always the same, unlike those for one Host or Session.
pub struct CommandEntry {
    /// Belongs to the format of the Vault, which keeps the user's shortcut under it. So
    /// it never changes.
    pub id: &'static str,
    pub command: Command,
    pub title: &'static str,
    /// It has to be in [`cryterm_ui::Assets`].
    pub icon: IconName,
    /// The usual one, which the user can change.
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
    pub fn keys(&self, os: OperatingSystem) -> &'static str {
        match os {
            OperatingSystem::Mac => self.mac,
            _ => self.other,
        }
    }
}

/// All commands with a fixed place in the app. [`AppWindow`] runs them.
pub const COMMANDS: &[CommandEntry] = &[
    CommandEntry {
        id: "open-command-palette",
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
        id: "new-session",
        command: Command::NewSession,
        title: "New session",
        icon: IconName::Plus,
        shortcut: None,
        is_offered: |_, _| true,
    },
    CommandEntry {
        id: "new-local-shell",
        command: Command::NewLocalShell,
        title: "New local shell",
        icon: IconName::SquareTerminal,
        shortcut: Some(Shortcut {
            mac: "cmd-t",
            other: "ctrl-shift-t",
        }),
        is_offered: |_, _| true,
    },
    CommandEntry {
        id: "open-another-session",
        command: Command::OpenAnotherSession,
        title: "Open another session",
        icon: IconName::Copy,
        shortcut: None,
        is_offered: |window, cx| window.host_with_session(cx).is_some(),
    },
    CommandEntry {
        id: "new-host",
        command: Command::NewHost,
        title: "New host",
        icon: IconName::Server,
        shortcut: None,
        is_offered: |_, _| true,
    },
    CommandEntry {
        id: "import-hosts",
        command: Command::ImportHosts,
        title: "Import hosts",
        icon: IconName::Import,
        shortcut: None,
        is_offered: |_, _| true,
    },
    CommandEntry {
        id: "new-snippet",
        command: Command::NewSnippet,
        title: "New snippet",
        icon: IconName::CodeXml,
        shortcut: None,
        is_offered: |_, _| true,
    },
    CommandEntry {
        id: "new-port-forward",
        command: Command::NewPortForward,
        title: "New port forward",
        icon: IconName::ArrowLeftRight,
        shortcut: None,
        is_offered: |_, _| true,
    },
    CommandEntry {
        id: "answer-key-request",
        command: Command::AnswerKeyRequest,
        title: "Answer key request",
        icon: IconName::KeyRound,
        shortcut: None,
        is_offered: |window, cx| {
            let terminal = window.sessions().read(cx).active_terminal(cx);
            let session = terminal.and_then(TerminalPane::session);
            session.is_some_and(|pane| pane.read(cx).wants_key(cx))
        },
    },
    CommandEntry {
        id: "split-right",
        command: Command::SplitRight,
        title: "Split right",
        icon: IconName::Columns2,
        shortcut: Some(Shortcut {
            mac: "cmd-d",
            other: "ctrl-shift-d",
        }),
        is_offered: |window, cx| can_split(window, Side::Right, cx),
    },
    CommandEntry {
        id: "split-below",
        command: Command::SplitBelow,
        title: "Split below",
        icon: IconName::Rows2,
        shortcut: Some(Shortcut {
            mac: "cmd-shift-d",
            other: "ctrl-shift-e",
        }),
        is_offered: |window, cx| can_split(window, Side::Below, cx),
    },
    CommandEntry {
        id: "terminal-left",
        command: Command::GoToTerminal(Side::Left),
        title: "Go to terminal left",
        icon: IconName::ArrowLeft,
        shortcut: Some(Shortcut {
            mac: "cmd-alt-left",
            other: "ctrl-shift-left",
        }),
        is_offered: |window, cx| has_neighbour(window, Side::Left, cx),
    },
    CommandEntry {
        id: "terminal-right",
        command: Command::GoToTerminal(Side::Right),
        title: "Go to terminal right",
        icon: IconName::ArrowRight,
        shortcut: Some(Shortcut {
            mac: "cmd-alt-right",
            other: "ctrl-shift-right",
        }),
        is_offered: |window, cx| has_neighbour(window, Side::Right, cx),
    },
    CommandEntry {
        id: "terminal-above",
        command: Command::GoToTerminal(Side::Above),
        title: "Go to terminal above",
        icon: IconName::ArrowUp,
        shortcut: Some(Shortcut {
            mac: "cmd-alt-up",
            other: "ctrl-shift-up",
        }),
        is_offered: |window, cx| has_neighbour(window, Side::Above, cx),
    },
    CommandEntry {
        id: "terminal-below",
        command: Command::GoToTerminal(Side::Below),
        title: "Go to terminal below",
        icon: IconName::ArrowDown,
        shortcut: Some(Shortcut {
            mac: "cmd-alt-down",
            other: "ctrl-shift-down",
        }),
        is_offered: |window, cx| has_neighbour(window, Side::Below, cx),
    },
    CommandEntry {
        id: "toggle-focus-mode",
        command: Command::ToggleFocusMode,
        title: "Toggle focus mode",
        icon: IconName::LayoutPanelLeft,
        shortcut: Some(Shortcut {
            mac: "cmd-shift-m",
            other: "ctrl-shift-m",
        }),
        is_offered: |window, cx| {
            let tab = window.sessions().read(cx).active();
            tab.is_some_and(|tab| tab.read(cx).has_several())
        },
    },
    CommandEntry {
        id: "toggle-broadcast",
        command: Command::ToggleBroadcast,
        title: "Toggle broadcast",
        icon: IconName::Radio,
        shortcut: Some(Shortcut {
            mac: "cmd-shift-i",
            other: "ctrl-shift-i",
        }),
        is_offered: |window, cx| {
            let tab = window.sessions().read(cx).active();
            tab.is_some_and(|tab| tab.read(cx).can_broadcast(cx))
        },
    },
    CommandEntry {
        id: "save-workspace",
        command: Command::SaveWorkspace,
        title: "Save workspace",
        icon: IconName::Save,
        shortcut: Some(Shortcut {
            mac: "cmd-s",
            other: "ctrl-shift-s",
        }),
        is_offered: |window, cx| {
            let tab = window.sessions().read(cx).active();
            tab.is_some_and(|tab| tab.read(cx).can_be_saved(cx))
        },
    },
    CommandEntry {
        id: "close-terminal",
        command: Command::CloseTerminal,
        title: "Close terminal",
        icon: IconName::Close,
        shortcut: Some(Shortcut {
            mac: "cmd-w",
            other: "ctrl-shift-w",
        }),
        is_offered: |window, cx| window.sessions().read(cx).active().is_some(),
    },
    CommandEntry {
        id: "close-tab",
        command: Command::CloseTab,
        title: "Close tab",
        icon: IconName::Close,
        shortcut: None,
        is_offered: |window, cx| window.sessions().read(cx).active().is_some(),
    },
    CommandEntry {
        id: "toggle-side-panel",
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
        id: "lock",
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
        id: "quit",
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

fn can_split(window: &AppWindow, side: Side, cx: &App) -> bool {
    let tab = window.sessions().read(cx).active();
    tab.is_some_and(|tab| tab.read(cx).can_split(side))
}

fn has_neighbour(window: &AppWindow, side: Side, cx: &App) -> bool {
    let tab = window.sessions().read(cx).active();
    tab.is_some_and(|tab| tab.read(cx).neighbour(side, cx).is_some())
}

/// Binds the shortcuts, fills the menu and handles [`Run`]. Dialogs lie beside
/// the content of the window, so a handler there would miss the commands given in
/// one.
pub(crate) fn init(cx: &mut App) {
    shortcuts::apply(Shortcuts::default(), cx);
    risk_bar::init(cx);
    cx.on_action(|Run(command), cx| {
        let command = command.clone();
        // The window is not free before the action has been dispatched.
        cx.defer(move |cx| run(command, cx));
    });
}

pub(crate) fn menus() -> [Menu; 2] {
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
