use gpui_kit::{
    App, ElementId, Hsla, IntoElement, RenderOnce, Role, TestSupportExt, Window, assets::IconName,
    component::Icon, div, prelude::*,
};

use crate::{TruncatedText, tokens};

/// Marks an entry on which two devices disagree. Its name has to stand beside it.
#[derive(IntoElement)]
pub struct ConflictMark {
    id: ElementId,
}

impl ConflictMark {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self { id: id.into() }
    }
}

impl RenderOnce for ConflictMark {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        div()
            .id(self.id)
            .test_support()
            .role(Role::Image)
            .aria_label("Conflict")
            .flex_shrink_0()
            .tooltip(TruncatedText::tooltip(
                "conflict-hint",
                "Two devices have changed this differently.".into(),
            ))
            .child(
                Icon::new(IconName::GitMerge)
                    .size(tokens::FONT_SIZE_M)
                    .text_color(Hsla::from(tokens::CONFLICT)),
            )
    }
}
