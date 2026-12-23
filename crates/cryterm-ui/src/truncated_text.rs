use gpui_kit::{
    AnyView, App, ElementId, IntoElement, RenderOnce, Role, SharedString, TestSupportExt, Window,
    component::tooltip::Tooltip, div, prelude::*,
};

use crate::tokens;

/// One line of text that is cut off where its space ends. A tooltip shows it in
/// full.
#[derive(IntoElement)]
pub struct TruncatedText {
    id: ElementId,
    text: SharedString,
}

impl TruncatedText {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
        }
    }

    /// The tooltip with the full text, for components that cut off a text
    /// themselves.
    pub fn tooltip(
        id: &'static str,
        text: SharedString,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView {
        move |window, cx| {
            let text = text.clone();
            Tooltip::element(move |_, _| {
                div()
                    .id(id)
                    .test_support()
                    .role(Role::Tooltip)
                    .aria_label(text.clone())
                    .max_w(tokens::TOOLTIP_MAX_WIDTH)
                    .child(text.clone())
            })
            .build(window, cx)
        }
    }
}

impl RenderOnce for TruncatedText {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        div()
            .id(self.id)
            .test_support()
            .role(Role::Label)
            .aria_label(self.text.clone())
            .min_w_0()
            .truncate()
            .tooltip(Self::tooltip("full-text", self.text.clone()))
            .child(self.text)
    }
}
