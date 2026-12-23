use gpui_kit::{AnyView, App, AppContext, Entity, Window, assets::IconName};

use crate::{
    Hosts, Sessions, VaultState, hosts_area::HostsArea, keys_area::KeysArea,
    settings_area::SettingsArea, trash_area::TrashArea,
};

/// The Hosts, the Sessions and the Vault of the window, for the views of the Areas and for the
/// side panel.
#[derive(Clone)]
pub struct AreaContext {
    pub hosts: Entity<Hosts>,
    pub sessions: Entity<Sessions>,
    pub vault: Entity<VaultState>,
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
        purpose: "Here you will manage the SSH keys that log you in to your hosts.",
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
        view: None,
        at_bottom: false,
    },
    Area {
        name: "Forwarding",
        icon: IconName::ArrowLeftRight,
        purpose: "Here you will forward ports to reach services behind a host.",
        view: None,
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
