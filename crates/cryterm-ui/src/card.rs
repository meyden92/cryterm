use gpui_kit::{
    AnyElement, App, BoxShadow, ClickEvent, ElementId, FocusHandle, Hsla, IntoElement, RenderOnce,
    SharedString, Window, div, prelude::*, px,
};

use crate::{choice::Choice, tokens};

/// Something the user can choose out of several. The element around the cards
/// has to have the role [`Role::ListBox`](gpui_kit::Role::ListBox).
#[derive(IntoElement)]
pub struct Card {
    choice: Choice,
    children: Vec<AnyElement>,
}

impl Card {
    /// The label is for assistive technologies.
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        focus: &FocusHandle,
    ) -> Self {
        Self {
            choice: Choice::new(id.into(), label.into(), focus),
            children: Vec::new(),
        }
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.choice.selected = selected;
        self
    }

    /// Also called for Enter and the space bar.
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.choice.on_click = Some(Box::new(handler));
        self
    }
}

impl ParentElement for Card {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Card {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let card = div()
            .min_w_0()
            .p(tokens::SPACE_M)
            .flex()
            .flex_col()
            .gap(tokens::SPACE_XS)
            .rounded(tokens::RADIUS_L)
            .border_color(tokens::BORDER)
            .bg(Hsla::from(tokens::SURFACE))
            .children(self.children);
        let ring = BoxShadow::new(px(0.), px(0.), Hsla::from(tokens::TEXT)).spread_radius(px(2.));
        self.choice.apply(card, ring)
    }
}
