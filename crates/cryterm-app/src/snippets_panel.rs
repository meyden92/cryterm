use cryterm_ui::{
    Card, EmptyState, FilterField, FilterFieldEvent, SectionHeading, TruncatedText, tokens,
};
use cryterm_vault::{Snippet, SnippetId};
use gpui_kit::{
    App, ClickEvent, Context, Entity, IntoElement, KeyDownEvent, KeyboardButton, Render, Role,
    SharedString, Subscription, TestSupportExt, Window,
    assets::IconName,
    component::{
        Disableable, Sizable,
        button::Button,
        input::{Escape, MoveDown},
    },
    div,
    prelude::*,
};

use crate::{
    AreaContext, Command, Run, TerminalPane, VaultEvent,
    command_text::command_in_one_line,
    first_click::first_click,
    row_selection::RowSelection,
    sessions::SnippetObstacle,
    side_panel::scrolling,
    snippet_dialog::{ANSWER_FIRST, RUNS_AT_ONCE, SnippetUse, use_snippet},
    snippets_area::{NO_SNIPPETS, NO_SNIPPETS_HINT},
};

/// The half of the side panel in which the user takes Snippets for the terminal beside
/// it.
pub(crate) struct SnippetsPanel {
    context: AreaContext,
    /// Whether the user has switched to this half, which counts for every tab.
    is_shown: bool,
    rows: RowSelection<SnippetId>,
    filter: Entity<FilterField>,
    _subscriptions: [Subscription; 3],
}

/// What the terminal takes now.
#[derive(Clone, Copy)]
struct Usable {
    can_run: bool,
    can_insert: bool,
}

impl SnippetsPanel {
    pub fn new(context: AreaContext, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| FilterField::new("Filter snippets", window, cx));
        Self {
            _subscriptions: [
                cx.observe(&context.snippets, |_, _, cx| cx.notify()),
                cx.subscribe_in(&filter, window, Self::handle_filter_event),
                cx.subscribe_in(&context.vault, window, |panel, _, event, window, cx| {
                    if *event == VaultEvent::Locked {
                        panel
                            .filter
                            .update(cx, |filter, cx| filter.clear(window, cx));
                    }
                }),
            ],
            context,
            is_shown: false,
            rows: RowSelection::default(),
            filter,
        }
    }

    pub fn is_shown(&self) -> bool {
        self.is_shown
    }

    pub fn set_shown(&mut self, is_shown: bool, cx: &mut Context<Self>) {
        self.is_shown = is_shown;
        cx.notify();
    }

    fn terminal(&self, cx: &App) -> Option<TerminalPane> {
        self.context.sessions.read(cx).active_terminal(cx).cloned()
    }

    fn ids(&self, cx: &App) -> Vec<SnippetId> {
        let text = self.filter.read(cx).text(cx);
        self.context.snippets.read(cx).matching(&text, cx)
    }

    /// The Snippet that Tab leads to: the selected one if it is shown.
    fn tab_stop(&self, cx: &App) -> Option<SnippetId> {
        let ids = self.ids(cx);
        let selected = self.rows.selected.filter(|id| ids.contains(id));
        selected.or(ids.first().copied())
    }

    fn usable(&self, snippet: &Snippet, cx: &App) -> Usable {
        let sessions = self.context.sessions.read(cx);
        let terminal = sessions.active_terminal(cx);
        let terminal = terminal.filter(|it| sessions.snippet_obstacle(it, cx).is_none());
        let terminal = terminal.map(|pane| pane.terminal(cx).read(cx));
        Usable {
            can_run: terminal.is_some(),
            can_insert: terminal.is_some_and(|it| it.can_insert(&snippet.command)),
        }
    }

    fn select(&mut self, id: SnippetId, window: &mut Window, cx: &mut Context<Self>) {
        self.rows.selected = Some(id);
        self.rows.focus_handle(id, true, cx).focus(window, cx);
        cx.notify();
    }

    /// Only selects it if the terminal cannot take it. Then the panel says why.
    fn insert(
        &mut self,
        id: SnippetId,
        enter_is_down: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let snippet = self.context.snippets.read(cx).get(id, cx).cloned();
        let snippet = snippet.filter(|snippet| self.usable(snippet, cx).can_insert);
        match (snippet, self.terminal(cx)) {
            (Some(snippet), Some(terminal)) => {
                let how = SnippetUse::Insert(terminal);
                use_snippet(&snippet, how, enter_is_down, &self.context, window, cx);
            }
            _ => self.select(id, window, cx),
        }
    }

    fn handle_filter_event(
        &mut self,
        _: &Entity<FilterField>,
        event: &FilterFieldEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            FilterFieldEvent::Changed => cx.notify(),
            FilterFieldEvent::Confirmed => {
                // Without a filter there is no match that the user could mean.
                let is_filtered = !self.filter.read(cx).text(cx).trim().is_empty();
                if let Some(first) = self.ids(cx).first().filter(|_| is_filtered) {
                    self.insert(*first, true, window, cx);
                }
            }
        }
    }

    /// Moves the keyboard from the filter to the Snippets, if there are any.
    fn leave_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tab_stop(cx) {
            Some(id) => self.rows.focus_handle(id, true, cx).focus(window, cx),
            None => cx.propagate(),
        }
    }

    fn move_selection(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.rows.follow_key(event, &self.ids(cx), window, cx) {
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// The Snippet, and what can be done with it once it is selected.
    fn row(
        &mut self,
        snippet: &Snippet,
        is_tab_stop: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = snippet.id;
        let is_selected = self.rows.selected == Some(id);
        let focus = self.rows.focus_handle(id, is_tab_stop, cx);
        let card = Card::new(
            SharedString::from(format!("{id:?}")),
            snippet.name.clone(),
            &focus,
        )
        .selected(is_selected)
        .child(TruncatedText::new("name", snippet.name.clone()))
        .child(command_in_one_line(&snippet.command, cx))
        .on_click(cx.listener(move |panel, click, window, cx| match click {
            // Never runs it, because there is no way back. A click with a key comes when
            // it is released.
            ClickEvent::Keyboard(click) if click.button == KeyboardButton::Enter => {
                panel.insert(id, false, window, cx);
            }
            _ => panel.select(id, window, cx),
        }));
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_XS)
            .child(card)
            .children(is_selected.then(|| self.buttons(snippet, cx)))
    }

    fn buttons(&self, snippet: &Snippet, cx: &App) -> impl IntoElement + use<> {
        let Usable {
            can_run,
            can_insert,
        } = self.usable(snippet, cx);
        let button = |id, name, is_enabled: bool, how: fn(TerminalPane) -> SnippetUse| {
            let (context, snippet) = (self.context.clone(), snippet.clone());
            let terminal = self.terminal(cx);
            Button::new(id)
                .small()
                .flex_1()
                .label(name)
                .accessibility_label(format!("{name} “{}”", snippet.name))
                .disabled(!is_enabled)
                .on_click(first_click(move |window, cx| {
                    if let Some(terminal) = terminal.clone() {
                        use_snippet(&snippet, how(terminal), false, &context, window, cx);
                    }
                }))
        };
        let buttons = div()
            .flex()
            .gap(tokens::SPACE_S)
            .child(button(
                "insert-snippet",
                "Insert",
                can_insert,
                SnippetUse::Insert,
            ))
            .child(button("run-snippet", "Run", can_run, SnippetUse::Run));
        let runs_at_once = (can_run && !can_insert).then(|| hint("insert-obstacle", RUNS_AT_ONCE));
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_XS)
            .child(buttons)
            .children(runs_at_once)
    }

    /// Why nothing can be done with any Snippet now.
    fn obstacle(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let pane = self.terminal(cx)?;
        let obstacle = self.context.sessions.read(cx).snippet_obstacle(&pane, cx)?;
        let text = match (obstacle, pane) {
            (SnippetObstacle::OpenQuestion, _) => ANSWER_FIRST,
            (_, TerminalPane::Session(_)) => "Connect to use snippets.",
            (_, TerminalPane::LocalShell(_)) => "Start the shell to use snippets.",
        };
        Some(hint("snippets-obstacle", text))
    }

    fn groups(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let snippets = self.context.snippets.read(cx);
        let has_groups = !snippets.groups(cx).is_empty();
        let text = self.filter.read(cx).text(cx);
        let groups = snippets.by_group(&text, cx).into_iter();
        let groups = groups.map(|(group, snippets)| {
            let snippets: Vec<_> = snippets.into_iter().cloned().collect();
            (group.unwrap_or("No group").to_owned(), snippets)
        });
        let groups: Vec<_> = groups.collect();
        let tab_stop = self.tab_stop(cx);
        let groups = groups.into_iter().enumerate();
        let groups = groups.map(|(index, (group, snippets))| {
            let heading = has_groups.then(|| SectionHeading::new(("group", index), group).nested());
            let rows = snippets.iter();
            let rows = rows.map(|snippet| self.row(snippet, tab_stop == Some(snippet.id), cx));
            let rows: Vec<_> = rows.collect();
            div()
                .flex()
                .flex_col()
                .gap(tokens::SPACE_S)
                .children(heading)
                .children(rows)
        });
        let groups: Vec<_> = groups.collect();
        div()
            .id("panel-snippets")
            .role(Role::ListBox)
            .aria_label("Snippets")
            .on_key_down(cx.listener(Self::move_selection))
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .children(groups)
    }
}

pub(crate) fn hint(id: &'static str, text: &'static str) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .role(Role::Label)
        .aria_label(text)
        .text_color(tokens::TEXT_MUTED)
        .child(text)
}

impl Render for SnippetsPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M);
        let new_snippet = Button::new("panel-new-snippet")
            .small()
            .icon(IconName::Plus)
            .label("New snippet")
            .on_click(first_click(|window, cx| {
                window.dispatch_action(Box::new(Run(Command::NewSnippet)), cx);
            }));
        if self.context.snippets.read(cx).list(cx).next().is_none() {
            return panel.child(
                EmptyState::new("no-panel-snippets", NO_SNIPPETS, NO_SNIPPETS_HINT)
                    .action(new_snippet),
            );
        }
        let list = match self.ids(cx).is_empty() {
            true => hint("no-panel-match", "No snippet matches").into_any_element(),
            false => scrolling("panel-scroll", self.groups(cx)).into_any_element(),
        };
        panel
            .child(
                div()
                    .on_action(cx.listener(|panel, _: &MoveDown, window, cx| {
                        panel.leave_filter(window, cx);
                    }))
                    .on_action(cx.listener(|panel, _: &Escape, window, cx| {
                        panel.leave_filter(window, cx);
                    }))
                    .child(self.filter.clone()),
            )
            .children(self.obstacle(cx))
            .child(list)
            .child(new_snippet)
    }
}
