use gpui_kit::{
    AnyElement, App, BoxShadow, ClickEvent, ElementId, FocusHandle, Hsla, IntoElement, RenderOnce,
    Role, SharedString, TestSupportExt, Window, base::A11yDisabledExt, div, prelude::*, px,
};

use crate::tokens;

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Something the user can choose out of several. The element around the cards
/// has to have the role [`Role::ListBox`].
#[derive(IntoElement)]
pub struct Card {
    id: ElementId,
    label: SharedString,
    focus: FocusHandle,
    selected: bool,
    on_click: Option<ClickHandler>,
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
            id: id.into(),
            label: label.into(),
            focus: focus.clone(),
            selected: false,
            on_click: None,
            children: Vec::new(),
        }
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Also called for Enter and the space bar.
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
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
        let text = Hsla::from(tokens::TEXT);
        div()
            .id(self.id)
            .test_support()
            .role(Role::ListBoxOption)
            .aria_label(self.label)
            .aria_selected(self.selected)
            .track_focus(&self.focus)
            .min_w_0()
            .p(tokens::SPACE_M)
            .flex()
            .flex_col()
            .gap(tokens::SPACE_XS)
            .rounded(tokens::RADIUS_L)
            .border_1()
            .border_color(tokens::BORDER)
            .bg(Hsla::from(tokens::SURFACE))
            .hover(|style| style.bg(Hsla::from(tokens::HOVER)))
            .when(self.selected, |card| {
                card.border_color(text).bg(Hsla::from(tokens::RAISED))
            })
            .focus_visible(|style| {
                let ring = BoxShadow::new(px(0.), px(0.), text).spread_radius(px(2.));
                style.border_color(text).shadow(vec![ring])
            })
            .when_some(self.on_click, |card, handler| card.on_click(handler))
            .children(self.children)
            // Scrolls the card into view when the keyboard gets to it.
            .a11y_disabled(false)
    }
}
