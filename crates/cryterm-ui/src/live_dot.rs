use gpui_kit::{
    App, ElementId, Hsla, IntoElement, RenderOnce, Role, TestSupportExt, Window, div, prelude::*,
};

use crate::tokens;

/// Marks a connected Session. The name of its Host has to stand beside it.
#[derive(IntoElement)]
pub struct LiveDot {
    id: ElementId,
}

impl LiveDot {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self { id: id.into() }
    }
}

impl RenderOnce for LiveDot {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        div()
            .id(self.id)
            .test_support()
            .role(Role::Image)
            .aria_label("Live")
            .flex_shrink_0()
            .size(tokens::SPACE_S)
            .rounded_full()
            .bg(Hsla::from(tokens::LIVE))
    }
}
