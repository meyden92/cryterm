use gpui_kit::{
    AnyElement, App, ElementId, Hsla, IntoElement, RenderOnce, Role, SharedString, TestSupportExt,
    Window,
    assets::IconName,
    component::{Icon, progress::Progress},
    div,
    prelude::*,
};

use crate::{ProductionMark, TruncatedText, tokens};

/// Something that is copied or was, with its progress and with buttons as its children. The
/// element around the rows has to have the role [`Role::List`].
#[derive(IntoElement)]
pub struct TransferRow {
    id: ElementId,
    icon: IconName,
    title: SharedString,
    places: SharedString,
    status: SharedString,
    is_problem: bool,
    /// From 0 to 1.
    progress: Option<f32>,
    is_production: bool,
    buttons: Vec<AnyElement>,
    details: Option<AnyElement>,
}

impl TransferRow {
    /// `places` tells from where to where, `status` how far it is.
    pub fn new(
        id: impl Into<ElementId>,
        icon: IconName,
        title: impl Into<SharedString>,
        places: impl Into<SharedString>,
        status: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            icon,
            title: title.into(),
            places: places.into(),
            status: status.into(),
            is_problem: false,
            progress: None,
            is_production: false,
            buttons: Vec::new(),
            details: None,
        }
    }

    /// Lets the status stand out.
    pub fn problem(mut self, is_problem: bool) -> Self {
        self.is_problem = is_problem;
        self
    }

    /// Shows a bar for a part between 0 and 1.
    pub fn progress(mut self, part: f32) -> Self {
        self.progress = Some(part);
        self
    }

    /// Marks the target.
    pub fn production(mut self, is_production: bool) -> Self {
        self.is_production = is_production;
        self
    }

    /// Shows something below the row.
    pub fn details(mut self, details: impl IntoElement) -> Self {
        self.details = Some(details.into_any_element());
        self
    }
}

impl ParentElement for TransferRow {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.buttons.extend(elements);
    }
}

impl RenderOnce for TransferRow {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let label = format!("{}, {}, {}", self.title, self.places, self.status);
        let texts = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(tokens::SPACE_S)
                    .child(TruncatedText::new("title", self.title.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(tokens::TEXT_MUTED)
                            .child(TruncatedText::new("places", self.places)),
                    )
                    .when(self.is_production, |line| {
                        line.child(ProductionMark::new("production").short())
                    }),
            )
            .children(self.progress.map(|part| {
                Progress::new("progress")
                    .value(part.clamp(0., 1.) * 100.)
                    .accessibility_label(self.title)
                    .h(tokens::SPACE_XS)
                    .my(tokens::SPACE_XS)
            }))
            .child(
                div()
                    .text_size(tokens::FONT_SIZE_S)
                    .text_color(Hsla::from(match self.is_problem {
                        true => tokens::DANGER,
                        false => tokens::TEXT_MUTED,
                    }))
                    .child(TruncatedText::new("status", self.status)),
            );
        div()
            .id(self.id)
            .test_support()
            .role(Role::ListItem)
            .aria_label(label)
            .w_full()
            .p(tokens::SPACE_S)
            .flex()
            .flex_col()
            .gap(tokens::SPACE_XS)
            .text_size(tokens::FONT_SIZE_M)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(tokens::SPACE_S)
                    .child(
                        Icon::new(self.icon)
                            .flex_shrink_0()
                            .size(tokens::FONT_SIZE_L)
                            .text_color(tokens::TEXT_MUTED),
                    )
                    .child(texts)
                    .children(self.buttons),
            )
            .children(self.details)
    }
}
