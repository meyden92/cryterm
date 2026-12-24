//! How the command of a Snippet is shown.

use cryterm_ui::{TruncatedText, tokens};
use gpui_kit::{
    App, IntoElement, Pixels, Role, ScrollHandle, SharedString, TestSupportExt, Window,
    base::SelectableText,
    component::{ActiveTheme, ThemeStyled, scroll::ScrollableElement},
    div,
    prelude::*,
};

use crate::side_panel::scroll_by_key;

/// How much of a line is shown at most. No row has room for more, and the tooltip with
/// the whole line has to fit into the window.
const FIRST_LINE_MAX_LENGTH: usize = 300;

/// The first line, cut off where the space ends, and how many follow.
pub(crate) fn command_in_one_line(command: &str, cx: &App) -> impl IntoElement + use<> {
    let mut lines = command.lines();
    let first = lines.next().unwrap_or_default();
    let mut shown: String = first.chars().take(FIRST_LINE_MAX_LENGTH).collect();
    if shown.len() < first.len() {
        shown.push('…');
    }
    let more = match lines.count() {
        0 => None,
        1 => Some("+1 line".to_owned()),
        more => Some(format!("+{more} lines")),
    };
    let more = more.map(|text| {
        div()
            .id("more-lines")
            .test_support()
            .role(Role::Label)
            .aria_label(text.clone())
            .flex_shrink_0()
            .text_size(tokens::FONT_SIZE_S)
            .child(text)
    });
    div()
        .min_w_0()
        .flex()
        .items_center()
        .gap(tokens::SPACE_S)
        .text_color(tokens::TEXT_MUTED)
        .child(
            div()
                .min_w_0()
                .font_family(cx.theme().mono_font_family.clone())
                .child(TruncatedText::new("command", shown)),
        )
        .children(more)
}

/// Which part of a command shows at first if the box is too low for all of it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FirstShown {
    Start,
    End,
}

/// The whole command in a box that is never higher than this. Takes the keyboard, so that
/// what is selected can be copied, and the arrow keys scroll through it. `key` belongs to
/// the shown Snippet, so that every other one begins anew.
pub(crate) fn whole_command(
    id: &'static str,
    key: &str,
    command: &str,
    max_height: Pixels,
    first_shown: FirstShown,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let command = SharedString::from(command.to_owned());
    let state =
        window.use_keyed_state(SharedString::from(format!("command {key}")), cx, |_, cx| {
            let scroll = ScrollHandle::new();
            if first_shown == FirstShown::End {
                scroll.scroll_to_bottom();
            }
            (cx.focus_handle().tab_stop(true), scroll)
        });
    let (focus, scroll) = state.read(cx).clone();
    let is_focused = focus.is_focused(window);
    let text = div()
        .id("command-scroll")
        .max_h(max_height)
        .overflow_y_scroll()
        .track_scroll(&scroll)
        .px(tokens::SPACE_S)
        .py(tokens::SPACE_XS)
        .child(
            div()
                .id("command-text")
                .test_support()
                .child(SelectableText::new(
                    SharedString::from(format!("command text {key}")),
                    command.clone(),
                )),
        );
    div()
        .id(id)
        .test_support()
        .role(Role::Label)
        .aria_label(command)
        .relative()
        .rounded(tokens::RADIUS_S)
        .border_1()
        .border_color(tokens::BORDER)
        .font_family(cx.theme().mono_font_family.clone())
        .track_focus(&focus)
        .when(is_focused, |command| command.focus_ring_style(window, cx))
        .on_key_down({
            let scroll = scroll.clone();
            move |event, window, cx| scroll_by_key(&scroll, event, window, cx)
        })
        .child(text)
        .vertical_scrollbar(&scroll)
}
