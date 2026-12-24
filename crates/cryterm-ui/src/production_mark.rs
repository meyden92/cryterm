use gpui_kit::{
    App, ElementId, FontWeight, Hsla, IntoElement, RenderOnce, Role, TestSupportExt, Window, div,
    prelude::*,
};

use crate::{TruncatedText, tokens};

/// Marks a Host on which a mistake is expensive. It keeps its width, so the name
/// beside it has to give way.
#[derive(IntoElement)]
pub struct ProductionMark {
    id: ElementId,
    is_short: bool,
}

impl ProductionMark {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            is_short: false,
        }
    }

    /// For narrow places, with the whole word as the tooltip.
    pub fn short(mut self) -> Self {
        self.is_short = true;
        self
    }
}

impl RenderOnce for ProductionMark {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let mark = div()
            .id(self.id)
            .test_support()
            .role(Role::Label)
            .aria_label("Production")
            .flex_shrink_0()
            .px(tokens::SPACE_XS)
            .rounded(tokens::RADIUS_S)
            .border_1()
            .border_color(tokens::DANGER)
            .text_size(tokens::FONT_SIZE_S)
            .font_weight(FontWeight::MEDIUM)
            .text_color(Hsla::from(tokens::DANGER));
        match self.is_short {
            true => mark
                .child("Prod")
                .tooltip(TruncatedText::tooltip("production", "Production".into())),
            false => mark.child("Production"),
        }
    }
}
