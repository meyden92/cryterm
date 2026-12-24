//! What the forms in the side panel are made of.

use cryterm_ui::{SectionHeading, tokens};
use gpui_kit::{
    Div, IntoElement, SharedString, component::scroll::ScrollableElement, div, prelude::*,
};

use crate::vault_form::named_problem;

/// The name of the main button.
pub(crate) fn save_label(is_gone: bool) -> &'static str {
    match is_gone {
        true => "Save as new",
        false => "Save",
    }
}

/// A field with its name above.
pub(crate) fn labelled(label: impl Into<SharedString>, field: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(tokens::SPACE_XS)
        .child(
            div()
                .text_size(tokens::FONT_SIZE_S)
                .text_color(tokens::TEXT_MUTED)
                .child(label.into()),
        )
        .child(field)
}

/// The whole form, whose buttons stay in reach while the fields scroll. `gone` tells
/// that what it changes does not exist any more.
pub(crate) fn panel_form(
    title: SectionHeading,
    gone: Option<&'static str>,
    fields: impl IntoIterator<Item = impl IntoElement>,
    save: impl IntoElement,
    cancel: impl IntoElement,
) -> Div {
    let fields = div()
        .size_full()
        .px(tokens::SPACE_L)
        .py(tokens::SPACE_XS)
        .flex()
        .flex_col()
        .gap(tokens::SPACE_M)
        .children(fields)
        .overflow_y_scrollbar();
    div()
        .size_full()
        .flex()
        .flex_col()
        .gap(tokens::SPACE_L)
        .child(title)
        .children(gone.map(|text| named_problem("entry-gone", text)))
        .child(
            div()
                .flex_1()
                .min_h_0()
                // As wide as the panel, so that the scrollbar covers no field and
                // the focus ring is not cut off.
                .mx(-tokens::SPACE_L)
                .child(fields),
        )
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .gap(tokens::SPACE_S)
                .child(save)
                .child(cancel),
        )
}
