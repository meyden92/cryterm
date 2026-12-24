use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, FocusHandle, Hsla, IntoElement, MouseButton,
    RenderOnce, Role, ScrollHandle, SharedString, TestSupportExt, Window, div, prelude::*,
};

use crate::{
    LiveDot, ProductionMark, TruncatedText,
    choice::{Choice, ClickHandler, focus_ring},
    tokens,
};

/// The terminals of a Workspace below each other, of which one is shown beside it. It
/// scrolls on its own and shows no pictures.
#[derive(IntoElement)]
pub struct TerminalList {
    scroll: ScrollHandle,
    rows: Vec<TerminalRow>,
}

impl TerminalList {
    pub fn new(scroll: &ScrollHandle, rows: impl IntoIterator<Item = TerminalRow>) -> Self {
        Self {
            scroll: scroll.clone(),
            rows: rows.into_iter().collect(),
        }
    }
}

impl RenderOnce for TerminalList {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        div()
            .id("terminal-list")
            .test_support()
            .role(Role::ListBox)
            .aria_label("Terminals")
            .size_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .children(self.rows)
    }
}

#[derive(IntoElement)]
pub struct TerminalRow {
    id: ElementId,
    name: SharedString,
    state: SharedString,
    focus: FocusHandle,
    is_selected: bool,
    is_live: bool,
    needs_answer: bool,
    is_production: bool,
    mark: Option<AnyElement>,
    on_click: Option<ClickHandler>,
}

impl TerminalRow {
    pub fn new(
        id: impl Into<ElementId>,
        name: impl Into<SharedString>,
        state: impl Into<SharedString>,
        focus: &FocusHandle,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            state: state.into(),
            focus: focus.clone(),
            is_selected: false,
            is_live: false,
            needs_answer: false,
            is_production: false,
            mark: None,
            on_click: None,
        }
    }

    pub fn selected(mut self, is_selected: bool) -> Self {
        self.is_selected = is_selected;
        self
    }

    pub fn live(mut self, is_live: bool) -> Self {
        self.is_live = is_live;
        self
    }

    pub fn needs_answer(mut self, needs_answer: bool) -> Self {
        self.needs_answer = needs_answer;
        self
    }

    pub fn production(mut self, is_production: bool) -> Self {
        self.is_production = is_production;
        self
    }

    /// At the end of the row, such as a small button. Using it is no click on the row.
    pub fn mark(mut self, mark: impl IntoElement) -> Self {
        self.mark = Some(mark.into_any_element());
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

impl RenderOnce for TerminalRow {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let mut label = self.name.to_string();
        if self.is_production {
            label.push_str(", production");
        }
        label.push_str(&format!(", {}", self.state));
        if self.needs_answer {
            label.push_str(", needs an answer");
        }
        let mut choice = Choice::new(self.id, label.into(), &self.focus);
        choice.selected = self.is_selected;
        choice.on_click = self.on_click;

        let dot = div().flex_shrink_0().size(tokens::SPACE_S).rounded_full();
        let dot = match (self.needs_answer, self.is_live) {
            (true, _) => dot.bg(Hsla::from(tokens::TEXT)).into_any_element(),
            (false, true) => LiveDot::new("live").into_any_element(),
            (false, false) => dot
                .border_1()
                .border_color(Hsla::from(tokens::TEXT_MUTED))
                .into_any_element(),
        };
        let text = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .text_size(tokens::FONT_SIZE_M)
                    .line_height(tokens::FONT_SIZE_L)
                    .child(TruncatedText::new("name", self.name)),
            )
            .child(
                div()
                    .text_size(tokens::FONT_SIZE_S)
                    .line_height(tokens::FONT_SIZE_L)
                    .text_color(tokens::TEXT_MUTED)
                    .child(TruncatedText::new("state", self.state)),
            );
        let row = div()
            .h(tokens::LIST_ROW_HEIGHT)
            .flex_shrink_0()
            .px(tokens::SPACE_S)
            .flex()
            .items_center()
            .gap(tokens::SPACE_S)
            .rounded(tokens::RADIUS_S)
            .border_color(gpui_kit::transparent_black())
            // A press leaves the keyboard where it is. Only a click shows a terminal.
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .child(dot)
            .child(text)
            .when(self.is_production, |row| {
                row.child(ProductionMark::new("production").short())
            })
            .children(self.mark.map(|mark| {
                div()
                    .flex_shrink_0()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(mark)
            }));
        // Inside, because the next row would cover it.
        choice.apply(row, focus_ring().inset())
    }
}
