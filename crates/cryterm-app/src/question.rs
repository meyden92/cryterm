//! Dialogs in which the user confirms something.

use std::rc::Rc;

use cryterm_ui::{DetailList, ProductionMark};
use gpui_kit::{
    App, Entity, SharedString, Window,
    component::{
        WindowExt,
        button::{Button, ButtonVariants},
        dialog::{DialogEntrance, DialogFooter, DialogId},
    },
    div,
    prelude::*,
};

use crate::{Sessions, file_texts::count, first_click::first_click};

pub(crate) struct Question<Yes = fn() -> Button> {
    pub title: SharedString,
    pub description: SharedString,
    /// Whether it is about a production Host.
    pub is_production: bool,
    pub details: Option<DetailList>,
    /// Makes the main button.
    pub yes: Yes,
}

/// The usual main button.
pub(crate) fn answer(label: impl Into<SharedString>) -> Button {
    Button::new("answer-yes").primary().label(label)
}

/// The title of the question before this ends, and what the main button says. Takes how
/// many of everything go on, with the name of a single one: what is closed and what is
/// stopped.
pub(crate) fn to_close(
    closed: &[(usize, &str)],
    stopped: &[(usize, &str)],
) -> Option<(String, String)> {
    let [closed, stopped] = [closed, stopped].map(|running| {
        let running = running.iter().filter(|(count, _)| *count > 0);
        running.collect::<Vec<_>>()
    });
    let answer = match (closed.as_slice(), stopped.as_slice()) {
        ([(_, name)], []) => format!("Close {name}s"),
        ([], [(_, name)]) => format!("Stop {name}s"),
        ([], _) => "Stop all".to_owned(),
        (_, []) => "Close all".to_owned(),
        _ => "Close and stop all".to_owned(),
    };
    let title = match (list(&closed), list(&stopped)) {
        (None, None) => return None,
        (Some(closed), None) => format!("Close {closed}?"),
        (None, Some(stopped)) => format!("Stop {stopped}?"),
        (Some(names), Some(stopped)) => {
            let comma = if closed.len() > 1 { "," } else { "" };
            format!("Close {names}{comma} and stop {stopped}?")
        }
    };
    Some((title, answer))
}

/// Such as "1 session and 2 local shells".
fn list(running: &[&(usize, &str)]) -> Option<String> {
    let names = running.iter().map(|(number, name)| count(*number, name));
    let names: Vec<_> = names.collect();
    let (last, others) = names.split_last()?;
    Some(match others {
        [] => last.clone(),
        _ => format!("{} and {last}", others.join(", ")),
    })
}

type OnAnswer = Rc<dyn Fn(&mut Window, &mut App)>;

/// Another answer than yes and "Cancel".
#[derive(Clone)]
pub(crate) struct Alternative<Make = fn() -> Button> {
    pub button: Make,
    pub on_click: OnAnswer,
}

/// Asks the question. Only the main button means yes.
pub(crate) fn ask(
    question: Question<impl Fn() -> Button + 'static>,
    on_yes: impl Fn(&mut Window, &mut App) + Clone + 'static,
    sessions: Entity<Sessions>,
    window: &mut Window,
    cx: &mut App,
) {
    ask_with_alternative(question, None::<Alternative>, on_yes, sessions, window, cx);
}

/// The same with a button between "Cancel" and the main one.
pub(crate) fn ask_with_alternative(
    question: Question<impl Fn() -> Button + 'static>,
    alternative: Option<Alternative<impl Fn() -> Button + Clone + 'static>>,
    on_yes: impl Fn(&mut Window, &mut App) + Clone + 'static,
    sessions: Entity<Sessions>,
    window: &mut Window,
    cx: &mut App,
) {
    open(
        question,
        alternative,
        on_yes,
        |_, _| {},
        sessions,
        window,
        cx,
    );
}

/// The same for whoever has to know that the user has decided against it.
pub(crate) fn open(
    question: Question<impl Fn() -> Button + 'static>,
    alternative: Option<Alternative<impl Fn() -> Button + Clone + 'static>>,
    on_yes: impl Fn(&mut Window, &mut App) + Clone + 'static,
    on_no: impl Fn(&mut Window, &mut App) + Clone + 'static,
    sessions: Entity<Sessions>,
    window: &mut Window,
    cx: &mut App,
) -> DialogId {
    // Whatever closes it lies in this dialog, so it is the topmost one.
    let close = move |window: &mut Window, cx: &mut App| {
        window.close_dialog(cx);
        sessions.update(cx, |sessions, cx| sessions.review_questions(window, cx));
    };
    window.open_alert_dialog(cx, move |alert, _, _| {
        let no = || {
            let (close, on_no) = (close.clone(), on_no.clone());
            move |window: &mut Window, cx: &mut App| {
                close(window, cx);
                on_no(window, cx);
            }
        };
        let (enter, escape, cancel) = (no(), no(), no());
        let (confirm, on_yes) = (close.clone(), on_yes.clone());
        let alternative = alternative.clone().map(|alternative| {
            let close = close.clone();
            (alternative.button)().on_click(first_click(move |window, cx| {
                close(window, cx);
                (alternative.on_click)(window, cx);
            }))
        });
        alert
            .title(question.title.clone())
            .description(question.description.clone())
            // An animated exit would go on above the lock screen.
            .entrance(DialogEntrance::None)
            .when(question.is_production, |alert| {
                alert.child(div().flex().child(ProductionMark::new("production")))
            })
            .when_some(question.details.clone(), ParentElement::child)
            // Enter without a focused button and Escape.
            .on_ok(move |_, window, cx| {
                enter(window, cx);
                false
            })
            .on_cancel(move |_, window, cx| {
                escape(window, cx);
                false
            })
            .footer(
                DialogFooter::new()
                    // The first button gets the focus.
                    .child(
                        Button::new("answer-no")
                            .label("Cancel")
                            .on_click(move |_, window, cx| cancel(window, cx)),
                    )
                    .children(alternative)
                    // A double click may have opened the question.
                    .child((question.yes)().on_click(first_click(move |window, cx| {
                        confirm(window, cx);
                        on_yes(window, cx);
                    }))),
            )
    })
}
