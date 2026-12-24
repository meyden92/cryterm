//! The bar that holds back what is risky for a production Host until the user has
//! confirmed it.

use std::{rc::Rc, time::Instant};

use cryterm_ui::{ProductionMark, tokens};
use gpui_kit::{
    App, Context, FocusHandle, Hsla, IntoElement, KeyBinding, KeyDownEvent, KeyUpEvent, Modifiers,
    OperatingSystem, Render, Role, SharedString, TestSupportExt, Window, actions,
    component::{ActiveTheme, Sizable, button::Button, kbd::Kbd},
    div,
    prelude::*,
};

use crate::{app_window::leave_keyboard, key_requests::is_new, risky_input::Risk};

actions!(
    cryterm,
    [
        /// Does what a bar has asked about.
        ConfirmRisky
    ]
);

/// For whatever [`ConfirmRisky`] answers.
pub(crate) const KEY_CONTEXT: &str = "RiskyInput";

pub(crate) fn init(cx: &mut App) {
    let keys = match cx.platform_info().os {
        OperatingSystem::Mac => "cmd-enter",
        _ => "ctrl-enter",
    };
    // A text field in there has the same keys for something else.
    let in_field = format!("{KEY_CONTEXT} > Input");
    cx.bind_keys([
        KeyBinding::new(keys, ConfirmRisky, Some(KEY_CONTEXT)),
        KeyBinding::new(keys, ConfirmRisky, Some(&in_field)),
    ]);
}

/// What the user has decided.
pub(crate) struct Answer {
    pub is_yes: bool,
    /// The key with which they did. It is still down.
    pub key: Option<&'static str>,
}

type OnAnswer = Rc<dyn Fn(Answer, &mut Window, &mut App)>;

/// What a bar asks about, with the names of the production Hosts that it is about.
pub(crate) enum RiskQuestion {
    Input(Risk, Vec<SharedString>),
    /// Whether they take part in a Broadcast.
    Broadcast(Vec<SharedString>),
}

/// Asks above a terminal or all of them. It has the keyboard, because the user is typing,
/// and lets no key through to the terminal.
pub(crate) struct RiskBar {
    question: RiskQuestion,
    on_answer: OnAnswer,
    focus: FocusHandle,
    since: Instant,
    /// The Enter that this is about is still down. Repeated together with Ctrl, it
    /// would confirm itself.
    enter_is_down: bool,
}

impl RiskBar {
    /// Takes the keyboard. `on_answer` has to take the bar away.
    pub fn new(
        question: RiskQuestion,
        enter_is_down: bool,
        on_answer: impl Fn(Answer, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            question,
            on_answer: Rc::new(on_answer),
            focus,
            since: cx.background_executor().now(),
            enter_is_down,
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
        let (title, shown, more_lines, rule, discard_label, confirm_label) = match &self.question {
            RiskQuestion::Input(risk, hosts) => {
                let hosts = hosts.join(", ");
                (
                    format!("Send this to {hosts}?"),
                    risk.shown.as_slice(),
                    risk.more_lines,
                    risk.rule.clone(),
                    "Discard",
                    format!("Run on {hosts}"),
                )
            }
            RiskQuestion::Broadcast(hosts) => {
                let title = match hosts.len() {
                    1 => "Broadcast to 1 production host?".to_owned(),
                    count => format!("Broadcast to {count} production hosts?"),
                };
                let rule = "All that you type goes to them as well.".into();
                (
                    title,
                    hosts.as_slice(),
                    0,
                    rule,
                    "Cancel",
                    "Broadcast".to_owned(),
                )
            }
        };
        let more = match more_lines {
            0 => None,
            1 => Some("and 1 more line".to_owned()),
            count => Some(format!("and {count} more lines")),
        };
        let mut label = vec!["Production".to_owned(), title.clone()];
        label.extend(shown.iter().map(|line| line.to_string()));
        label.extend(more.clone());
        label.push(rule.to_string());
        let answer = |is_yes, key| {
            let on_answer = self.on_answer.clone();
            move |window: &mut Window, cx: &mut App| on_answer(Answer { is_yes, key }, window, cx)
        };
        let (confirm, discard) = (answer(true, None), answer(false, None));
        let (confirm_by_key, escape) = (answer(true, Some("enter")), answer(false, Some("escape")));
        let enter_is_down = self.enter_is_down;
        let since = self.since;
        let lines = shown.iter().map(|line| {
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
            .capture_key_up(cx.listener(|bar, event: &KeyUpEvent, _, cx| {
                if event.keystroke.key == "enter" {
                    bar.enter_is_down = false;
                    cx.notify();
                }
            }))
            .on_action({
                let confirm = confirm_by_key.clone();
                move |_: &ConfirmRisky, window, cx| match enter_is_down {
                    true => cx.propagate(),
                    false => confirm(window, cx),
                }
            })
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if key.key == "escape" && !key.modifiers.modified() {
                    cx.stop_propagation();
                    escape(window, cx);
                }
                // What the action has left. macOS does not tell that Enter is let go while
                // Cmd is down, but which keys are repeated.
                if key.key == "enter"
                    && key.modifiers == Modifiers::command()
                    && !event.is_held
                    && cx.platform_info().os == OperatingSystem::Mac
                {
                    cx.stop_propagation();
                    confirm_by_key(window, cx);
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
                    .child(rule),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(tokens::SPACE_S)
                    .child(
                        Button::new("discard-risky")
                            .small()
                            .label(discard_label)
                            .on_click(move |_, window, cx| discard(window, cx)),
                    )
                    .child(
                        Button::new("run-risky")
                            .small()
                            .label(confirm_label)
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
