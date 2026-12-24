//! Dialogs in which the user confirms something.

use std::rc::Rc;

use cryterm_ui::DetailList;
use gpui_kit::{
    App, Entity, SharedString, Window,
    component::{
        WindowExt,
        button::{Button, ButtonVariants},
        dialog::{DialogEntrance, DialogFooter},
    },
    prelude::*,
};

use crate::Sessions;

pub(crate) struct Question<Yes = fn() -> Button> {
    pub title: SharedString,
    pub description: SharedString,
    pub details: Option<DetailList>,
    /// Makes the main button.
    pub yes: Yes,
}

/// The usual main button.
pub(crate) fn answer(label: impl Into<SharedString>) -> Button {
    Button::new("answer-yes").primary().label(label)
}

/// The title of the question before this ends, and what the main button says. Takes how
/// many of everything go on, with the name of a single one.
pub(crate) fn to_close(running: &[(usize, &str)]) -> Option<(String, String)> {
    let running: Vec<_> = running.iter().filter(|(count, _)| *count > 0).collect();
    let answer = match running.as_slice() {
        [(_, name)] => format!("Close {name}s"),
        _ => "Close all".to_owned(),
    };
    let names = running.into_iter().map(|(count, name)| match count {
        1 => format!("1 {name}"),
        _ => format!("{count} {name}s"),
    });
    let names: Vec<_> = names.collect();
    let (last, others) = names.split_last()?;
    let names = match others {
        [] => last.clone(),
        _ => format!("{} and {last}", others.join(", ")),
    };
    Some((format!("Close {names}?"), answer))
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
    // Whatever closes it lies in this dialog, so it is the topmost one.
    let close = move |window: &mut Window, cx: &mut App| {
        window.close_dialog(cx);
        sessions.update(cx, |sessions, cx| sessions.review_questions(window, cx));
    };
    window.open_alert_dialog(cx, move |alert, _, _| {
        let (enter, escape, cancel) = (close.clone(), close.clone(), close.clone());
        let (confirm, on_yes) = (close.clone(), on_yes.clone());
        let alternative = alternative.clone().map(|alternative| {
            let close = close.clone();
            (alternative.button)().on_click(move |_, window, cx| {
                close(window, cx);
                (alternative.on_click)(window, cx);
            })
        });
        alert
            .title(question.title.clone())
            .description(question.description.clone())
            // An animated exit would go on above the lock screen.
            .entrance(DialogEntrance::None)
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
                    .child((question.yes)().on_click(move |_, window, cx| {
                        confirm(window, cx);
                        on_yes(window, cx);
                    })),
            )
    });
}
