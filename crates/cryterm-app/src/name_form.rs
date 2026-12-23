use gpui_kit::{
    App, Context, DismissEvent, Entity, EventEmitter, IntoElement, Render, SharedString, Window,
    component::input::{Input, InputState},
    div,
    prelude::*,
};

use cryterm_ui::tokens;

use crate::{
    form_dialog::{DialogForm, OnResult},
    vault_form::problem,
};

/// Asks for the name of a key or, with another [`Self::check`], of something else.
pub(crate) struct NameForm {
    name: Entity<InputState>,
    check: fn(&str) -> Option<&'static str>,
    problem: Option<&'static str>,
    on_name: OnResult<String>,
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
            name: cx.new(|cx| InputState::new(window, cx).default_value(name)),
            check: |name| name.is_empty().then_some("The key needs a name."),
            problem: None,
            on_name: Box::new(on_name),
        }
    }

    /// Tells what is wrong with a name.
    pub fn check(mut self, check: fn(&str) -> Option<&'static str>) -> Self {
        self.check = check;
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
}

impl EventEmitter<DismissEvent> for NameForm {}

impl Render for NameForm {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(Input::new(&self.name).aria_label("Name"))
            .children(self.problem.map(problem))
    }
}
