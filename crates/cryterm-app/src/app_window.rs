use gpui_kit::{
    AnyElement, Context, Entity, IntoElement, Render, Role, TestSupportExt, Window,
    component::ActiveTheme, div, prelude::*,
};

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

    fn render_empty_state(cx: &mut Context<Self>) -> AnyElement {
        let title = "No host selected";
        let hint = "Start CryTerm with --host, --user and --identity.";
        div()
            .id("empty-state")
            .test_support()
            .role(Role::Status)
            .aria_label(title)
            .aria_description(hint)
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .child(div().text_lg().child(title))
            .child(div().text_color(cx.theme().muted_foreground).child(hint))
            .into_any_element()
    }
}

impl Render for AppWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.session_tab {
            Some(tab) => tab.clone().into_any_element(),
            None => Self::render_empty_state(cx),
        }
    }
}
