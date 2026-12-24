use cryterm_ui::{
    EmptyState, FilterField, FilterFieldEvent, ListColumn, ListHeader, ListRow, SectionHeading,
    tokens,
};
use cryterm_vault::{Contents, EntryId, Snippet, SnippetId};
use gpui_kit::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, IntoElement, KeyDownEvent, Render,
    Role, SharedString, Subscription, Window,
    assets::IconName,
    component::{
        button::Button,
        input::{Escape, IndentInline, MoveDown},
        scroll::ScrollableElement,
    },
    div,
    prelude::*,
};

use crate::{
    AreaContext, VaultEvent,
    command_text::command_in_one_line,
    deleted_notice::DeletedNotice,
    group_menu::group_menu,
    hosts_area::{FILTER_MIN_WIDTH, Marks, filter_in_words, hidden_notice},
    question::{Question, answer, ask},
    renaming::rename_group,
    row_selection::RowSelection,
    snippet_dialog::{SnippetUse, use_snippet},
    snippet_form::{SnippetForm, SnippetFormEvent},
};

/// What stands wherever the Snippets would be.
pub(crate) const NO_SNIPPETS: &str = "No snippets yet";
pub(crate) const NO_SNIPPETS_HINT: &str = "Keep the commands you use often here.";

/// What the user reads before the changes in the form are lost.
const UNSAVED_SNIPPET: &str = "What you have typed about the snippet is not saved.";

const COLUMNS: [ListColumn; 2] = [
    ListColumn {
        title: "Name",
        share: 5.,
    },
    ListColumn {
        title: "Command",
        share: 8.,
    },
];

/// The Area that shows all Snippets.
pub struct SnippetsArea {
    context: AreaContext,
    rows: RowSelection<SnippetId>,
    filter: Entity<FilterField>,
    /// Around all the Snippets, so that the keyboard can get to the first control there.
    results: FocusHandle,
    /// The Snippet that has just been saved, which the filter may hide.
    just_saved: Option<SnippetId>,
    /// What the side panel shows instead of the selected Snippet.
    form: Option<OpenForm>,
    deleted_notice: Entity<DeletedNotice>,
    _subscriptions: [Subscription; 3],
}

struct OpenForm {
    form: Entity<SnippetForm>,
    /// Where the user wants to go once the Snippet is saved.
    next: Option<Next>,
    _events: Subscription,
}

/// What comes after the form that is open now.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Next {
    Select(SnippetId),
    NewSnippet,
}

impl SnippetsArea {
    pub fn new(context: AreaContext, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let area = cx.weak_entity();
        let snippets = &context.snippets;
        snippets.update(cx, |snippets, _| snippets.set_area(area));
        let filter = cx.new(|cx| FilterField::new("Filter snippets", window, cx));
        Self {
            _subscriptions: [
                cx.observe(&context.snippets, |_, _, cx| cx.notify()),
                cx.subscribe_in(&filter, window, Self::handle_filter_event),
                cx.subscribe_in(&context.vault, window, |area, _, event, window, cx| {
                    if *event == VaultEvent::Locked {
                        area.filter
                            .update(cx, |filter, cx| filter.clear(window, cx));
                        area.just_saved = None;
                    }
                    // After restoring, the form is about a Snippet as it was before.
                    if let VaultEvent::Locked | VaultEvent::Restored = event {
                        area.form = None;
                        cx.notify();
                    }
                }),
            ],
            deleted_notice: cx.new(|cx| DeletedNotice::new(context.vault.clone(), cx)),
            context,
            rows: RowSelection::default(),
            filter,
            results: cx.focus_handle(),
            just_saved: None,
            form: None,
        }
    }

    /// `None` as well if the selected Snippet is in the Trash or gone.
    pub(crate) fn selected_snippet<'a>(&self, cx: &'a App) -> Option<&'a Snippet> {
        self.context.snippets.read(cx).get(self.rows.selected?, cx)
    }

    /// The form for a Snippet while it is open.
    pub(crate) fn form(&self) -> Option<&Entity<SnippetForm>> {
        self.form.as_ref().map(|open| &open.form)
    }

    /// Tells the user what would be lost with the window or with the contents of the
    /// Vault.
    pub(crate) fn unsaved_input(&self, cx: &App) -> Option<&'static str> {
        let has_changes = self.form()?.read(cx).has_changes(cx);
        has_changes.then_some(UNSAVED_SNIPPET)
    }

    /// Takes the hint about the deleted Snippet away.
    pub(crate) fn forget_deleted(&mut self, cx: &mut Context<Self>) {
        self.deleted_notice.update(cx, DeletedNotice::forget);
    }

    /// The Snippets that match the filter, in the order in which they are shown.
    fn ids(&self, cx: &App) -> Vec<SnippetId> {
        let text = self.filter.read(cx).text(cx);
        self.context.snippets.read(cx).matching(&text, cx)
    }

    /// Shows the Snippet in the side panel and gives it the keyboard, unless there is a
    /// form with changes that the user wants to keep.
    pub(crate) fn select(&mut self, id: SnippetId, window: &mut Window, cx: &mut Context<Self>) {
        if self.go_to(Next::Select(id), window, cx) {
            self.focus_snippet(id, window, cx);
        }
    }

    /// Opens the form for a new Snippet, with the same exception.
    pub(crate) fn edit_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.go_to(Next::NewSnippet, window, cx);
    }

    /// Opens the form for the selected Snippet.
    pub(crate) fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(snippet) = self.selected_snippet(cx).cloned() {
            self.open_form(Some(&snippet), window, cx);
        }
    }

    /// Lets the user choose Hosts for the selected Snippet, and runs it there.
    pub(crate) fn run_on_hosts(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(snippet) = self.selected_snippet(cx).cloned() {
            use_snippet(
                &snippet,
                SnippetUse::RunOnHosts,
                false,
                &self.context,
                window,
                cx,
            );
        }
    }

    /// Moves the selected Snippet to the Trash and tells about it.
    pub(crate) fn delete(&mut self, cx: &mut Context<Self>) {
        let Some(snippet) = self.selected_snippet(cx) else {
            return;
        };
        let (id, name) = (snippet.id, snippet.name.clone());
        let snippets = &self.context.snippets;
        let deletion = snippets.update(cx, |snippets, cx| snippets.delete(id, cx));
        self.deleted_notice.update(cx, |notice, cx| {
            let restore = move |contents: &mut Contents| contents.restore_snippet(id);
            notice.follow(name, deletion, restore, cx);
        });
    }

    /// Returns whether it is there already. Otherwise the form has to be saved first, or
    /// the user has to decide whether to discard the changes in it.
    fn go_to(&mut self, next: Next, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(open) = &mut self.form {
            let form = open.form.read(cx);
            if form.is_saving() {
                open.next = Some(next);
                return false;
            }
            if let Next::Select(id) = next
                && form.snippet() == Some(id)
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
        match next {
            Next::Select(id) => self.rows.selected = Some(id),
            Next::NewSnippet => self.open_form(None, window, cx),
        }
        cx.notify();
    }

    fn ask_to_discard(&self, next: Next, window: &mut Window, cx: &mut Context<Self>) {
        let area = cx.weak_entity();
        let discard = move |window: &mut Window, cx: &mut App| {
            // The Area lives as long as the window.
            let _ = area.update(cx, |area, cx| {
                area.discard_form(next, window, cx);
                if let Next::Select(id) = next {
                    area.focus_snippet(id, window, cx);
                }
            });
        };
        let question = Question {
            title: "Discard your changes?".into(),
            description: UNSAVED_SNIPPET.into(),
            details: None,
            is_production: false,
            yes: || answer("Discard"),
        };
        ask(question, discard, self.context.sessions.clone(), window, cx);
    }

    fn open_form(
        &mut self,
        snippet: Option<&Snippet>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let form = cx.new(|cx| SnippetForm::new(self.context.clone(), snippet, window, cx));
        let events = cx.subscribe_in(&form, window, Self::handle_form_event);
        form.update(cx, |form, cx| form.focus(window, cx));
        self.form = Some(OpenForm {
            form,
            next: None,
            _events: events,
        });
        cx.notify();
    }

    fn handle_form_event(
        &mut self,
        form: &Entity<SnippetForm>,
        event: &SnippetFormEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let had_focus = form.read(cx).has_focus(window, cx);
        let next = self.form.as_mut().and_then(|open| open.next.take());
        let next = match event {
            SnippetFormEvent::NotSaved => return,
            SnippetFormEvent::Saved(id) => {
                self.just_saved = Some(*id);
                Some(next.unwrap_or(Next::Select(*id)))
            }
            SnippetFormEvent::Cancelled => None,
        };
        self.form = None;
        match next {
            Some(Next::NewSnippet) => return self.open_form(None, window, cx),
            Some(Next::Select(id)) => self.rows.selected = Some(id),
            None => {}
        }
        let selected = self.selected_snippet(cx).map(|snippet| snippet.id);
        if let Some(id) = selected
            && had_focus
        {
            self.focus_snippet(id, window, cx);
        }
        cx.notify();
    }

    /// Gives the keyboard to the Snippet, or takes it to where the Snippet would be if the
    /// filter hides it.
    fn focus_snippet(&mut self, id: SnippetId, window: &mut Window, cx: &mut Context<Self>) {
        let focus = match self.ids(cx).contains(&id) {
            true => self.rows.focus_handle(id, true, cx),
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
            FilterFieldEvent::Confirmed => {
                // Without a filter there is no match that the user could mean.
                let is_filtered = !self.filter.read(cx).text(cx).trim().is_empty();
                if let Some(first) = self.ids(cx).first().filter(|_| is_filtered) {
                    self.select(*first, window, cx);
                }
            }
        }
    }

    /// Moves the keyboard from the filter to what it leaves, which begins with the menu of
    /// a Group. Without a filter, it goes on to the next control as usual.
    fn enter_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.filter.read(cx).is_empty(cx) {
            return cx.propagate();
        }
        self.results.focus(window, cx);
        window.focus_next(cx);
    }

    /// Moves the keyboard from the filter to the Snippets, if there are any.
    fn leave_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tab_stop(cx) {
            Some(id) => self.focus_snippet(id, window, cx),
            None => cx.propagate(),
        }
    }

    fn clear_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter
            .update(cx, |filter, cx| filter.clear(window, cx));
        self.filter.focus_handle(cx).focus(window, cx);
    }

    fn clear_filter_button(id: &'static str, cx: &Context<Self>) -> Button {
        Button::new(id)
            .label("Clear filter")
            .on_click(cx.listener(|area, _, window, cx| area.clear_filter(window, cx)))
    }

    /// The Snippet that Tab leads to: the selected one if it is shown.
    fn tab_stop(&self, cx: &App) -> Option<SnippetId> {
        let ids = self.ids(cx);
        let selected = self.rows.selected.filter(|id| ids.contains(id));
        selected.or(ids.first().copied())
    }

    fn move_selection(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = self.rows.next_row(event, &self.ids(cx), window) {
            cx.stop_propagation();
            self.select(id, window, cx);
        }
    }

    fn row(&mut self, snippet: &Snippet, is_tab_stop: bool, cx: &mut Context<Self>) -> ListRow {
        let id = snippet.id;
        let focus = self.rows.focus_handle(id, is_tab_stop, cx);
        let vault = self.context.vault.read(cx);
        let marks = Marks {
            has_conflict: vault.has_conflict(EntryId::Snippet(id)),
            ..Marks::default()
        };
        let row = SharedString::from(format!("{id:?}"));
        ListRow::new(row, marks.label(&snippet.name), &focus, &COLUMNS)
            .selected(self.rows.selected == Some(id))
            .child(marks.beside(snippet.name.clone()))
            .child(command_in_one_line(&snippet.command, cx))
            .on_click(cx.listener(move |area, _, window, cx| {
                area.go_to(Next::Select(id), window, cx);
            }))
    }

    /// The heading of a Group with its menu.
    fn heading(&self, index: usize, group: Option<&str>) -> impl IntoElement + use<> {
        let menu = group.map(|group| {
            let snippets = self.context.snippets.clone();
            let rename = {
                let (snippets, sessions) = (snippets.clone(), self.context.sessions.clone());
                move |group: String, window: &mut Window, cx: &mut App| {
                    let from = group.clone();
                    let all = snippets.clone();
                    let snippets = snippets.clone();
                    let rename = move |to, cx: &mut App| {
                        let from = from.clone();
                        snippets.update(cx, |snippets, cx| {
                            snippets.rename_group(from, to, cx).detach();
                        });
                    };
                    let groups = move |cx: &App| all.read(cx).groups(cx);
                    rename_group(group, groups, rename, sessions.clone(), window, cx);
                }
            };
            let dissolve = move |group, cx: &mut App| {
                snippets.update(cx, |snippets, cx| {
                    snippets.dissolve_group(group, cx).detach();
                });
            };
            group_menu(index, group.to_owned(), rename, Vec::new, dissolve)
        });
        let title = group.unwrap_or("No group").to_owned();
        div()
            .flex()
            .items_center()
            .gap(tokens::SPACE_XS)
            .child(SectionHeading::new(("group", index), title).nested())
            .children(menu)
    }

    fn list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let snippets = self.context.snippets.read(cx);
        if snippets.list(cx).next().is_none() {
            return EmptyState::new("no-snippets", NO_SNIPPETS, NO_SNIPPETS_HINT)
                .icon(IconName::CodeXml)
                .into_any_element();
        }
        let has_groups = !snippets.groups(cx).is_empty();
        let text = self.filter.read(cx).text(cx);
        let groups = snippets.by_group(&text, cx).into_iter();
        let groups = groups.map(|(group, snippets)| {
            let snippets: Vec<_> = snippets.into_iter().cloned().collect();
            (group.map(str::to_owned), snippets)
        });
        let groups: Vec<_> = groups.collect();
        if groups.is_empty() {
            return EmptyState::new(
                "no-match",
                "No snippet matches",
                filter_in_words(&text, &[]),
            )
            .icon(IconName::Search)
            .action(Self::clear_filter_button("clear-filter", cx))
            .into_any_element();
        }
        // Tab stops once, and the arrow keys lead to the others.
        let tab_stop = self.tab_stop(cx);
        let groups = groups.into_iter().enumerate();
        let groups = groups.map(|(index, (group, snippets))| {
            let heading = has_groups.then(|| self.heading(index, group.as_deref()));
            let rows = snippets.iter();
            let rows = rows.map(|snippet| self.row(snippet, tab_stop == Some(snippet.id), cx));
            let rows: Vec<_> = rows.collect();
            div()
                .flex()
                .flex_col()
                .gap(tokens::SPACE_S)
                .children(heading)
                .child(div().flex().flex_col().children(rows))
        });
        let groups: Vec<_> = groups.collect();
        div()
            .id("snippets")
            .role(Role::ListBox)
            .aria_label("All snippets")
            .on_key_down(cx.listener(Self::move_selection))
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(ListHeader::new(&COLUMNS))
            .children(groups)
            .into_any_element()
    }

    /// Tells that the filter hides the Snippet that has just been saved.
    fn hidden_notice(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let id = self.just_saved?;
        let snippet = self.context.snippets.read(cx).get(id, cx)?;
        let is_hidden = !self.ids(cx).contains(&id);
        let clear = Self::clear_filter_button("show-hidden", cx);
        is_hidden.then(|| hidden_notice(&snippet.name, clear))
    }
}

impl Render for SnippetsArea {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_empty = self.context.snippets.read(cx).list(cx).next().is_none();
        self.filter.update(cx, |filter, cx| {
            // A filter that is left over can still be cleared.
            let is_disabled = is_empty && filter.is_empty(cx);
            filter.set_disabled(is_disabled, cx);
        });
        let new_snippet = Button::new("new-snippet")
            .icon(IconName::Plus)
            .label("New snippet")
            .on_click(cx.listener(|area, _, window, cx| area.edit_new(window, cx)));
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
                    .child(self.filter.clone()),
            )
            .child(new_snippet);
        let content = div()
            .size_full()
            .p(tokens::SPACE_XL)
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_grow(1.)
                    .flex_shrink_0()
                    .track_focus(&self.results)
                    .child(self.list(cx)),
            )
            .overflow_y_scrollbar();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(head)
            // Above what scrolls, or else it would be out of view in a long list.
            .child(self.deleted_notice.clone())
            .children(self.hidden_notice(cx))
            .child(div().flex_1().min_h_0().child(content))
    }
}
