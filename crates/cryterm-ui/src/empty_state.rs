use gpui_kit::{
    AnyElement, App, ElementId, IntoElement, RenderOnce, Role, SharedString, TestSupportExt,
    Window, assets::IconName, component::Icon, div, prelude::*,
};

use crate::tokens;

/// Fills a view that has nothing to show, and says why.
#[derive(IntoElement)]
pub struct EmptyState {
    id: ElementId,
    title: SharedString,
    hint: SharedString,
    icon: Option<IconName>,
    action: Option<AnyElement>,
}

impl EmptyState {
    pub fn new(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        hint: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            hint: hint.into(),
            icon: None,
            action: None,
        }
    }

    /// Shows an icon above the title. It has to be in [`crate::Assets`].
    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Shows below the hint what the user can do about it.
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.action = Some(action.into_any_element());
        self
    }
}

impl RenderOnce for EmptyState {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        div()
            .id(self.id)
            .test_support()
            .role(Role::Status)
            .aria_label(self.title.clone())
            .aria_description(self.hint.clone())
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(tokens::SPACE_S)
            .children(self.icon.map(|icon| {
                Icon::new(icon)
                    .size(tokens::SPACE_XL)
                    .text_color(tokens::TEXT_MUTED)
            }))
            .child(div().text_size(tokens::FONT_SIZE_XL).child(self.title))
            .child(div().text_color(tokens::TEXT_MUTED).child(self.hint))
            .children(self.action)
    }
}
