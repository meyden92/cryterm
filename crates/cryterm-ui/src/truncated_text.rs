use gpui_kit::{
    App, ElementId, IntoElement, RenderOnce, Role, SharedString, TestSupportExt, Window,
    component::tooltip::Tooltip, div, prelude::*, px,
};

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
}

impl RenderOnce for TruncatedText {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let full_text = self.text.clone();
        div()
            .id(self.id)
            .test_support()
            .role(Role::Label)
            .aria_label(self.text.clone())
            .min_w_0()
            .truncate()
            .tooltip(move |window, cx| {
                let text = full_text.clone();
                Tooltip::element(move |_, _| {
                    div()
                        .id("full-text")
                        .test_support()
                        .role(Role::Tooltip)
                        .aria_label(text.clone())
                        .max_w(px(480.))
                        .child(text.clone())
                })
                .build(window, cx)
            })
            .child(self.text)
    }
}
