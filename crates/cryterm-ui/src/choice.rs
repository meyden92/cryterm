use gpui_kit::{
    App, BoxShadow, ClickEvent, Div, ElementId, FocusHandle, Hsla, IntoElement, Role, SharedString,
    TestSupportExt, Window, base::A11yDisabledExt, prelude::*, px,
};

use crate::tokens;

pub(crate) type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// The usual ring around the choice that has the keyboard.
pub(crate) fn focus_ring() -> BoxShadow {
    BoxShadow::new(px(0.), px(0.), Hsla::from(tokens::TEXT)).spread_radius(px(2.))
}

/// What everything has in common that the user can choose out of several,
/// however it looks.
pub(crate) struct Choice {
    id: ElementId,
    label: SharedString,
    focus: FocusHandle,
    pub(crate) selected: bool,
    pub(crate) on_click: Option<ClickHandler>,
}

impl Choice {
    pub(crate) fn new(id: ElementId, label: SharedString, focus: &FocusHandle) -> Self {
        Self {
            id,
            label,
            focus: focus.clone(),
            selected: false,
            on_click: None,
        }
    }

    /// Makes the element a choice. The ring shows that it has the keyboard.
    pub(crate) fn apply(self, element: Div, focus_ring: BoxShadow) -> impl IntoElement {
        let text = Hsla::from(tokens::TEXT);
        element
            .id(self.id)
            .test_support()
            .role(Role::ListBoxOption)
            .aria_label(self.label)
            .aria_selected(self.selected)
            .track_focus(&self.focus)
            .border_1()
            .hover(|style| style.bg(Hsla::from(tokens::HOVER)))
            .when(self.selected, |element| {
                element.border_color(text).bg(Hsla::from(tokens::RAISED))
            })
            .focus_visible(|style| style.border_color(text).shadow(vec![focus_ring]))
            .when_some(self.on_click, |element, handler| element.on_click(handler))
            // Scrolls it into view when the keyboard gets to it.
            .a11y_disabled(false)
    }
}
