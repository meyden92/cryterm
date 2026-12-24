//! The bar that holds back a risky input until the user has confirmed it.

use std::{rc::Rc, time::Instant};

use cryterm_ui::{ProductionMark, tokens};
use gpui_kit::{
    App, Context, FocusHandle, Hsla, IntoElement, KeyBinding, KeyDownEvent, OperatingSystem,
    Render, Role, SharedString, TestSupportExt, Window, actions,
    component::{ActiveTheme, Sizable, button::Button, kbd::Kbd},
    div,
    prelude::*,
};

use crate::{app_window::leave_keyboard, key_requests::is_new, risky_input::Risk};

actions!(
    cryterm,
    [
        /// Sends what a bar has asked about.
        ConfirmRisky
    ]
);

const KEY_CONTEXT: &str = "RiskBar";

pub(crate) fn init(cx: &mut App) {
    let keys = match cx.platform_info().os {
        OperatingSystem::Mac => "cmd-enter",
        _ => "ctrl-enter",
    };
    cx.bind_keys([KeyBinding::new(keys, ConfirmRisky, Some(KEY_CONTEXT))]);
}

type OnAnswer = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// Asks above a terminal. It has the keyboard, because the user is typing, and lets no
/// key through to the terminal.
pub(crate) struct RiskBar {
    risk: Risk,
    /// The Hosts that would get the input.
    hosts: Vec<SharedString>,
    on_answer: OnAnswer,
    focus: FocusHandle,
    since: Instant,
}

impl RiskBar {
    /// Takes the keyboard. `on_answer` gets whether to send the input, and has to take the
    /// bar away.
    pub fn new(
        risk: Risk,
        hosts: Vec<SharedString>,
        on_answer: impl Fn(bool, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            risk,
            hosts,
            on_answer: Rc::new(on_answer),
            focus,
            since: cx.background_executor().now(),
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }
}

impl Render for RiskBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hosts = self.hosts.join(", ");
        let title = format!("Send this to {hosts}?");
        let more = match self.risk.more_lines {
            0 => None,
            1 => Some("and 1 more line".to_owned()),
            count => Some(format!("and {count} more lines")),
        };
        let mut label = vec!["Production".to_owned(), title.clone()];
        label.extend(self.risk.shown.iter().map(|line| line.to_string()));
        label.extend(more.clone());
        label.push(self.risk.rule.to_string());
        let answer = |confirmed| {
            let on_answer = self.on_answer.clone();
            move |window: &mut Window, cx: &mut App| on_answer(confirmed, window, cx)
        };
        let (confirm, discard, escape) = (answer(true), answer(false), answer(false));
        let confirm_by_key = confirm.clone();
        let since = self.since;
        let lines = self.risk.shown.iter().map(|line| {
            let line = line.clone();
            div().line_clamp(3).child(line)
        });
        div()
            .id("risky-input")
            .test_support()
            .track_focus(&self.focus)
            .key_context(KEY_CONTEXT)
            .role(Role::Alert)
            .aria_label(label.join("\n"))
            .on_action(move |_: &ConfirmRisky, window, cx| confirm_by_key(window, cx))
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    escape(window, cx);
                }
            })
            .occlude()
            .capture_any_mouse_down(move |event, window, cx| {
                leave_keyboard(event, window, cx);
                if is_new(since, cx) {
                    // The buttons do not get to know of the press.
                    cx.stop_propagation();
                }
            })
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_S)
            .p(tokens::SPACE_S)
            .bg(Hsla::from(tokens::RAISED))
            .border_b_1()
            .border_color(tokens::DANGER)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(tokens::SPACE_S)
                    .child(ProductionMark::new("production"))
                    .child(div().min_w_0().child(title)),
            )
            .child(
                div()
                    .font_family(cx.theme().mono_font_family.clone())
                    .children(lines)
                    .children(more),
            )
            .child(
                div()
                    .text_size(tokens::FONT_SIZE_S)
                    .text_color(tokens::TEXT_MUTED)
                    .child(self.risk.rule.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(tokens::SPACE_S)
                    .child(
                        Button::new("discard-risky")
                            .small()
                            .label("Discard")
                            .on_click(move |_, window, cx| discard(window, cx)),
                    )
                    .child(
                        Button::new("run-risky")
                            .small()
                            .label(format!("Run on {hosts}"))
                            .on_click(move |_, window, cx| confirm(window, cx)),
                    )
                    .children(Kbd::binding_for_action(
                        &ConfirmRisky,
                        Some(KEY_CONTEXT),
                        window,
                    )),
            )
    }
}
