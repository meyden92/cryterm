use gpui_kit::{AnyView, App, AppContext, Entity, Window, assets::IconName};

use crate::{Host, Hosts, Sessions, hosts_area::HostsArea};

/// What the view of an Area works with.
#[derive(Clone)]
pub struct AreaContext {
    pub hosts: Entity<Hosts>,
    pub sessions: Entity<Sessions>,
}

impl AreaContext {
    /// Connects to the Host, or shows its tab, and notes when that was.
    pub fn connect(&self, host: &Host, window: &mut Window, cx: &mut App) {
        self.hosts
            .update(cx, |hosts, cx| hosts.mark_used(host.id, cx));
        self.sessions
            .update(cx, |sessions, cx| sessions.connect(host, window, cx));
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
        view: Some(|context, _, cx| cx.new(|_| HostsArea::new(context)).into()),
        at_bottom: false,
    },
    Area {
        name: "Keys",
        icon: IconName::KeyRound,
        purpose: "Here you will manage the SSH keys that log you in to your hosts.",
        view: None,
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
        name: "Settings",
        icon: IconName::Settings,
        purpose: "Here you will adapt CryTerm to the way you work.",
        view: None,
        at_bottom: true,
    },
];
