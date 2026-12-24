use gpui_kit::{
    App, Context, DismissEvent, Entity, EventEmitter, IntoElement, Render, SharedString, Window,
    component::input::{Input, InputState},
    div,
    prelude::*,
};

use cryterm_ui::{DetailList, tokens};

use crate::{
    form_dialog::{DialogForm, OnResult},
    vault_form::{named_problem, problem},
};

/// Asks for the name of a key or, with another [`Self::check`], of something else.
pub(crate) struct NameForm {
    name: Entity<InputState>,
    check: fn(&str) -> Option<&'static str>,
    problem: Option<&'static str>,
    /// What else the user has to know, above the name.
    explanation: Option<(&'static str, DetailList)>,
    on_name: OnResult<String>,
    /// Whether what has the name now was deleted since the form opened.
    is_gone: Box<dyn Fn(&App) -> bool>,
}

impl NameForm {
    pub fn new(
        name: impl Into<SharedString>,
        on_name: impl Fn(String, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = name.into();
        Self {
            name: cx.new(|cx| {
                let mut input = InputState::new(window, cx).default_value(name);
                input.select_all(window, cx);
                input
            }),
            check: |name| name.is_empty().then_some("The key needs a name."),
            problem: None,
            explanation: None,
            on_name: Box::new(on_name),
            is_gone: Box::new(|_| false),
        }
    }

    /// Tells what is wrong with a name.
    pub fn check(mut self, check: fn(&str) -> Option<&'static str>) -> Self {
        self.check = check;
        self
    }

    pub fn explain(mut self, text: &'static str, details: DetailList) -> Self {
        self.explanation = Some((text, details));
        self
    }

    /// Offers to add the key again once it is gone.
    pub fn watching(mut self, is_gone: impl Fn(&App) -> bool + 'static) -> Self {
        self.is_gone = Box::new(is_gone);
        self
    }
}

impl DialogForm for NameForm {
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_owned();
        self.problem = (self.check)(&name);
        if self.problem.is_some() {
            self.name.update(cx, |name, cx| name.focus(window, cx));
            cx.notify();
            return;
        }
        (self.on_name)(name, window, cx);
        cx.emit(DismissEvent);
    }

    fn main_button(&self, cx: &App) -> Option<SharedString> {
        (self.is_gone)(cx).then(|| "Add again".into())
    }
}

impl EventEmitter<DismissEvent> for NameForm {}

impl Render for NameForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .when((self.is_gone)(cx), |form| {
                let text = "This key was deleted meanwhile.";
                form.child(named_problem("entry-gone", text))
            })
            .when_some(self.explanation.clone(), |form, (text, details)| {
                form.child(text).child(details)
            })
            .child(Input::new(&self.name).aria_label("Name"))
            .children(self.problem.map(problem))
    }
}
