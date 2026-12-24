use gpui_kit::{
    App, Context, DismissEvent, Entity, EventEmitter, IntoElement, Render, SharedString, Window,
    component::input::{Input, InputState},
    div,
    prelude::*,
};

use cryterm_ui::tokens;

use crate::{
    form_dialog::{DialogForm, OnResult},
    vault_form::{named_problem, problem},
};

/// Asks for the name of a key or, with [`Self::for_group`], of a Group.
pub(crate) struct NameForm {
    name: Entity<InputState>,
    is_empty: bool,
    /// What the form says if there is no name.
    missing: &'static str,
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
            name: cx.new(|cx| InputState::new(window, cx).default_value(name)),
            is_empty: false,
            missing: "The key needs a name.",
            on_name: Box::new(on_name),
            is_gone: Box::new(|_| false),
        }
    }

    /// Offers to add the key again once it is gone.
    pub fn watching(mut self, is_gone: impl Fn(&App) -> bool + 'static) -> Self {
        self.is_gone = Box::new(is_gone);
        self
    }

    pub fn for_group(mut self) -> Self {
        self.missing = "The group needs a name.";
        self
    }
}

impl DialogForm for NameForm {
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_owned();
        self.is_empty = name.is_empty();
        if self.is_empty {
            self.name.update(cx, |name, cx| name.focus(window, cx));
            cx.notify();
            return;
        }
        (self.on_name)(name, window, cx);
        cx.emit(DismissEvent);
    }

    fn main_button(&self, cx: &App) -> Option<&'static str> {
        (self.is_gone)(cx).then_some("Add again")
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
            .child(Input::new(&self.name).aria_label("Name"))
            .when(self.is_empty, |form| form.child(problem(self.missing)))
    }
}
