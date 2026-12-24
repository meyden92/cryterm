//! Dragging a tab, along the title bar or onto a terminal.

use cryterm_ui::tokens;
use cryterm_vault::Side;
use gpui_kit::{
    Context, Entity, EntityId, IntoElement, Pixels, Render, SharedString, Window,
    component::ActiveTheme, div, prelude::*, px,
};

use crate::WorkspaceTab;

const PREVIEW_WIDTH: Pixels = px(96.);

/// What hangs on the pointer while the user drags a tab.
pub(crate) struct TabDrag(pub Entity<WorkspaceTab>);

/// Where a dragged tab goes that is dropped on another one in the title bar.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum TabDropPlace {
    Before,
    After,
    /// Into the other one, to this side of its active terminal.
    Into {
        beside: EntityId,
        side: Side,
    },
}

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
            .text_color(cx.theme().foreground)
            .opacity(0.75)
            .child(div().truncate().child(self.0.clone()))
    }
}
