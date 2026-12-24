use gpui_kit::{
    AnyElement, App, ClickEvent, Div, ElementId, FocusHandle, FontWeight, IntoElement, MouseButton,
    Pixels, RenderOnce, Role, SharedString, TestSupportExt, Window, div, prelude::*, px,
};

use crate::{
    TruncatedText,
    choice::{Choice, focus_ring},
    tokens,
};

/// A column of a list. The header and all rows of a list take the same columns,
/// so that these stay aligned.
#[derive(Clone, Copy)]
pub struct ListColumn {
    pub title: &'static str,
    /// How much of the width it gets, in proportion to the other columns.
    pub share: f32,
}

/// The titles above the rows of a list.
#[derive(IntoElement)]
pub struct ListHeader {
    columns: &'static [ListColumn],
    actions_width: Option<Pixels>,
}

impl ListHeader {
    pub fn new(columns: &'static [ListColumn]) -> Self {
        Self {
            columns,
            actions_width: None,
        }
    }

    /// Leaves room at the end if all rows have actions of this width.
    pub fn actions_width(mut self, width: Pixels) -> Self {
        self.actions_width = Some(width);
        self
    }
}

impl RenderOnce for ListHeader {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let titles = self.columns.iter().map(|column| {
            div()
                .id(column.title)
                .test_support()
                .role(Role::ColumnHeader)
                .aria_label(column.title)
                .child(TruncatedText::new("title", column.title))
                .into_any_element()
        });
        row(self.columns, titles)
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .text_size(tokens::FONT_SIZE_S)
            .font_weight(FontWeight::MEDIUM)
            .text_color(tokens::TEXT_MUTED)
            .children(
                self.actions_width
                    .map(|width| div().flex_shrink_0().w(width)),
            )
    }
}

/// One of the rows, of which the user can choose one. Its children are the
/// cells, one for every column. The element around the rows has to have the role
/// [`Role::ListBox`].
#[derive(IntoElement)]
pub struct ListRow {
    choice: Choice,
    columns: &'static [ListColumn],
    cells: Vec<AnyElement>,
    actions: Option<AnyElement>,
}

impl ListRow {
    /// The label is for assistive technologies.
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        focus: &FocusHandle,
        columns: &'static [ListColumn],
    ) -> Self {
        Self {
            choice: Choice::new(id.into(), label.into(), focus),
            columns,
            cells: Vec::new(),
            actions: None,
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

    /// At the end of the row, such as a button with a menu. Using them is no click on the
    /// row.
    pub fn actions(mut self, actions: impl IntoElement) -> Self {
        self.actions = Some(actions.into_any_element());
        self
    }
}

impl ParentElement for ListRow {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.cells.extend(elements);
    }
}

impl RenderOnce for ListRow {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let row = row(self.columns, self.cells)
            .rounded(tokens::RADIUS_S)
            .border_color(gpui_kit::transparent_black())
            .text_size(tokens::FONT_SIZE_M)
            .children(self.actions.map(|actions| {
                div()
                    .flex_shrink_0()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(actions)
            }));
        // Inside, because the next row would cover it.
        let ring = focus_ring().inset();
        self.choice.apply(row, ring)
    }
}

fn row(columns: &[ListColumn], cells: impl IntoIterator<Item = AnyElement>) -> Div {
    let cells = columns.iter().zip(cells).map(|(column, cell)| {
        div()
            .flex_grow(column.share)
            .flex_basis(px(0.))
            .min_w_0()
            .child(cell)
    });
    div()
        .h(tokens::LIST_ROW_HEIGHT)
        .flex_shrink_0()
        .px(tokens::SPACE_S)
        .flex()
        .items_center()
        .gap(tokens::SPACE_S)
        .children(cells)
}
