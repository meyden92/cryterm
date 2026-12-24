use gpui_kit::{AnyView, App, AppContext, Entity, Window, assets::IconName};

use crate::{
    HostFiles, Hosts, Identities, PortForwards, Sessions, Snippets, SyncState, VaultState,
    Workspaces, files_area::FilesArea, forwarding_area::ForwardingArea, hosts_area::HostsArea,
    keys_area::KeysArea, settings_area::SettingsArea, transfers::Transfers, trash_area::TrashArea,
    working_copies::WorkingCopies,
};

/// The Hosts, the Identities, the Port Forwards, the Snippets, the Workspaces, the Sessions,
/// the connections for files, the transfers, the Working Copies, the Vault and its sync, for
/// the views of the Areas of the window and for the side panel.
#[derive(Clone)]
pub struct AreaContext {
    pub hosts: Entity<Hosts>,
    pub identities: Entity<Identities>,
    pub port_forwards: Entity<PortForwards>,
    #[expect(dead_code, reason = "the Area for them is still to come")]
    pub snippets: Entity<Snippets>,
    pub workspaces: Entity<Workspaces>,
    pub sessions: Entity<Sessions>,
    pub files: Entity<HostFiles>,
    pub(crate) transfers: Entity<Transfers>,
    pub(crate) working_copies: Entity<WorkingCopies>,
    pub vault: Entity<VaultState>,
    pub sync: Entity<SyncState>,
}

impl AreaContext {
    /// Tells the user what would be lost with the window or with the contents of
    /// the Vault.
    pub(crate) fn unsaved_input(&self, cx: &App) -> Vec<&'static str> {
        let hosts = self.hosts.read(cx).area();
        let hosts = hosts.and_then(|area| area.read(cx).unsaved_input(cx));
        let identities = self.identities.read(cx).area();
        let identities = identities.and_then(|area| area.read(cx).unsaved_input(cx));
        let forwards = self.port_forwards.read(cx).area();
        let forwards = forwards.and_then(|area| area.read(cx).unsaved_input(cx));
        hosts
            .into_iter()
            .chain(identities)
            .chain(forwards)
            .collect()
    }
}

/// A part of the app that the navigation leads to.
pub struct Area {
    pub name: &'static str,
    /// It has to be in [`cryterm_ui::Assets`].
    pub icon: IconName,
    /// What it is for, shown as long as it has no view.
    pub purpose: &'static str,
    /// Creates its view, once for every window. Without one it is upcoming.
    pub view: Option<fn(AreaContext, &mut Window, &mut App) -> AnyView>,
    /// Whether it stands at the bottom of the navigation, apart from the others.
    pub at_bottom: bool,
}

/// All Areas in the order of the navigation. The first one is shown at start.
pub const AREAS: &[Area] = &[
    Area {
        name: "Hosts",
        icon: IconName::Server,
        purpose: "Here you will find all your hosts and connect to them.",
        view: Some(|context, window, cx| cx.new(|cx| HostsArea::new(context, window, cx)).into()),
        at_bottom: false,
    },
    Area {
        name: "Keys",
        icon: IconName::KeyRound,
        purpose: "Here you will manage the SSH keys and identities that log you in to your hosts.",
        view: Some(|context, window, cx| cx.new(|cx| KeysArea::new(context, window, cx)).into()),
        at_bottom: false,
    },
    Area {
        name: "Snippets",
        icon: IconName::CodeXml,
        purpose: "Here you will keep the commands you use often and run them in a session.",
        view: None,
        at_bottom: false,
    },
    Area {
        name: "Files",
        icon: IconName::Folder,
        purpose: "Here you will browse the files of a host and copy them in both directions.",
        view: Some(|context, window, cx| cx.new(|cx| FilesArea::new(context, window, cx)).into()),
        at_bottom: false,
    },
    Area {
        name: "Forwarding",
        icon: IconName::ArrowLeftRight,
        purpose: "Here you will forward ports to reach services behind a host.",
        view: Some(|context, _, cx| cx.new(|cx| ForwardingArea::new(context, cx)).into()),
        at_bottom: false,
    },
    Area {
        name: "Trash",
        icon: IconName::Trash,
        purpose: "Here you will restore what you have deleted.",
        view: Some(|context, _, cx| cx.new(|_| TrashArea::new(context)).into()),
        at_bottom: true,
    },
    Area {
        name: "Settings",
        icon: IconName::Settings,
        purpose: "Here you will adapt CryTerm to the way you work.",
        view: Some(|context, window, cx| {
            cx.new(|cx| SettingsArea::new(&context, window, cx)).into()
        }),
        at_bottom: true,
    },
];
