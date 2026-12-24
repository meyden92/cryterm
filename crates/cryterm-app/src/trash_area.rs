use std::{cmp::Reverse, rc::Rc, time::SystemTime};

use cryterm_ui::{
    DetailList, EmptyState, ListColumn, ListHeader, ListRow, SectionHeading, TruncatedText, tokens,
};
use cryterm_vault::{
    Contents, DAYS_IN_TRASH, EntryId, HostId, HostLogin, IdentityId, Login, SavedTerminal,
    Workspace, days_left_in_trash,
};
use gpui_kit::{
    AnyElement, App, Context, Entity, IntoElement, KeyDownEvent, Render, Role, SharedString,
    Window,
    assets::IconName,
    component::{
        Disableable,
        button::{Button, ButtonVariants},
        scroll::ScrollableElement,
    },
    div,
    prelude::*,
};

use crate::{
    AreaContext, VaultState,
    hosts::name_in_use,
    question::{Alternative, Question, answer, ask, ask_with_alternative},
    route::{cannot_start, cut_off, dependents, name_list, port_forwards_through, sentences},
    row_selection::RowSelection,
};

const LIST_COLUMNS: [ListColumn; 3] = [
    ListColumn {
        title: "Name",
        share: 5.,
    },
    ListColumn {
        title: "Kind",
        share: 2.,
    },
    ListColumn {
        title: "Days left",
        share: 2.,
    },
];

/// The Area that shows what is in the Trash.
pub struct TrashArea {
    context: AreaContext,
    rows: RowSelection<EntryId>,
}

/// Something in the Trash.
struct Entry {
    id: EntryId,
    name: String,
    deleted_at: SystemTime,
}

fn kind(id: EntryId) -> &'static str {
    match id {
        EntryId::Host(_) => "Host",
        EntryId::Identity(_) => "Identity",
        EntryId::Key(_) => "SSH key",
        EntryId::Workspace(_) => "Workspace",
        EntryId::PortForward(_) => "Port forward",
        EntryId::Snippet(_) => "Snippet",
    }
}

fn restore_entry(id: EntryId, contents: &mut Contents) {
    match id {
        EntryId::Host(id) => contents.restore_host(id),
        EntryId::Identity(id) => contents.restore_identity(id),
        EntryId::Key(id) => contents.restore_key(id),
        EntryId::Workspace(id) => contents.restore_workspace(id),
        EntryId::PortForward(id) => contents.restore_port_forward(id),
        EntryId::Snippet(id) => contents.restore_snippet(id),
    }
}

/// Deletes for good what is still in the Trash. Something may have been restored
/// since the user was asked.
fn purge(ids: &[EntryId], contents: &mut Contents) {
    for entry in entries(contents) {
        if ids.contains(&entry.id) {
            match entry.id {
                EntryId::Host(id) => contents.purge_host(id),
                EntryId::Identity(id) => contents.purge_identity(id),
                EntryId::Key(id) => contents.purge_key(id),
                EntryId::Workspace(id) => contents.purge_workspace(id),
                EntryId::PortForward(id) => contents.purge_port_forward(id),
                EntryId::Snippet(id) => contents.purge_snippet(id),
            }
        }
    }
}

/// What the entry needs and is in the Trash as well: its Hosts, its Identity and its
/// keys, and what those need.
fn used_from_trash(id: EntryId, contents: &Contents) -> Vec<Entry> {
    let key = |login: &Login| login.key.map(EntryId::Key);
    let identity = |id: IdentityId| {
        let mut identities = contents.identities.iter();
        let identity = identities.find(|identity| identity.id == id);
        let key = identity.and_then(|identity| key(&identity.login));
        [EntryId::Identity(id)].into_iter().chain(key).collect()
    };
    let host = |id: HostId| {
        let host = contents.hosts.iter().find(|host| host.id == id);
        host.map_or_else(Vec::new, |host| {
            let mut used: Vec<_> = match &host.login {
                HostLogin::Own(login) => key(login).into_iter().collect(),
                HostLogin::Identity(id) => identity(*id),
            };
            used.extend(host.forwarded_keys.iter().copied().map(EntryId::Key));
            used
        })
    };
    let with_host = |id| [EntryId::Host(id)].into_iter().chain(host(id));
    let used: Vec<_> = match id {
        EntryId::Key(_) | EntryId::Snippet(_) => Vec::new(),
        EntryId::Identity(id) => identity(id),
        EntryId::Host(id) => host(id),
        EntryId::Workspace(id) => {
            let workspaces = contents.workspaces.iter();
            let workspace = workspaces.filter(|workspace| workspace.id == id);
            workspace.flat_map(hosts_in).flat_map(with_host).collect()
        }
        EntryId::PortForward(id) => {
            let forwards = contents.port_forwards.iter();
            let forward = forwards.filter(|forward| forward.id == id);
            forward
                .flat_map(|forward| with_host(forward.host))
                .collect()
        }
    };
    let mut entries = entries(contents);
    entries.retain(|entry| entry.id != id && used.contains(&entry.id));
    entries
}

/// The Hosts of a Workspace, one of them as often as it has a terminal.
fn hosts_in(workspace: &Workspace) -> impl Iterator<Item = HostId> {
    let terminals = workspace.layout.terminals();
    terminals.filter_map(|terminal| match terminal {
        SavedTerminal::Host(id) => Some(*id),
        SavedTerminal::LocalShell => None,
    })
}

/// Tells which Workspaces lose terminals, or are gone as well, when these entries are
/// deleted for good. `None` if there are none.
fn lost_in_workspaces(ids: &[EntryId], contents: &Contents) -> Option<String> {
    let hosts = contents.hosts.iter();
    let hosts: Vec<_> = hosts
        .filter(|it| ids.contains(&EntryId::Host(it.id)))
        .collect();
    let is_lost = |id: HostId| hosts.iter().any(|host| host.id == id);
    let workspaces = contents.workspaces.iter();
    let concerned = workspaces.filter(|workspace| {
        !ids.contains(&EntryId::Workspace(workspace.id)) && hosts_in(workspace).any(is_lost)
    });
    let (gone, smaller): (Vec<_>, Vec<_>) = concerned.partition(|workspace| {
        workspace.layout.terminals().all(|terminal| match terminal {
            SavedTerminal::Host(id) => is_lost(*id),
            SavedTerminal::LocalShell => false,
        })
    });
    let in_words = |workspaces: &[&Workspace]| {
        let names = workspaces.iter();
        let names: Vec<_> = names
            .map(|it| name_in_use(&it.name, it.deleted_at))
            .collect();
        let names: Vec<_> = names.iter().map(String::as_str).collect();
        let list = name_list(&names)?;
        Some(match workspaces.len() {
            1 => (format!("The workspace {list}"), true),
            _ => (format!("The workspaces {list}"), false),
        })
    };
    let lost = match hosts.as_slice() {
        [host] => host.name.as_str(),
        _ => "hosts in the trash",
    };
    let smaller = in_words(&smaller).map(|(workspaces, is_one)| {
        let lose = if is_one { "loses" } else { "lose" };
        format!("{workspaces} {lose} {lost}.")
    });
    let (these, with) = match hosts.as_slice() {
        [_] => ("this host", "it"),
        _ => ("these hosts", "them"),
    };
    let gone = in_words(&gone).map(|(workspaces, is_one)| match is_one {
        true => format!("{workspaces} only contains {these} and is deleted with {with}."),
        false => format!("{workspaces} only contain {these} and are deleted with {with}."),
    });
    let sentences: Vec<_> = smaller.into_iter().chain(gone).collect();
    (!sentences.is_empty()).then(|| sentences.join(" "))
}

/// Everything in the Trash, the newest first.
fn entries(contents: &Contents) -> Vec<Entry> {
    let entry = |id, name: &str, deleted_at: Option<SystemTime>| {
        Some(Entry {
            id,
            name: name.to_owned(),
            deleted_at: deleted_at?,
        })
    };
    let hosts = contents.hosts.iter();
    let hosts = hosts.filter_map(|host| entry(EntryId::Host(host.id), &host.name, host.deleted_at));
    let identities = contents.identities.iter();
    let identities = identities.filter_map(|identity| {
        let id = EntryId::Identity(identity.id);
        entry(id, &identity.name, identity.deleted_at)
    });
    let keys = contents.keys.iter();
    let keys = keys.filter_map(|key| entry(EntryId::Key(key.id), &key.name, key.deleted_at));
    let workspaces = contents.workspaces.iter();
    let workspaces = workspaces.filter_map(|workspace| {
        let id = EntryId::Workspace(workspace.id);
        entry(id, &workspace.name, workspace.deleted_at)
    });
    let port_forwards = contents.port_forwards.iter();
    let port_forwards = port_forwards.filter_map(|port_forward| {
        let id = EntryId::PortForward(port_forward.id);
        entry(id, &port_forward.name, port_forward.deleted_at)
    });
    let snippets = contents.snippets.iter();
    let snippets = snippets.filter_map(|snippet| {
        let id = EntryId::Snippet(snippet.id);
        entry(id, &snippet.name, snippet.deleted_at)
    });
    let mut entries: Vec<_> = hosts
        .chain(identities)
        .chain(keys)
        .chain(workspaces)
        .chain(port_forwards)
        .chain(snippets)
        .collect();
    entries.sort_by_key(|entry| Reverse(entry.deleted_at));
    entries
}

/// Changes the Vault. The window tells if that fails.
fn change(
    vault: &Entity<VaultState>,
    change: impl FnOnce(&mut Contents) + Send + 'static,
    cx: &mut App,
) {
    vault.update(cx, |vault, cx| vault.change(change, cx).detach());
}

impl TrashArea {
    pub fn new(context: AreaContext) -> Self {
        Self {
            context,
            rows: RowSelection::default(),
        }
    }

    fn entries(&self, cx: &App) -> Vec<Entry> {
        let contents = self.context.vault.read(cx).contents();
        contents.map(entries).unwrap_or_default()
    }

    /// `None` as well if the selected entry is not in the Trash any more.
    fn selected(&self, cx: &App) -> Option<Entry> {
        let selected = self.rows.selected?;
        let mut entries = self.entries(cx).into_iter();
        entries.find(|entry| entry.id == selected)
    }

    fn move_selection(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ids: Vec<_> = self.entries(cx).iter().map(|entry| entry.id).collect();
        if self.rows.follow_key(event, &ids, window, cx) {
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// Restores the selected entry. If something that it uses is in the Trash as
    /// well, the user decides whether that comes back too.
    fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let vault = &self.context.vault;
        let (Some(entry), Some(contents)) = (self.selected(cx), vault.read(cx).contents()) else {
            return;
        };
        let restore = |ids: Vec<EntryId>| {
            let vault = vault.clone();
            move |_: &mut Window, cx: &mut App| {
                let ids = ids.clone();
                change(
                    &vault,
                    move |contents| ids.iter().for_each(|id| restore_entry(*id, contents)),
                    cx,
                );
            }
        };
        let used = used_from_trash(entry.id, contents);
        let restore_only_this = restore(vec![entry.id]);
        if used.is_empty() {
            return restore_only_this(window, cx);
        }
        let details = used
            .iter()
            .fold(DetailList::new("used-from-trash"), |list, used| {
                list.row(kind(used.id), used.name.clone())
            });
        let question = Question {
            title: format!("Restore “{}”?", entry.name).into(),
            description: "What it uses is in the trash as well:".into(),
            is_production: false,
            details: Some(details),
            yes: || answer("Restore all"),
        };
        let only_this = Alternative {
            button: || Button::new("restore-only-this").label("Restore only this"),
            on_click: Rc::new(restore_only_this),
        };
        let all = [entry.id]
            .into_iter()
            .chain(used.iter().map(|used| used.id));
        let restore_all = restore(all.collect());
        let sessions = self.context.sessions.clone();
        ask_with_alternative(question, Some(only_this), restore_all, sessions, window, cx);
    }

    fn ask_to_purge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(entry) = self.selected(cx) {
            let title = format!("Delete “{}” for good?", entry.name);
            self.ask_to_purge_all(title, vec![entry.id], window, cx);
        }
    }

    fn ask_to_empty(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<_> = self.entries(cx).iter().map(|entry| entry.id).collect();
        let title = match ids.len() {
            1 => "Delete the only entry for good?".to_owned(),
            count => format!("Delete all {count} entries for good?"),
        };
        self.ask_to_purge_all(title, ids, window, cx);
    }

    fn ask_to_purge_all(
        &self,
        title: String,
        ids: Vec<EntryId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut description = "There is no way back, except from a backup.".to_owned();
        let contents = self.context.vault.read(cx).contents();
        let lost = contents.and_then(|contents| lost_in_workspaces(&ids, contents));
        for consequence in self.cut_off(&ids, cx).into_iter().chain(lost) {
            description = format!("{description} {consequence}");
        }
        let question = Question {
            title: title.into(),
            description: description.into(),
            is_production: false,
            details: None,
            yes: || {
                let button = Button::new("confirm-delete-for-good");
                button.danger().label("Delete for good")
            },
        };
        let vault = self.context.vault.clone();
        let purge = move |_: &mut Window, cx: &mut App| {
            let ids = ids.clone();
            change(&vault, move |contents| purge(&ids, contents), cx);
        };
        ask(question, purge, self.context.sessions.clone(), window, cx);
    }

    /// Tells what does not work without the Hosts among the entries.
    fn cut_off(&self, ids: &[EntryId], cx: &App) -> Option<String> {
        let contents = self.context.vault.read(cx).contents()?;
        let mut cut_off_hosts = Vec::new();
        let mut jump_hosts = Vec::new();
        let mut forwards = Vec::new();
        let mut hosts_of_forwards = Vec::new();
        for entry in self.entries(cx) {
            if let EntryId::Host(id) = entry.id
                && ids.contains(&entry.id)
            {
                let behind = dependents(contents, id);
                if !behind.is_empty() {
                    jump_hosts.push(entry.name.clone());
                    cut_off_hosts.extend(behind);
                }
                let through = port_forwards_through(contents, id);
                if !through.is_empty() {
                    hosts_of_forwards.push(entry.name);
                    forwards.extend(through);
                }
            }
        }
        let one_or_several = |names: Vec<String>| match <[_; 1]>::try_from(names) {
            Ok([name]) => name,
            Err(_) => "hosts in the trash".to_owned(),
        };
        let jump_host = one_or_several(jump_hosts);
        let host = one_or_several(hosts_of_forwards);
        sentences([
            cut_off(&cut_off_hosts, &jump_host, "you choose another way"),
            cannot_start(&forwards, &host, "you choose another host"),
        ])
    }

    fn row(&mut self, entry: Entry, is_tab_stop: bool, cx: &Context<Self>) -> ListRow {
        let id = entry.id;
        let focus = self.rows.focus_handle(id, is_tab_stop, cx);
        let days_left = days_left_in_trash(entry.deleted_at, SystemTime::now());
        let element_id = SharedString::from(format!("{id:?}"));
        ListRow::new(element_id, entry.name.clone(), &focus, &LIST_COLUMNS)
            .selected(self.rows.selected == Some(id))
            .child(TruncatedText::new("name", entry.name))
            .child(TruncatedText::new("kind", kind(id)))
            .child(TruncatedText::new("days-left", days_left.to_string()))
            .on_click(cx.listener(move |area, _, _, cx| {
                area.rows.selected = Some(id);
                cx.notify();
            }))
    }

    fn list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let entries = self.entries(cx);
        let Some(first) = entries.first() else {
            let hint = format!("What you delete stays here for {DAYS_IN_TRASH} days.");
            return EmptyState::new("trash-is-empty", "The trash is empty", hint)
                .icon(IconName::Trash)
                .into_any_element();
        };
        // Tab stops once, and the arrow keys lead to the others.
        let tab_stop = self.selected(cx).map_or(first.id, |entry| entry.id);
        let rows: Vec<_> = entries
            .into_iter()
            .map(|entry| {
                let is_tab_stop = entry.id == tab_stop;
                self.row(entry, is_tab_stop, cx)
            })
            .collect();
        div()
            .id("trash")
            .role(Role::ListBox)
            .aria_label("Everything in the trash")
            .on_key_down(cx.listener(Self::move_selection))
            .flex()
            .flex_col()
            .child(ListHeader::new(&LIST_COLUMNS))
            .children(rows)
            .into_any_element()
    }
}

impl Render for TrashArea {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let has_selected = self.selected(cx).is_some();
        let is_empty = self.entries(cx).is_empty();
        let head = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .gap(tokens::SPACE_M)
            .px(tokens::SPACE_XL)
            .py(tokens::SPACE_M)
            .border_b_1()
            .border_color(tokens::BORDER)
            .child(SectionHeading::new("trash-heading", "Trash"))
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .gap(tokens::SPACE_S)
                    .child(
                        Button::new("restore")
                            .label("Restore")
                            .disabled(!has_selected)
                            .on_click(cx.listener(|area, _, window, cx| area.restore(window, cx))),
                    )
                    .child(
                        Button::new("delete-for-good")
                            .label("Delete for good")
                            .disabled(!has_selected)
                            .on_click(
                                cx.listener(|area, _, window, cx| area.ask_to_purge(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("empty-trash")
                            .label("Empty trash")
                            .disabled(is_empty)
                            .on_click(
                                cx.listener(|area, _, window, cx| area.ask_to_empty(window, cx)),
                            ),
                    ),
            );
        let content = div()
            .size_full()
            .p(tokens::SPACE_XL)
            .flex()
            .flex_col()
            .child(div().flex_grow(1.).flex_shrink_0().child(self.list(cx)))
            .overflow_y_scrollbar();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(head)
            .child(div().flex_1().min_h_0().child(content))
    }
}
