use std::{collections::HashMap, iter};

use cryterm_ui::{
    Card, ConflictMark, EmptyState, FilterField, FilterFieldEvent, ListColumn, ListHeader, ListRow,
    LiveDot, MonitorTile, ProductionMark, SectionHeading, TagRow, TruncatedText, tokens,
};
use cryterm_vault::{Contents, EntryId, Host, HostId, Workspace, WorkspaceId};
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight, IntoElement,
    KeyDownEvent, KeyboardButton, MouseButton, Pixels, Render, Role, SharedString, Subscription,
    TestSupportExt, Window,
    assets::IconName,
    component::{
        ElementExt, Selectable, Sizable,
        button::{Button, ButtonGroup, ButtonVariants},
        input::{Escape, IndentInline, MoveDown},
        menu::{DropdownMenu, PopupMenuItem},
        scroll::ScrollableElement,
    },
    div,
    prelude::*,
    px,
};

use crate::{
    AreaContext, Command, Hosts, Run, VaultEvent,
    deleted_notice::DeletedNotice,
    groups::by_group,
    host_form::{HostForm, HostFormEvent},
    host_import::{HostImport, ImportClosed},
    hosts::{add_tag, host_element_id, is_same_tag, tag_problem},
    last_used::last_used,
    monitor_tile::monitor_tile,
    question::{Question, answer, ask},
    renaming::Renaming,
    route::{cut_off, remedy_after_deletion},
    tag_chip::tag_chip,
    workspaces::{name_problem, workspace_element_id},
};

/// The cards share the width evenly, but none gets narrower than this.
const CARD_MIN_WIDTH: Pixels = px(180.);
/// The same for the tiles of the live Sessions.
const TILE_MIN_WIDTH: Pixels = px(240.);

/// In a narrow window, the filter gets a line of its own.
pub(crate) const FILTER_MIN_WIDTH: Pixels = px(200.);

/// Room for the number of Tags beside a long name.
const TAGS_MIN_WIDTH: Pixels = px(32.);

/// What the empty Vault says.
pub(crate) const NO_HOSTS: &str = "No hosts yet";
pub(crate) const NO_HOSTS_HINT: &str = "Add the first one to connect to it.";

/// What the user reads before the changes in the form are lost.
const UNSAVED_HOST: &str = "What you have typed about the host is not saved.";
/// The same for an import, which may be running.
const UNFINISHED_IMPORT: &str = "The import of hosts is not finished.";

const LIST_COLUMNS: [ListColumn; 5] = [
    ListColumn {
        title: "Name",
        share: 5.,
    },
    ListColumn {
        title: "Address",
        share: 5.,
    },
    ListColumn {
        title: "User",
        share: 3.,
    },
    ListColumn {
        title: "Key",
        share: 3.,
    },
    ListColumn {
        title: "Last used",
        share: 4.,
    },
];

const WORKSPACE_COLUMNS: [ListColumn; 2] = [
    ListColumn {
        title: "Name",
        share: 5.,
    },
    ListColumn {
        title: "Terminals",
        share: 15.,
    },
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum HostsView {
    Cards,
    List,
}

/// What the user can choose here.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Choice {
    Host(HostId),
    Workspace(WorkspaceId),
}

/// The Area that shows all Hosts, and the Workspaces with them.
pub struct HostsArea {
    context: AreaContext,
    view: HostsView,
    selected: Option<Choice>,
    /// What got the last first click of several in a row. That one may move
    /// something else there.
    clicked: Option<Choice>,
    focus: HashMap<Choice, FocusHandle>,
    columns: Columns,
    filter: Filter,
    /// Around all the Hosts, so that the keyboard can get to the first control there.
    results: FocusHandle,
    /// The Host that has just been saved, which the filter may hide.
    just_saved: Option<HostId>,
    /// What the side panel shows instead of the selected Host.
    form: Option<OpenForm>,
    /// What the Area shows instead of the Hosts. Never open together with a form.
    import: Option<(Entity<HostImport>, [Subscription; 2])>,
    deleted_notice: Entity<DeletedNotice>,
    _vault_events: Subscription,
}

struct Filter {
    field: Entity<FilterField>,
    _events: Subscription,
}

struct OpenForm {
    form: Entity<HostForm>,
    /// Where the user wants to go once the Host is saved.
    next: Option<Next>,
    _events: Subscription,
}

/// What comes after the form or the import that is open now.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Next {
    Select(Choice),
    NewHost,
    Import,
}

/// How many cards and how many tiles fit beside each other.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Columns {
    cards: usize,
    tiles: usize,
}

/// The Hosts that stand below the same heading.
struct Section {
    /// `None` for the Hosts without a Group.
    group: Option<String>,
    hosts: Vec<Host>,
}

impl HostsArea {
    pub fn new(context: AreaContext, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let area = cx.weak_entity();
        context.hosts.update(cx, |hosts, _| hosts.set_area(area));
        Self {
            _vault_events: cx.subscribe_in(&context.vault, window, |area, _, event, window, cx| {
                match event {
                    // After restoring, form and import are about Hosts as they were before.
                    VaultEvent::Locked | VaultEvent::Restored => {
                        area.form = None;
                        area.end_import(cx);
                        if *event == VaultEvent::Locked {
                            let filter = &area.filter.field;
                            filter.update(cx, |filter, cx| filter.clear(window, cx));
                            area.just_saved = None;
                        }
                        cx.notify();
                    }
                    _ => {}
                }
            }),
            deleted_notice: cx.new(|cx| DeletedNotice::new(context.vault.clone(), cx)),
            context,
            view: HostsView::Cards,
            selected: None,
            focus: HashMap::new(),
            // Correct for the size in which the window opens.
            columns: Columns { cards: 4, tiles: 3 },
            filter: Filter::new(window, cx),
            results: cx.focus_handle(),
            just_saved: None,
            clicked: None,
            form: None,
            import: None,
        }
    }

    /// `None` as well if the selected Host is in the Trash or gone.
    pub(crate) fn selected_host<'a>(&self, cx: &'a App) -> Option<&'a Host> {
        match self.selected? {
            Choice::Host(id) => self.context.hosts.read(cx).get(id, cx),
            Choice::Workspace(_) => None,
        }
    }

    /// `None` as well if the selected Workspace is in the Trash or gone.
    pub(crate) fn selected_workspace<'a>(&self, cx: &'a App) -> Option<&'a Workspace> {
        match self.selected? {
            Choice::Host(_) => None,
            Choice::Workspace(id) => self.context.workspaces.read(cx).get(id, cx),
        }
    }

    /// The form for a Host while it is open.
    pub(crate) fn form(&self) -> Option<&Entity<HostForm>> {
        self.form.as_ref().map(|open| &open.form)
    }

    /// Tells the user what would be lost with the window or with the contents of the
    /// Vault: the changes in the form, or an import that is changed or running.
    pub(crate) fn unsaved_input(&self, cx: &App) -> Option<&'static str> {
        if let Some((import, _)) = &self.import {
            let has_changes = import.read(cx).has_changes(cx);
            return has_changes.then_some(UNFINISHED_IMPORT);
        }
        let has_changes = self.form()?.read(cx).has_changes(cx);
        has_changes.then_some(UNSAVED_HOST)
    }

    /// Nothing of it is written any more, unless it is too late for that.
    pub(crate) fn end_import(&mut self, cx: &mut Context<Self>) {
        if let Some((import, _)) = self.import.take() {
            import.update(cx, |import, cx| import.stop(cx));
            cx.notify();
        }
    }

    /// Takes the hint about the deleted Host away.
    pub(crate) fn forget_deleted(&mut self, cx: &mut Context<Self>) {
        self.deleted_notice.update(cx, DeletedNotice::forget);
    }

    fn matching<'a>(&self, cx: &'a App) -> impl Iterator<Item = &'a Host> + use<'a> {
        let filter = self.filter.field.read(cx);
        let hosts = self.context.hosts.read(cx);
        hosts.matching(&filter.text(cx), filter.chips(), cx)
    }

    /// The Hosts that match the filter, in the order in which they are shown.
    fn sections(&self, cx: &App) -> Vec<Section> {
        let groups = by_group(self.matching(cx), |host| host.group.as_deref());
        let sections = groups.into_iter().map(|(group, hosts)| Section {
            group: group.map(str::to_owned),
            hosts: hosts.into_iter().cloned().collect(),
        });
        sections.collect()
    }

    /// Shows the Host in the side panel, unless there is a form with changes that
    /// the user wants to keep.
    pub(crate) fn select(&mut self, id: HostId, window: &mut Window, cx: &mut Context<Self>) {
        self.go_to(Next::Select(Choice::Host(id)), window, cx);
    }

    /// Opens the form for a new Host, with the same exception.
    pub(crate) fn new_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.go_to(Next::NewHost, window, cx);
    }

    /// Shows what can be imported, with the same exception.
    pub(crate) fn import_hosts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.go_to(Next::Import, window, cx);
    }

    pub(crate) fn is_importing(&self) -> bool {
        self.import.is_some()
    }

    /// Opens the form for the selected Host.
    pub(crate) fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(host) = self.selected_host(cx).cloned() {
            self.open_form(Some(&host), window, cx);
        }
    }

    /// Returns whether it is there already. Otherwise the form has to be saved
    /// first, or the user has to decide whether to discard the changes in it.
    fn go_to(&mut self, next: Next, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some((import, _)) = &self.import {
            let import = import.read(cx);
            if next == Next::Import && !import.is_done() || import.is_saving() {
                return false;
            }
            if import.has_changes(cx) {
                self.ask_to_discard(next, window, cx);
                return false;
            }
        }
        if let Some(open) = &mut self.form {
            let form = open.form.read(cx);
            if form.is_saving() {
                open.next = Some(next);
                return false;
            }
            if let Next::Select(Choice::Host(id)) = next
                && form.host() == Some(id)
            {
                return true;
            }
            if form.has_changes(cx) {
                self.ask_to_discard(next, window, cx);
                return false;
            }
        }
        self.discard_form(next, window, cx);
        true
    }

    fn discard_form(&mut self, next: Next, window: &mut Window, cx: &mut Context<Self>) {
        self.form = None;
        self.end_import(cx);
        match next {
            Next::Select(choice) => self.selected = Some(choice),
            Next::NewHost => self.open_form(None, window, cx),
            Next::Import => self.open_import(window, cx),
        }
        cx.notify();
    }

    fn ask_to_discard(&self, next: Next, window: &mut Window, cx: &mut Context<Self>) {
        let area = cx.weak_entity();
        let discard = move |window: &mut Window, cx: &mut App| {
            // The Area lives as long as the window.
            let _ = area.update(cx, |area, cx| {
                let import = area.import.as_ref();
                if import.is_some_and(|(import, _)| import.read(cx).is_accepted()) {
                    // It went on behind the question, and has to tell what it did.
                    return;
                }
                area.discard_form(next, window, cx);
                if let Next::Select(choice) = next {
                    area.focus_choice(choice, window, cx);
                }
            });
        };
        let (title, description) = match self.is_importing() {
            true => ("Stop the import?", "Nothing has been imported yet."),
            false => ("Discard your changes?", UNSAVED_HOST),
        };
        let question = Question {
            title: title.into(),
            description: description.into(),
            is_production: false,
            details: None,
            yes: || answer("Discard"),
        };
        ask(question, discard, self.context.sessions.clone(), window, cx);
    }

    fn open_form(&mut self, host: Option<&Host>, window: &mut Window, cx: &mut Context<Self>) {
        let form = cx.new(|cx| HostForm::new(self.context.clone(), host, window, cx));
        let events = cx.subscribe_in(&form, window, Self::handle_form_event);
        form.update(cx, |form, cx| form.focus(window, cx));
        self.form = Some(OpenForm {
            form,
            next: None,
            _events: events,
        });
        cx.notify();
    }

    fn open_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let import = cx.new(|cx| HostImport::new(self.context.clone(), window, cx));
        let subscriptions = [
            cx.subscribe(&import, |area, _, _: &ImportClosed, cx| {
                area.import = None;
                cx.notify();
            }),
            // A question about quitting has to know when it is finished.
            cx.observe(&import, |_, _, cx| cx.notify()),
        ];
        self.import = Some((import, subscriptions));
        cx.notify();
    }

    fn handle_form_event(
        &mut self,
        form: &Entity<HostForm>,
        event: &HostFormEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let had_focus = form.read(cx).has_focus(window, cx);
        let next = self.form.as_mut().and_then(|open| open.next.take());
        let next = match event {
            HostFormEvent::NotSaved => return,
            HostFormEvent::Saved(id) => {
                self.just_saved = Some(*id);
                Some(next.unwrap_or(Next::Select(Choice::Host(*id))))
            }
            HostFormEvent::Cancelled => None,
        };
        self.form = None;
        match next {
            Some(Next::NewHost) => return self.open_form(None, window, cx),
            Some(Next::Import) => return self.open_import(window, cx),
            Some(Next::Select(choice)) => self.selected = Some(choice),
            None => {}
        }
        let is_there = self.selected_host(cx).is_some() || self.selected_workspace(cx).is_some();
        if let Some(choice) = self.selected.filter(|_| is_there)
            && had_focus
        {
            self.focus_choice(choice, window, cx);
        }
        cx.notify();
    }

    /// Gives the keyboard to the Host or the Workspace, or takes it to where that would be
    /// if the filter hides it. In the filter, Enter would connect to another one.
    fn focus_choice(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        let is_shown = match choice {
            Choice::Host(id) => self.matching(cx).any(|host| host.id == id),
            Choice::Workspace(id) => self.workspaces(cx).iter().any(|it| it.id == id),
        };
        let focus = match is_shown {
            true => self.focus_handle(choice, true, cx),
            false => self.results.clone(),
        };
        focus.focus(window, cx);
    }

    fn handle_filter_event(
        &mut self,
        _: &Entity<FilterField>,
        event: &FilterFieldEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            FilterFieldEvent::Changed => {
                self.just_saved = None;
                cx.notify();
            }
            FilterFieldEvent::Confirmed => self.connect_to_first_match(window, cx),
        }
    }

    fn connect_to_first_match(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Without a filter there is no match that the user could mean.
        let filter = self.filter.field.read(cx);
        if filter.chips().is_empty() && filter.text(cx).trim().is_empty() {
            return;
        }
        let Some(id) = first(&self.sections(cx)) else {
            return;
        };
        if self.go_to(Next::Select(Choice::Host(id)), window, cx) {
            window.dispatch_action(Box::new(Run(Command::Connect(id))), cx);
        }
    }

    /// Moves the keyboard from the filter to what it leaves, which begins with the menu
    /// of a Group. Without a filter, it goes on to the next control as usual.
    fn enter_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.filter.field.read(cx).is_empty(cx) {
            return cx.propagate();
        }
        self.results.focus(window, cx);
        window.focus_next(cx);
    }

    /// Moves the keyboard from the filter to the Hosts, if there are any.
    fn leave_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tab_stop(&self.sections(cx)) {
            Some(id) => self.focus_choice(Choice::Host(id), window, cx),
            None => cx.propagate(),
        }
    }

    fn clear_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = &self.filter.field;
        field.update(cx, |field, cx| field.clear(window, cx));
        field.focus_handle(cx).focus(window, cx);
    }

    /// The Host that Tab leads to: the selected one if it is shown.
    fn tab_stop(&self, sections: &[Section]) -> Option<HostId> {
        let mut hosts = sections.iter().flat_map(|section| &section.hosts);
        let selected = hosts.find(|host| self.selected == Some(Choice::Host(host.id)));
        selected.map(|host| host.id).or(first(sections))
    }

    /// Moves the selected Host to the Trash and tells about it. Asks before if others
    /// connect through it.
    pub(crate) fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.selected_host(cx) else {
            return;
        };
        let (id, name) = (host.id, host.name.clone());
        let hosts = self.context.hosts.clone();
        let dependents = hosts.read(cx).dependents(id, cx);
        let cut_off = cut_off(&dependents, &name, &remedy_after_deletion(&name));
        let title = format!("Delete “{name}”?");
        let notice = self.deleted_notice.clone();
        let delete = move |_: &mut Window, cx: &mut App| {
            let deletion = hosts.update(cx, |hosts, cx| hosts.delete(id, cx));
            notice.update(cx, |notice, cx| {
                let restore = move |contents: &mut Contents| contents.restore_host(id);
                notice.follow(name.clone(), deletion, restore, cx);
            });
        };
        let Some(cut_off) = cut_off else {
            return delete(window, cx);
        };
        let question = Question {
            title: title.into(),
            description: cut_off.into(),
            is_production: false,
            details: None,
            yes: || Button::new("confirm-delete-host").danger().label("Delete"),
        };
        ask(question, delete, self.context.sessions.clone(), window, cx);
    }

    /// The Workspaces that match the filter. None of them has a Tag.
    fn workspaces<'a>(&self, cx: &'a App) -> Vec<&'a Workspace> {
        let filter = self.filter.field.read(cx);
        match filter.chips().is_empty() {
            true => {
                let workspaces = self.context.workspaces.read(cx);
                workspaces.matching(&filter.text(cx), cx)
            }
            false => Vec::new(),
        }
    }

    pub(crate) fn rename_workspace(
        &self,
        id: WorkspaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspaces = self.context.workspaces.clone();
        let Some(shown) = workspaces.read(cx).get(id, cx).cloned() else {
            return;
        };
        let renaming = Renaming {
            from: shown.name.clone(),
            check: name_problem,
            // Several may have the same name.
            find_other: |_, _, _, _| None,
            merge_hint: "",
            rename: move |to, cx: &mut App| {
                let shown = shown.clone();
                workspaces.update(cx, |workspaces, cx| {
                    workspaces.rename(shown, to, cx).detach();
                });
            },
        };
        renaming.ask(&self.context, window, cx);
    }

    /// Moves the Workspace to the Trash and tells about it.
    pub(crate) fn delete_workspace(&self, id: WorkspaceId, cx: &mut Context<Self>) {
        let workspaces = self.context.workspaces.clone();
        let Some(name) = workspaces.read(cx).get(id, cx).map(|it| it.name.clone()) else {
            return;
        };
        let deletion = workspaces.update(cx, |workspaces, cx| workspaces.delete(id, cx));
        self.deleted_notice.update(cx, |notice, cx| {
            let restore = move |contents: &mut Contents| contents.restore_workspace(id);
            notice.follow(name, deletion, restore, cx);
        });
    }

    fn workspace_menu(
        &self,
        workspace: &Workspace,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let area = cx.weak_entity();
        let id = workspace.id;
        let menu = Button::new("workspace-menu")
            .ghost()
            .xsmall()
            .icon(IconName::Ellipsis)
            .accessibility_label(format!("Menu for {}", workspace.name))
            .dropdown_menu(move |menu, _, _| {
                let (rename, delete) = (area.clone(), area.clone());
                menu.item(PopupMenuItem::new("Rename").on_click(move |_, window, cx| {
                    let area = rename.clone();
                    // The menu closes first and gives the keyboard back.
                    window.defer(cx, move |window, cx| {
                        // The Area lives as long as the window.
                        let _ = area.update(cx, |area, cx| area.rename_workspace(id, window, cx));
                    });
                }))
                .item(PopupMenuItem::new("Delete").on_click(move |_, _, cx| {
                    let _ = delete.update(cx, |area, cx| area.delete_workspace(id, cx));
                }))
            });
        div()
            .flex_none()
            // A double click on it must not open the Workspace.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(menu)
    }

    /// The Workspaces that match the filter, if there are any.
    fn workspaces_zone(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let workspaces: Vec<_> = self.workspaces(cx).into_iter().cloned().collect();
        let first = workspaces.first()?.id;
        // Tab stops once, and the arrow keys lead to the others.
        let is_selected = |it: &&Workspace| self.selected == Some(Choice::Workspace(it.id));
        let tab_stop = workspaces
            .iter()
            .find(is_selected)
            .map_or(first, |it| it.id);
        let choices: Vec<_> = workspaces
            .iter()
            .map(|it| Choice::Workspace(it.id))
            .collect();
        let columns = self.columns.cards;
        let elements: Vec<_> = workspaces
            .into_iter()
            .map(|workspace| {
                let is_tab_stop = tab_stop == workspace.id;
                self.workspace(&workspace, is_tab_stop, cx)
            })
            .collect();
        let list = div()
            .id("workspaces")
            .role(Role::ListBox)
            .aria_label("Workspaces")
            .on_key_down(cx.listener(move |area, event, window, cx| {
                let rows = choices.chunks(area.cards_in_row()).collect();
                area.move_selection(event, rows, window, cx);
            }))
            .map(|list| match self.view {
                HostsView::Cards => list.grid().grid_cols(columns as u16).gap(tokens::SPACE_M),
                HostsView::List => list
                    .flex()
                    .flex_col()
                    .child(ListHeader::new(&WORKSPACE_COLUMNS)),
            })
            .children(elements);
        let zone = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(tokens::SPACE_L)
            .child(SectionHeading::new("workspaces-heading", "Workspaces"))
            .child(list);
        Some(zone)
    }

    /// As a card or as a row.
    fn workspace(
        &mut self,
        workspace: &Workspace,
        is_tab_stop: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let choice = Choice::Workspace(workspace.id);
        let focus = self.focus_handle(choice, is_tab_stop, cx);
        let is_selected = self.selected == Some(choice);
        let entry = EntryId::Workspace(workspace.id);
        let marks = Marks {
            has_conflict: self.context.vault.read(cx).has_conflict(entry),
            ..Marks::default()
        };
        let label = marks.label(&workspace.name);
        let terminals = self.context.workspaces.read(cx).terminals(workspace, cx);
        let terminals = TruncatedText::new("terminals", terminals.join(", "));
        let name = div()
            .flex()
            .items_center()
            .gap(tokens::SPACE_S)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(marks.beside(workspace.name.clone())),
            )
            .child(self.workspace_menu(workspace, cx));
        let id = workspace_element_id(workspace.id);
        let on_click = cx.listener(move |area, click, window, cx| {
            area.choose(choice, click, window, cx);
        });
        match self.view {
            HostsView::Cards => Card::new(id, label, &focus)
                .selected(is_selected)
                .child(name)
                .child(
                    div()
                        .text_size(tokens::FONT_SIZE_S)
                        .text_color(tokens::TEXT_MUTED)
                        .child(terminals),
                )
                .on_click(on_click)
                .into_any_element(),
            HostsView::List => ListRow::new(id, label, &focus, &WORKSPACE_COLUMNS)
                .selected(is_selected)
                .child(name)
                .child(terminals)
                .on_click(on_click)
                .into_any_element(),
        }
    }

    fn ask_for_group_name(&self, group: String, window: &mut Window, cx: &mut Context<Self>) {
        let hosts = self.context.hosts.clone();
        let renaming = Renaming {
            from: group.clone(),
            check: |name| name.is_empty().then_some("The group needs a name."),
            find_other: |hosts, _, to, cx| hosts.groups(cx).take(to),
            merge_hint: "There is a group with this name already. This cannot be undone.",
            rename: move |to, cx: &mut App| {
                let from = group.clone();
                hosts.update(cx, |hosts, cx| hosts.rename_group(from, to, cx).detach());
            },
        };
        renaming.ask(&self.context, window, cx);
    }

    pub(crate) fn ask_for_tag_name(
        &self,
        tag: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let area = cx.weak_entity();
        let renaming = Renaming {
            from: tag.clone(),
            check: tag_problem,
            find_other: Hosts::other_tag,
            merge_hint: "There is a tag with this name already. This cannot be undone.",
            rename: move |to, cx: &mut App| {
                // The Area lives as long as the window.
                let _ = area.update(cx, |area, cx| area.change_tag(&tag, Some(to), cx));
            },
        };
        renaming.ask(&self.context, window, cx);
    }

    /// Shows only Hosts that have the Tag, in addition to what filters them already.
    pub(crate) fn filter_by_tag(&mut self, tag: &str, cx: &mut Context<Self>) {
        self.clicked = None;
        self.filter.field.update(cx, |field, cx| {
            if !field.chips().iter().any(|chip| is_same_tag(chip, tag)) {
                field.add_chip(tag.to_owned(), cx);
            }
        });
    }

    /// Gives the Tag another name on all Hosts or, without one, takes it from them.
    /// A filter by the Tag follows.
    pub(crate) fn change_tag(&self, from: &str, to: Option<String>, cx: &mut Context<Self>) {
        let change = self.context.hosts.update(cx, |hosts, cx| match &to {
            Some(to) => hosts.rename_tag(from, to, cx),
            None => hosts.remove_tag(from, cx),
        });
        let field = self.filter.field.downgrade();
        let from = from.to_owned();
        cx.spawn(async move |_, cx| {
            if change.await.is_err() {
                return;
            }
            // Fails when the window is gone.
            let _ = field.update(cx, |field, cx| {
                if !field.chips().iter().any(|chip| is_same_tag(chip, &from)) {
                    return;
                }
                let mut tags = Vec::new();
                for chip in field.chips() {
                    match is_same_tag(chip, &from) {
                        true => to.iter().for_each(|to| add_tag(&mut tags, to.clone())),
                        false => add_tag(&mut tags, chip.to_string()),
                    }
                }
                field.set_chips(tags.into_iter().map(SharedString::from).collect(), cx);
            });
        })
        .detach();
    }

    fn group_menu(
        &self,
        index: usize,
        group: &str,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let area = cx.weak_entity();
        let hosts = self.context.hosts.clone();
        let marks = hosts
            .read(cx)
            .list(cx)
            .filter(|host| host.group.as_deref() == Some(group));
        let marks: Vec<_> = marks.map(|host| host.is_production).collect();
        let group = group.to_owned();
        Button::new(("group-menu", index))
            .ghost()
            .xsmall()
            .icon(IconName::Ellipsis)
            .accessibility_label(format!("Group {group}"))
            .dropdown_menu(move |menu, _, _| {
                let rename = {
                    let (area, group) = (area.clone(), group.clone());
                    move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                        let (area, group) = (area.clone(), group.clone());
                        // The menu closes first and gives the keyboard back.
                        window.defer(cx, move |window, cx| {
                            // The Area lives as long as the window.
                            let _ = area.update(cx, |area, cx| {
                                area.ask_for_group_name(group, window, cx);
                            });
                        });
                    }
                };
                let dissolve = {
                    let (hosts, group) = (hosts.clone(), group.clone());
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        let group = group.clone();
                        hosts.update(cx, |hosts, cx| hosts.dissolve_group(group, cx).detach());
                    }
                };
                let mark_all = |title, is_production| {
                    let (hosts, group) = (hosts.clone(), group.clone());
                    PopupMenuItem::new(title).on_click(move |_, _, cx| {
                        let group = group.clone();
                        hosts.update(cx, |hosts, cx| {
                            hosts.mark_group(group, is_production, cx).detach();
                        });
                    })
                };
                menu.item(PopupMenuItem::new("Rename").on_click(rename))
                    .when(marks.contains(&false), |menu| {
                        menu.item(mark_all("Mark all as production", true))
                    })
                    .when(marks.contains(&true), |menu| {
                        menu.item(mark_all("Unmark all", false))
                    })
                    .item(PopupMenuItem::new("Dissolve").on_click(dissolve))
            })
    }

    fn cards_in_row(&self) -> usize {
        match self.view {
            HostsView::Cards => self.columns.cards,
            HostsView::List => 1,
        }
    }

    fn move_in_hosts(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let sections = self.sections(cx).into_iter().map(|section| {
            let hosts = section.hosts.iter();
            hosts.map(|host| Choice::Host(host.id)).collect::<Vec<_>>()
        });
        let sections: Vec<_> = sections.collect();
        let rows = sections.iter();
        let rows = rows.flat_map(|section| section.chunks(self.cards_in_row()));
        self.move_selection(event, rows.collect(), window, cx);
    }

    /// Moves the selection and the keyboard from what has it in one of the rows to what
    /// lies in the direction of the arrow key.
    fn move_selection(
        &mut self,
        event: &KeyDownEvent,
        rows: Vec<&[Choice]>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let is_focused = |choice: &Choice| {
            let focus = self.focus.get(choice);
            focus.is_some_and(|focus| focus.is_focused(window))
        };
        let position = rows.iter().enumerate().find_map(|(row, choices)| {
            let column = choices.iter().position(is_focused)?;
            Some((row, column))
        });
        let Some((row, column)) = position else {
            return;
        };
        let last_row = rows.len() - 1;
        let last_column = rows[row].len() - 1;
        let (row, column) = match event.keystroke.key.as_str() {
            "left" | "right" if self.view == HostsView::List => return,
            "left" if column > 0 => (row, column - 1),
            // The end of the row above.
            "left" if row > 0 => (row - 1, usize::MAX),
            "right" if column < last_column => (row, column + 1),
            "right" if row < last_row => (row + 1, 0),
            "up" => (row.saturating_sub(1), column),
            "down" => (last_row.min(row + 1), column),
            "left" | "right" => (row, column),
            _ => return,
        };
        let choice = rows[row][column.min(rows[row].len() - 1)];
        if self.go_to(Next::Select(choice), window, cx) {
            self.focus_choice(choice, window, cx);
        }
        cx.stop_propagation();
    }

    /// The keyboard stays with the choice when the view changes.
    fn focus_handle(&mut self, choice: Choice, is_tab_stop: bool, cx: &mut App) -> FocusHandle {
        let focus = self.focus.entry(choice);
        let focus = focus.or_insert_with(|| cx.focus_handle());
        focus.clone().tab_stop(is_tab_stop)
    }

    /// Selects this. A double click or Enter connects to the Host or opens the Workspace.
    fn choose(
        &mut self,
        choice: Choice,
        click: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if click.click_count() <= 1 {
            self.clicked = Some(choice);
        } else if self.clicked != Some(choice) {
            return;
        }
        if !self.go_to(Next::Select(choice), window, cx) {
            return;
        }
        let opens = match click {
            ClickEvent::Keyboard(click) => click.button == KeyboardButton::Enter,
            _ => click.click_count() == 2,
        };
        if opens {
            let command = match choice {
                Choice::Host(id) => Command::Connect(id),
                Choice::Workspace(id) => Command::OpenWorkspace(id),
            };
            window.dispatch_action(Box::new(Run(command)), cx);
        }
    }

    fn is_live(&self, id: HostId, cx: &App) -> bool {
        let sessions = self.context.sessions.read(cx);
        sessions.live_session(id, cx).is_some()
    }

    fn has_conflict(&self, id: HostId, cx: &App) -> bool {
        self.context.vault.read(cx).has_conflict(EntryId::Host(id))
    }

    /// `has_tags` tells whether any Host in the view has.
    fn card(
        &mut self,
        host: Host,
        is_tab_stop: bool,
        has_tags: bool,
        cx: &mut Context<Self>,
    ) -> Card {
        let id = host.id;
        let choice = Choice::Host(id);
        let focus = self.focus_handle(choice, is_tab_stop, cx);
        let hosts = self.context.hosts.read(cx);
        let marks = Marks {
            is_live: self.is_live(id, cx),
            production: production_mark(id, hosts, cx),
            has_conflict: self.has_conflict(id, cx),
        };
        Card::new(host_element_id(id), marks.label(&host.name), &focus)
            .selected(self.selected == Some(choice))
            .child(marks.beside(host.name.clone()))
            .child(
                div()
                    .text_size(tokens::FONT_SIZE_S)
                    .text_color(tokens::TEXT_MUTED)
                    .child(TruncatedText::new("address", hosts.user_at_host(&host, cx))),
            )
            // All cards are equally high, whatever Tags their Hosts have.
            .when(has_tags, |card| card.child(tag_row(&host, cx)))
            .on_click(cx.listener(move |area, click, window, cx| {
                area.choose(choice, click, window, cx);
            }))
    }

    fn row(&mut self, host: Host, is_tab_stop: bool, cx: &mut Context<Self>) -> ListRow {
        let id = host.id;
        let choice = Choice::Host(id);
        let focus = self.focus_handle(choice, is_tab_stop, cx);
        let hosts = self.context.hosts.read(cx);
        let is_live = self.is_live(host.id, cx);
        let last_used = match is_live {
            true => "Live".to_owned(),
            false => last_used(host.last_used),
        };
        let marks = Marks {
            is_live,
            production: production_mark(id, hosts, cx).map(ProductionMark::short),
            has_conflict: self.has_conflict(id, cx),
        };
        ListRow::new(
            host_element_id(id),
            marks.label(&host.name),
            &focus,
            &LIST_COLUMNS,
        )
        .selected(self.selected == Some(choice))
        .child(
            div()
                .flex()
                .items_center()
                .gap(tokens::SPACE_S)
                .child(marks.beside(host.name.clone()))
                .when(!host.tags.is_empty(), |cell| {
                    cell.child(
                        div()
                            .flex_1()
                            .min_w(TAGS_MIN_WIDTH)
                            .child(tag_row(&host, cx)),
                    )
                }),
        )
        .child(TruncatedText::new("address", host.address.clone()))
        .child(TruncatedText::new("user", hosts.user(&host, cx)))
        .child(TruncatedText::new("key", hosts.key_name(&host, cx)))
        .child(
            div()
                .when(is_live, |cell| cell.text_color(tokens::LIVE))
                .child(TruncatedText::new("last-used", last_used)),
        )
        .on_click(cx.listener(move |area, click, window, cx| {
            area.choose(choice, click, window, cx);
        }))
    }

    fn hosts(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let sections = self.sections(cx);
        if sections.is_empty() {
            return self.no_match(cx).into_any_element();
        }
        // Tab stops once, and the arrow keys lead to the others.
        let tab_stop = self.tab_stop(&sections);
        // Those that the filter hides count as well, so that it moves nothing.
        let all_hosts = self.context.hosts.read(cx);
        let has_tags = all_hosts.list(cx).any(|host| !host.tags.is_empty());
        let sections: Vec<_> = sections
            .into_iter()
            .enumerate()
            .map(|(index, section)| {
                let menu = section.group.as_deref();
                let menu = menu.map(|group| self.group_menu(index, group, cx));
                let title = section.group.unwrap_or_else(|| "No group".to_owned());
                let hosts = section.hosts.into_iter();
                let hosts = match self.view {
                    HostsView::Cards => div()
                        .grid()
                        .grid_cols(self.columns.cards as u16)
                        .gap(tokens::SPACE_M)
                        .children(hosts.map(|host| {
                            let is_tab_stop = tab_stop == Some(host.id);
                            self.card(host, is_tab_stop, has_tags, cx)
                        })),
                    HostsView::List => div().flex().flex_col().children(hosts.map(|host| {
                        let is_tab_stop = tab_stop == Some(host.id);
                        self.row(host, is_tab_stop, cx)
                    })),
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(tokens::SPACE_S)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(tokens::SPACE_XS)
                            .child(SectionHeading::new(("group", index), title).nested())
                            .children(menu),
                    )
                    .child(hosts)
            })
            .collect();
        div()
            .id("hosts")
            .role(Role::ListBox)
            .aria_label("All hosts")
            .on_key_down(cx.listener(Self::move_in_hosts))
            .flex()
            .flex_col()
            .gap(tokens::SPACE_XL)
            .when(self.view == HostsView::List, |hosts| {
                hosts
                    .gap(tokens::SPACE_M)
                    .child(ListHeader::new(&LIST_COLUMNS))
            })
            .children(sections)
            .into_any_element()
    }

    fn no_match(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let filter = self.filter.field.read(cx);
        EmptyState::new(
            "no-match",
            "No host matches",
            filter_in_words(&filter.text(cx), filter.chips()),
        )
        .icon(IconName::Search)
        .action(clear_filter_button("clear-filter", cx))
    }

    /// Tells that the filter hides the Host that has just been saved.
    fn hidden_notice(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let id = self.just_saved?;
        let host = self.context.hosts.read(cx).get(id, cx)?;
        if self.matching(cx).any(|host| host.id == id) {
            return None;
        }
        let text = format!("“{}” is hidden by the filter", host.name);
        let notice = div()
            .id("hidden-notice")
            .test_support()
            .role(Role::Status)
            .aria_label(text.clone())
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(tokens::SPACE_M)
            .px(tokens::SPACE_XL)
            .py(tokens::SPACE_M)
            .border_b_1()
            .border_color(tokens::BORDER)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(TruncatedText::new("text", text)),
            )
            .child(clear_filter_button("show-hidden", cx).small());
        Some(notice)
    }

    /// The connected Sessions in the order of their tabs, if there are any.
    fn live(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let sessions = &self.context.sessions;
        let live = sessions.read(cx).live(cx);
        let tiles = live.filter_map(|pane| monitor_tile(pane, sessions, cx));
        let tiles: Vec<_> = match self.view {
            HostsView::Cards => tiles.collect(),
            HostsView::List => tiles.map(MonitorTile::compact).collect(),
        };
        if tiles.is_empty() {
            return None;
        }
        let zone = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(tokens::SPACE_L)
            .child(SectionHeading::new("live-heading", "Live"))
            .child(
                div()
                    .id("live-sessions")
                    .role(Role::ListBox)
                    .aria_label("Live")
                    .grid()
                    .grid_cols(self.columns.tiles as u16)
                    .gap(tokens::SPACE_M)
                    .children(tiles),
            );
        Some(zone)
    }

    fn view_switch(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let button = |id, name, icon, view| {
            Button::new(id)
                .icon(icon)
                .tooltip(name)
                .selected(self.view == view)
                .on_click(cx.listener(move |area, _, _, cx| {
                    area.view = view;
                    cx.notify();
                }))
        };
        let buttons = ButtonGroup::new("hosts-view-buttons")
            .child(button(
                "show-cards",
                "Cards",
                IconName::LayoutGrid,
                HostsView::Cards,
            ))
            .child(button("show-list", "List", IconName::List, HostsView::List));
        div()
            .id("hosts-view")
            .test_support()
            .role(Role::Group)
            .aria_label("View")
            .child(buttons)
    }
}

impl Filter {
    fn new(window: &mut Window, cx: &mut Context<HostsArea>) -> Self {
        let field = cx.new(|cx| FilterField::new("Filter hosts", window, cx));
        Self {
            _events: cx.subscribe_in(&field, window, HostsArea::handle_filter_event),
            field,
        }
    }
}

fn first(sections: &[Section]) -> Option<HostId> {
    sections.first().map(|section| section.hosts[0].id)
}

/// Tells what the Hosts are filtered by, such as "Filtered by “web” and the tag prod".
fn filter_in_words(text: &str, tags: &[SharedString]) -> String {
    let text = text.trim();
    let tag_list = tags.join(", ");
    let tags = match tags.len() {
        0 => String::new(),
        1 => format!("the tag {tag_list}"),
        _ => format!("the tags {tag_list}"),
    };
    match (text.is_empty(), tags.is_empty()) {
        (_, true) => format!("Filtered by “{text}”"),
        (true, false) => format!("Filtered by {tags}"),
        (false, false) => format!("Filtered by “{text}” and {tags}"),
    }
}

fn clear_filter_button(id: &'static str, cx: &Context<HostsArea>) -> Button {
    Button::new(id)
        .label("Clear filter")
        .on_click(cx.listener(|area, _, window, cx| area.clear_filter(window, cx)))
}

fn import_button(id: &'static str) -> Button {
    Button::new(id)
        .icon(IconName::Import)
        .label("Import")
        .on_click(|_, window, cx| {
            window.dispatch_action(Box::new(Run(Command::ImportHosts)), cx);
        })
}

fn new_host_button(id: &'static str) -> Button {
    Button::new(id)
        .icon(IconName::Plus)
        .label("New host")
        .on_click(|_, window, cx| {
            window.dispatch_action(Box::new(Run(Command::NewHost)), cx);
        })
}

fn tag_row(host: &Host, cx: &Context<HostsArea>) -> TagRow {
    let chips = host.tags.iter().enumerate();
    // The Host is what the keyboard leads to. The side panel has its Tags.
    let chips = chips.map(|(index, tag)| tag_chip(index, tag, false, cx.weak_entity()));
    TagRow::new(&host.tags, chips.map(IntoElement::into_any_element))
}

/// What stands beside the name of an entry.
#[derive(Default)]
pub(crate) struct Marks {
    /// Whether a Session is connected.
    pub is_live: bool,
    pub production: Option<ProductionMark>,
    /// Whether two devices disagree.
    pub has_conflict: bool,
}

impl Marks {
    /// The name for assistive technologies.
    pub fn label(&self, name: &str) -> String {
        let production = self.production.as_ref().map(|_| ", production");
        let conflict = self.has_conflict.then_some(", has a conflict");
        let marks = [production, conflict].into_iter().flatten();
        iter::once(name).chain(marks).collect()
    }

    pub fn beside(self, name: String) -> impl IntoElement + use<> {
        div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(tokens::SPACE_S)
            .font_weight(FontWeight::MEDIUM)
            .when(self.is_live, |name| name.child(LiveDot::new("live")))
            .child(TruncatedText::new("name", name))
            .children(self.production)
            .when(self.has_conflict, |name| {
                name.child(ConflictMark::new("conflict"))
            })
    }
}

/// The mark of the Host, if the user has marked it.
pub(crate) fn production_mark(id: HostId, hosts: &Hosts, cx: &App) -> Option<ProductionMark> {
    let is_production = hosts.is_production(id, cx);
    is_production.then(|| ProductionMark::new("production"))
}

impl Columns {
    fn fitting(width: Pixels) -> Self {
        let fitting = |min_width| {
            let columns = (width + tokens::SPACE_M) / (min_width + tokens::SPACE_M);
            (columns as usize).max(1)
        };
        Self {
            cards: fitting(CARD_MIN_WIDTH),
            tiles: fitting(TILE_MIN_WIDTH),
        }
    }
}

impl Render for HostsArea {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some((import, _)) = &self.import {
            return import.clone().into_any_element();
        }
        let is_empty = self.context.hosts.read(cx).list(cx).next().is_none();
        self.filter.field.update(cx, |field, cx| {
            // A filter that is left over can still be cleared.
            let is_disabled = is_empty && field.is_empty(cx);
            field.set_disabled(is_disabled, cx);
        });
        let hosts = if is_empty {
            EmptyState::new("no-hosts", NO_HOSTS, NO_HOSTS_HINT)
                .icon(IconName::Server)
                .action(
                    div()
                        .flex()
                        .gap(tokens::SPACE_M)
                        .child(new_host_button("new-first-host"))
                        .child(import_button("import-first-hosts")),
                )
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap(tokens::SPACE_L)
                .track_focus(&self.results)
                .child(SectionHeading::new("all-hosts", "All hosts"))
                .child(self.hosts(cx))
                .into_any_element()
        };
        let area = cx.weak_entity();
        let columns = self.columns;
        let content = div()
            .size_full()
            .p(tokens::SPACE_XL)
            .flex()
            .flex_col()
            .gap(tokens::SPACE_XL)
            .children(self.live(cx))
            .children(self.workspaces_zone(cx))
            .child(
                div()
                    .flex_grow(1.)
                    .flex_shrink_0()
                    .child(hosts)
                    .on_prepaint(move |bounds, window, cx| {
                        let fitting = Columns::fitting(bounds.size.width);
                        if fitting != columns {
                            // While the window is drawn, nothing can ask for another frame.
                            window.defer(cx, move |_, cx| {
                                let _ = area.update(cx, |area, cx| {
                                    area.columns = fitting;
                                    cx.notify();
                                });
                            });
                        }
                    }),
            )
            .overflow_y_scrollbar();
        let head = div()
            .flex()
            .flex_wrap()
            .flex_shrink_0()
            .justify_between()
            .gap(tokens::SPACE_M)
            .px(tokens::SPACE_XL)
            .py(tokens::SPACE_M)
            .border_b_1()
            .border_color(tokens::BORDER)
            .child(
                div()
                    .flex_1()
                    .min_w(FILTER_MIN_WIDTH)
                    .on_action(cx.listener(|area, _: &IndentInline, window, cx| {
                        area.enter_results(window, cx);
                    }))
                    .on_action(cx.listener(|area, _: &MoveDown, window, cx| {
                        area.leave_filter(window, cx);
                    }))
                    .on_action(cx.listener(|area, _: &Escape, window, cx| {
                        area.leave_filter(window, cx);
                    }))
                    .child(self.filter.field.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .gap(tokens::SPACE_M)
                    .child(self.view_switch(cx))
                    .child(import_button("import-hosts"))
                    .child(new_host_button("new-host")),
            );
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(head)
            // Above what scrolls, or else it would be out of view in a long list.
            .child(self.deleted_notice.clone())
            .children(self.hidden_notice(cx))
            .child(div().flex_1().min_h_0().child(content))
            .into_any_element()
    }
}
