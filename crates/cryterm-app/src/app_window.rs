use cryterm_ui::EmptyState;
use gpui_kit::{Context, Entity, IntoElement, Render, Window, assets::IconName, prelude::*};

use crate::{LaunchTarget, SessionTab};

/// The content of CryTerm's main window.
pub struct AppWindow {
    session_tab: Option<Entity<SessionTab>>,
}

impl AppWindow {
    /// Connects to the target, or shows that there is none.
    pub fn new(target: Option<LaunchTarget>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            session_tab: target.map(|target| cx.new(|cx| SessionTab::new(target, window, cx))),
        }
    }

    pub fn session_tab(&self) -> Option<&Entity<SessionTab>> {
        self.session_tab.as_ref()
    }
}

impl Render for AppWindow {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        match &self.session_tab {
            Some(tab) => tab.clone().into_any_element(),
            None => EmptyState::new(
                "empty-state",
                "No host selected",
                "Start CryTerm with --host, --user and --identity.",
            )
            .icon(IconName::Server)
            .into_any_element(),
        }
    }
}
