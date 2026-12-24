use cryterm_terminal::{TerminalView, TerminalViewEvent, UserInput};
use cryterm_vault::{Host, Layout, WorkspaceId, WorkspaceView};
use gpui_kit::{
    App, Context, Entity, EntityId, Focusable, IntoElement, Render, SharedString, Subscription,
    Window, div, prelude::*,
};

use crate::{SessionPane, SessionState};

/// What runs in a terminal that the user opens.
#[derive(Clone, PartialEq)]
pub enum PaneTarget {
    Host(Box<Host>),
}

/// A terminal in a tab, with what runs in it.
#[derive(Clone, PartialEq)]
pub enum TerminalPane {
    Session(Entity<SessionPane>),
}

impl TerminalPane {
    pub fn id(&self) -> EntityId {
        match self {
            Self::Session(session) => session.entity_id(),
        }
    }

    pub fn title(&self, cx: &App) -> SharedString {
        match self {
            Self::Session(session) => session.read(cx).title(),
        }
    }

    pub fn terminal(&self, cx: &App) -> Entity<TerminalView> {
        match self {
            Self::Session(session) => session.read(cx).terminal().clone(),
        }
    }

    /// The Session in it, unless something else runs there.
    pub fn session(&self) -> Option<&Entity<SessionPane>> {
        match self {
            Self::Session(session) => Some(session),
        }
    }

    /// Whether it goes on only after an answer in a dialog.
    fn waits(&self, cx: &App) -> bool {
        match self {
            Self::Session(session) => session.read(cx).state().needs_answer(),
        }
    }

    /// Whether the user has to decide something, for itself or for what the Host wants
    /// to do with a key.
    pub fn needs_answer(&self, cx: &App) -> bool {
        match self {
            Self::Session(session) => session.read(cx).needs_answer(cx),
        }
    }

    /// Whether a dialog above the window asks what this terminal has to know.
    pub(crate) fn is_asking(&self, cx: &App) -> bool {
        match self {
            Self::Session(session) => session.read(cx).is_asking(),
        }
    }

    pub(crate) fn is_live(&self, cx: &App) -> bool {
        match self {
            Self::Session(session) => session.read(cx).state() == SessionState::Connected,
        }
    }

    pub fn has_ended(&self, cx: &App) -> bool {
        match self {
            Self::Session(session) => session.read(cx).has_ended(),
        }
    }

    pub(crate) fn state_label(&self, cx: &App) -> &'static str {
        match self {
            Self::Session(session) => session.read(cx).state().label(),
        }
    }

    /// Hands an input to what runs in the terminal.
    pub fn send(&self, input: &UserInput, cx: &App) {
        match self {
            Self::Session(session) => session.read(cx).send(input, cx),
        }
    }

    fn set_shown(&self, shown: bool, window: &mut Window, cx: &mut App) {
        match self {
            Self::Session(session) => {
                session.update(cx, |session, cx| session.set_shown(shown, window, cx));
            }
        }
    }

    fn review(&self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Session(session) => {
                session.update(cx, |session, cx| session.review_question(window, cx));
            }
        }
    }

    fn lock(&self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Session(session) => session.update(cx, |session, cx| session.lock(window, cx)),
        }
    }

    fn unlock(&self, cx: &mut App) {
        match self {
            Self::Session(session) => session.update(cx, |session, cx| session.unlock(cx)),
        }
    }

    fn cancel(&self, cx: &mut App) {
        match self {
            Self::Session(session) => session.update(cx, |session, cx| session.cancel(cx)),
        }
    }

    fn render(&self) -> impl IntoElement {
        // The elements in it have the same names in every terminal.
        div()
            .id(("terminal-pane", self.id()))
            .size_full()
            .child(match self {
                Self::Session(session) => session.clone(),
            })
    }
}

/// A tab with its terminals. It passes on what the user types.
pub struct WorkspaceTab {
    layout: Layout<TerminalPane>,
    /// The terminal that has the keyboard as long as the tab is shown.
    active: EntityId,
    view: WorkspaceView,
    /// The Workspace in the Vault that the tab belongs to.
    saved_as: Option<WorkspaceId>,
    _inputs: Vec<Subscription>,
}

impl WorkspaceTab {
    pub(crate) fn new(terminal: TerminalPane, cx: &mut Context<Self>) -> Self {
        let inputs = vec![Self::follow_input(&terminal, cx)];
        Self {
            active: terminal.id(),
            layout: Layout::Terminal(terminal),
            view: WorkspaceView::Split,
            saved_as: None,
            _inputs: inputs,
        }
    }

    fn follow_input(terminal: &TerminalPane, cx: &mut Context<Self>) -> Subscription {
        let id = terminal.id();
        cx.subscribe(&terminal.terminal(cx), move |tab, _, event, cx| {
            if let TerminalViewEvent::Input(input) = event {
                tab.enter(id, input, cx);
            }
        })
    }

    /// Every input of the user goes this way. `from` is the terminal in which they type.
    fn enter(&mut self, from: EntityId, input: &UserInput, cx: &mut Context<Self>) {
        if let Some(terminal) = self.terminal(from) {
            terminal.send(input, cx);
        }
    }

    /// From left to right and from top to bottom.
    pub fn terminals(&self) -> impl Iterator<Item = &TerminalPane> {
        self.layout.terminals()
    }

    pub(crate) fn terminal(&self, id: EntityId) -> Option<&TerminalPane> {
        self.terminals().find(|terminal| terminal.id() == id)
    }

    pub fn active(&self) -> &TerminalPane {
        self.terminal(self.active)
            .expect("the active terminal is in the tab")
    }

    pub fn layout(&self) -> &Layout<TerminalPane> {
        &self.layout
    }

    pub fn view(&self) -> WorkspaceView {
        self.view
    }

    pub fn saved_as(&self) -> Option<WorkspaceId> {
        self.saved_as
    }

    pub fn title(&self, cx: &App) -> SharedString {
        let titles: Vec<_> = self.terminals().map(|it| it.title(cx)).collect();
        match titles.as_slice() {
            [title] => title.clone(),
            titles => titles.join(" · ").into(),
        }
    }

    /// Whether one of its terminals goes on only after an answer in a dialog.
    pub(crate) fn waits(&self, cx: &App) -> bool {
        self.terminals().any(|terminal| terminal.waits(cx))
    }

    pub(crate) fn needs_answer(&self, cx: &App) -> bool {
        self.terminals().any(|terminal| terminal.needs_answer(cx))
    }

    pub(crate) fn is_live(&self, cx: &App) -> bool {
        self.terminals().any(|terminal| terminal.is_live(cx))
    }

    /// Of a terminal that goes on, if there is one.
    pub(crate) fn state_label(&self, cx: &App) -> &'static str {
        let going_on = self.terminals().find(|terminal| !terminal.has_ended(cx));
        going_on.unwrap_or_else(|| self.active()).state_label(cx)
    }

    /// Whether a dialog above the window asks what one of its terminals has to know.
    pub(crate) fn is_asking(&self, cx: &App) -> bool {
        self.terminals().any(|terminal| terminal.is_asking(cx))
    }

    pub(crate) fn activate(&mut self, id: EntityId, cx: &mut Context<Self>) {
        if self.terminal(id).is_some() {
            self.active = id;
            cx.notify();
        }
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        let terminal = self.active().terminal(cx).focus_handle(cx);
        terminal.focus(window, cx);
    }

    /// Tells the terminals whether the window shows them. When it does, the active one
    /// gets the keyboard, unless there is a question to ask.
    pub(crate) fn set_shown(&mut self, shown: bool, window: &mut Window, cx: &mut Context<Self>) {
        if shown {
            self.focus(window, cx);
        }
        for terminal in self.layout.terminals() {
            terminal.set_shown(shown, window, cx);
        }
    }

    /// Lets the questions go ahead that have waited for a dialog, one after the other.
    pub(crate) fn review(&self, window: &mut Window, cx: &mut App) {
        for terminal in self.terminals() {
            terminal.review(window, cx);
        }
    }

    pub(crate) fn lock(&self, window: &mut Window, cx: &mut App) {
        for terminal in self.terminals() {
            terminal.lock(window, cx);
        }
    }

    pub(crate) fn unlock(&self, cx: &mut App) {
        for terminal in self.terminals() {
            terminal.unlock(cx);
        }
    }

    /// Ends whatever runs in its terminals.
    pub(crate) fn cancel(&self, cx: &mut App) {
        for terminal in self.terminals() {
            terminal.cancel(cx);
        }
    }
}

impl Render for WorkspaceTab {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        self.active().render()
    }
}
