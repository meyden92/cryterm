use gpui_kit::{
    App, ElementId, FontWeight, IntoElement, RenderOnce, Role, SharedString, TestSupportExt,
    Window, div, prelude::*,
};

use crate::{TruncatedText, tokens};

/// The title above a part of a view.
#[derive(IntoElement)]
pub struct SectionHeading {
    id: ElementId,
    title: SharedString,
    nested: bool,
}

impl SectionHeading {
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            nested: false,
        }
    }

    /// For a part of a section that has a heading itself.
    pub fn nested(mut self) -> Self {
        self.nested = true;
        self
    }
}

impl RenderOnce for SectionHeading {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        div()
            .id(self.id)
            .test_support()
            .role(Role::Heading)
            .aria_level(if self.nested { 2 } else { 1 })
            .aria_label(self.title.clone())
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(if self.nested {
                tokens::FONT_SIZE_M
            } else {
                tokens::FONT_SIZE_L
            })
            .when(self.nested, |heading| {
                heading.text_color(tokens::TEXT_MUTED)
            })
            .child(TruncatedText::new("title", self.title))
    }
}
