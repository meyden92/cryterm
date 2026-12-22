use gpui_kit::{
    Context, IntoElement, Render, Role, TestSupportExt, Window, component::ActiveTheme, div,
    prelude::*,
};

/// The content of CryTerm's main window.
pub struct AppWindow;

impl AppWindow {
    pub fn new(_window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self
    }
}

impl Render for AppWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
    }
}
