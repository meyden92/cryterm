use cryterm_terminal::{TerminalView, UserInput};
use cryterm_vault::Host;
use gpui_kit::{AnyView, App, Context, Entity, EntityId, SharedString, Subscription, Window};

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

    pub(crate) fn is_production(&self, cx: &App) -> bool {
        match self {
            Self::Session(session) => session.read(cx).is_production(cx),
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
    pub(crate) fn waits(&self, cx: &App) -> bool {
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

    /// What the head shows, unlike the title that stays the same.
    pub(crate) fn heading(&self, cx: &App) -> String {
        match self {
            Self::Session(session) => session.read(cx).heading(cx),
        }
    }

    /// Whether it can still be cancelled.
    pub(crate) fn is_connecting(&self, cx: &App) -> bool {
        match self {
            Self::Session(session) => session.read(cx).is_connecting(),
        }
    }

    /// Whether a dialog above the window asks what this terminal has to know.
    pub(crate) fn is_asking(&self, cx: &App) -> bool {
        match self {
            Self::Session(session) => session.read(cx).is_asking(cx),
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

    pub(crate) fn set_shown(&self, shown: bool, window: &mut Window, cx: &mut App) {
        match self {
            Self::Session(session) => {
                session.update(cx, |session, cx| session.set_shown(shown, window, cx));
            }
        }
    }

    pub(crate) fn review(&self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Session(session) => {
                session.update(cx, |session, cx| session.review_question(window, cx));
            }
        }
    }

    pub(crate) fn lock(&self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Session(session) => session.update(cx, |session, cx| session.lock(window, cx)),
        }
    }

    pub(crate) fn unlock(&self, cx: &mut App) {
        match self {
            Self::Session(session) => session.update(cx, |session, cx| session.unlock(cx)),
        }
    }

    pub(crate) fn cancel(&self, cx: &mut App) {
        match self {
            Self::Session(session) => session.update(cx, |session, cx| session.cancel(cx)),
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
        }
    }

    /// What it shows below its head.
    pub(crate) fn content(&self) -> AnyView {
        match self {
            Self::Session(session) => session.clone().into(),
        }
    }
}
