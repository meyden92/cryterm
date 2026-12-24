use gpui_kit::{
    App, ElementId, IntoElement, RenderOnce, Role, SharedString, TestSupportExt, Window,
    component::ActiveTheme, div, prelude::*, px,
};

use crate::{TruncatedText, tokens};

/// Rows of a name and its value.
#[derive(Clone, IntoElement)]
pub struct DetailList {
    id: ElementId,
    rows: Vec<(SharedString, SharedString)>,
    terminal_font: bool,
    truncated: bool,
}

impl DetailList {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            rows: Vec::new(),
            terminal_font: false,
            truncated: false,
        }
    }

    pub fn row(mut self, name: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        self.rows.push((name.into(), value.into()));
        self
    }

    /// Shows the values in the font of the terminal, which tells characters
    /// apart that look alike elsewhere.
    pub fn terminal_font(mut self) -> Self {
        self.terminal_font = true;
        self
    }

    /// Cuts off values that do not fit instead of breaking them into lines. Not
    /// for what the user has to read in full.
    pub fn truncated(mut self) -> Self {
        self.truncated = true;
        self
    }
}

impl RenderOnce for DetailList {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let font = self
            .terminal_font
            .then(|| cx.theme().mono_font_family.clone());
        let text: Vec<String> = self
            .rows
            .iter()
            .map(|(name, value)| format!("{name}: {value}"))
            .collect();
        div()
            .id(self.id)
            .test_support()
            .role(Role::Group)
            .aria_label(text.join("\n"))
            .flex()
            .flex_col()
            .gap(tokens::SPACE_XS)
            .children(
                self.rows
                    .into_iter()
                    .enumerate()
                    .map(|(index, (name, value))| {
                        div()
                            .flex()
                            .child(div().w(px(100.)).flex_shrink_0().child(name))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .when_some(font.clone(), |value, font| value.font_family(font))
                                    .child(if self.truncated {
                                        TruncatedText::new(("value", index), value)
                                            .into_any_element()
                                    } else {
                                        value.into_any_element()
                                    }),
                            )
                    }),
            )
    }
}
