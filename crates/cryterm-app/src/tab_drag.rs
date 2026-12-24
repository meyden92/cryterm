//! Dragging a tab, along the title bar or onto a terminal.

use cryterm_ui::tokens;
use gpui_kit::{
    Context, Entity, IntoElement, Pixels, Render, SharedString, Window, component::ActiveTheme,
    div, prelude::*, px,
};

use crate::WorkspaceTab;

const PREVIEW_WIDTH: Pixels = px(96.);

/// What hangs on the pointer while the user drags a tab.
pub(crate) struct TabDrag(pub Entity<WorkspaceTab>);

/// The name of what is dragged, below the pointer.
pub(crate) struct DragPreview(pub SharedString);

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(PREVIEW_WIDTH)
            .px(tokens::SPACE_M)
            .py(tokens::SPACE_XS)
            .border_1()
            .border_color(tokens::BORDER)
            .rounded(tokens::RADIUS_S)
            .bg(cx.theme().tokens.tab_active)
            .text_size(tokens::FONT_SIZE_M)
            .opacity(0.75)
            .child(div().truncate().child(self.0.clone()))
    }
}
