use cryterm_terminal::{TerminalView, UserInput};
use cryterm_vault::{Host, OpenTarget, SavedTerminal};
use gpui_kit::{AnyView, App, Context, Entity, EntityId, SharedString, Subscription, Window};

use crate::{SessionPane, SessionState, ShellPane, risky_input::Risk};

/// What runs in a terminal that the user opens.
#[derive(Clone, PartialEq)]
pub enum PaneTarget {
    Host(Box<Host>),
    LocalShell,
}

/// A terminal in a tab, with what runs in it.
#[derive(Clone, PartialEq)]
pub enum TerminalPane {
    Session(Entity<SessionPane>),
    LocalShell(Entity<ShellPane>),
}

impl TerminalPane {
    pub fn id(&self) -> EntityId {
        match self {
            Self::Session(session) => session.entity_id(),
            Self::LocalShell(shell) => shell.entity_id(),
        }
    }

    pub fn title(&self, cx: &App) -> SharedString {
        match self {
            Self::Session(session) => session.read(cx).title(),
            Self::LocalShell(shell) => shell.read(cx).title(),
        }
    }

    /// What a Workspace keeps of it.
    pub(crate) fn saved(&self, cx: &App) -> SavedTerminal {
        match self {
            Self::Session(session) => SavedTerminal::Host(session.read(cx).saved_host(cx)),
            Self::LocalShell(_) => SavedTerminal::LocalShell,
        }
    }

    pub(crate) fn open_target(&self, cx: &App) -> OpenTarget {
        match self {
            Self::Session(session) => session.read(cx).open_target(),
            Self::LocalShell(_) => OpenTarget::LocalShell,
        }
    }

    pub(crate) fn is_production(&self, cx: &App) -> bool {
        match self {
            Self::Session(session) => session.read(cx).is_production(cx),
            Self::LocalShell(_) => false,
        }
    }

    pub fn terminal(&self, cx: &App) -> Entity<TerminalView> {
        match self {
            Self::Session(session) => session.read(cx).terminal().clone(),
            Self::LocalShell(shell) => shell.read(cx).terminal().clone(),
        }
    }

    /// The Session in it, unless something else runs there.
    pub fn session(&self) -> Option<&Entity<SessionPane>> {
        match self {
            Self::Session(session) => Some(session),
            Self::LocalShell(_) => None,
        }
    }

    /// The Local Shell in it, unless something else runs there.
    pub(crate) fn shell(&self) -> Option<&Entity<ShellPane>> {
        match self {
            Self::Session(_) => None,
            Self::LocalShell(shell) => Some(shell),
        }
    }

    /// Whether it goes on only after an answer in a dialog.
    pub(crate) fn waits(&self, cx: &App) -> bool {
        match self {
            Self::Session(session) => session.read(cx).state().needs_answer(),
            Self::LocalShell(_) => false,
        }
    }

    /// Whether the user has to decide something, for itself or for what the Host wants
    /// to do with a key.
    pub fn needs_answer(&self, cx: &App) -> bool {
        match self {
            Self::Session(session) => session.read(cx).needs_answer(cx),
            Self::LocalShell(_) => false,
        }
    }

    /// What the head shows, unlike the title that stays the same.
    pub(crate) fn heading(&self, cx: &App) -> String {
        match self {
            Self::Session(session) => session.read(cx).heading(cx),
            Self::LocalShell(shell) => shell.read(cx).heading(),
        }
    }

    /// Whether it can still be cancelled.
    pub(crate) fn is_connecting(&self, cx: &App) -> bool {
        match self {
            Self::Session(session) => session.read(cx).is_connecting(),
            Self::LocalShell(_) => false,
        }
    }

    /// Whether a dialog above the window asks what this terminal has to know.
    pub(crate) fn is_asking(&self, cx: &App) -> bool {
        match self {
            Self::Session(session) => session.read(cx).is_asking(cx),
            Self::LocalShell(_) => false,
        }
    }

    pub(crate) fn is_live(&self, cx: &App) -> bool {
        match self {
            Self::Session(session) => session.read(cx).state() == SessionState::Connected,
            Self::LocalShell(shell) => shell.read(cx).is_running(),
        }
    }

    pub fn has_ended(&self, cx: &App) -> bool {
        match self {
            Self::Session(session) => session.read(cx).has_ended(),
            Self::LocalShell(shell) => shell.read(cx).has_ended(),
        }
    }

    pub(crate) fn state_label(&self, cx: &App) -> &'static str {
        match self {
            Self::Session(session) => session.read(cx).state().label(),
            Self::LocalShell(shell) => shell.read(cx).state_label(),
        }
    }

    /// Why the user has to confirm an input before [`Self::send`].
    pub(crate) fn risk_of(&self, input: &UserInput, cx: &App) -> Option<Risk> {
        match self {
            Self::Session(session) => session.read(cx).risk_of(input, cx),
            Self::LocalShell(_) => None,
        }
    }

    /// Hands an input to what runs in the terminal.
    pub(crate) fn send(&self, input: &UserInput, cx: &mut App) {
        match self {
            Self::Session(session) => session.update(cx, |session, cx| session.send(input, cx)),
            Self::LocalShell(shell) => shell.read(cx).send(input, cx),
        }
    }

    pub(crate) fn set_shown(&self, shown: bool, window: &mut Window, cx: &mut App) {
        match self {
            Self::Session(session) => {
                session.update(cx, |session, cx| session.set_shown(shown, window, cx));
            }
            Self::LocalShell(_) => {}
        }
    }

    pub(crate) fn review(&self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Session(session) => {
                session.update(cx, |session, cx| session.review_question(window, cx));
            }
            Self::LocalShell(_) => {}
        }
    }

    pub(crate) fn lock(&self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Session(session) => session.update(cx, |session, cx| session.lock(window, cx)),
            Self::LocalShell(shell) => shell.update(cx, |shell, cx| shell.lock(cx)),
        }
    }

    pub(crate) fn unlock(&self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Session(session) => session.update(cx, |session, cx| session.unlock(window, cx)),
            Self::LocalShell(shell) => shell.update(cx, |shell, cx| shell.unlock(cx)),
        }
    }

    pub(crate) fn cancel(&self, cx: &mut App) {
        match self {
            Self::Session(session) => session.update(cx, |session, cx| session.cancel(cx)),
            Self::LocalShell(shell) => shell.read(cx).close(),
        }
    }

    /// Calls this whenever something about it changes.
    pub(crate) fn observe<V: 'static>(
        &self,
        window: &mut Window,
        cx: &mut Context<V>,
        on_change: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    ) -> Subscription {
        match self {
            Self::Session(session) => cx.observe_in(session, window, move |view, _, window, cx| {
                on_change(view, window, cx);
            }),
            Self::LocalShell(shell) => cx.observe_in(shell, window, move |view, _, window, cx| {
                on_change(view, window, cx);
            }),
        }
    }

    /// What it shows below its head.
    pub(crate) fn content(&self) -> AnyView {
        match self {
            Self::Session(session) => session.clone().into(),
            Self::LocalShell(shell) => shell.clone().into(),
        }
    }
}
