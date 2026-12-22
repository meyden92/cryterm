use gpui_kit::{
    App, ElementId, IntoElement, RenderOnce, Role, SharedString, TestSupportExt, Window,
    assets::IconName,
    component::{ActiveTheme, Icon},
    div,
    prelude::*,
};

use crate::tokens;

/// Fills a view that has nothing to show, and says why.
#[derive(IntoElement)]
pub struct EmptyState {
    id: ElementId,
    title: SharedString,
    hint: SharedString,
    icon: Option<IconName>,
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
        }
    }

    /// Shows an icon above the title. It has to be in [`crate::Assets`].
    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }
}

impl RenderOnce for EmptyState {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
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
            .children(
                self.icon
                    .map(|icon| Icon::new(icon).size(tokens::SPACE_XL).text_color(muted)),
            )
            .child(div().text_size(tokens::FONT_SIZE_XL).child(self.title))
            .child(div().text_color(muted).child(self.hint))
    }
}
