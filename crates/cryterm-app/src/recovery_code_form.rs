use cryterm_ui::tokens;
use cryterm_vault::RecoveryCode;
use gpui_kit::{
    App, Context, Entity, IntoElement, Render, Subscription, Task, Window,
    component::{
        Disableable,
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
    },
    div,
    prelude::*,
};

use crate::vault_form::{problem, progress, typed_secret};

/// Does something with the code and tells what has gone wrong. `None` if this is not the
/// moment for it.
type Submit = Box<dyn Fn(RecoveryCode, &mut App) -> Option<Task<Result<(), String>>>>;

/// Asks for the Recovery Code of a synced Vault, which stays valid.
pub(crate) struct RecoveryCodeForm {
    /// What the button says, and what the form tells meanwhile.
    labels: [&'static str; 2],
    submit: Submit,
    code: Entity<InputState>,
    problem: Option<String>,
    submitting: Option<Task<()>>,
    _code_events: Subscription,
}

impl RecoveryCodeForm {
    pub fn new(
        labels: [&'static str; 2],
        submit: impl Fn(RecoveryCode, &mut App) -> Option<Task<Result<(), String>>> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let code = cx.new(|cx| InputState::new(window, cx).placeholder("Recovery code"));
        Self {
            _code_events: cx.subscribe_in(&code, window, |form, _, event, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    form.submit(window, cx);
                }
            }),
            labels,
            submit: Box::new(submit),
            code,
            problem: None,
            submitting: None,
        }
    }

    /// Gives the field the keyboard.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.code.update(cx, |code, cx| code.focus(window, cx));
    }

    /// Whether there is a part of the code that was not submitted.
    pub fn is_typing(&self, cx: &App) -> bool {
        !typed_secret(&self.code, cx).as_str().is_empty()
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.submitting.is_some() {
            return;
        }
        let Some(code) = RecoveryCode::parse(typed_secret(&self.code, cx).as_str()) else {
            self.problem = Some("This is not a complete recovery code.".to_owned());
            return cx.notify();
        };
        let Some(submitted) = (self.submit)(code, cx) else {
            return;
        };
        self.problem = None;
        self.code
            .update(cx, |code, cx| code.set_value("", window, cx));
        // The button may have it.
        self.focus(window, cx);
        self.submitting = Some(cx.spawn(async move |form, cx| {
            let result = submitted.await;
            // Fails when the form has done its work.
            let _ = form.update(cx, |form, cx| {
                form.submitting = None;
                form.problem = result.err();
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for RecoveryCodeForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_busy = self.submitting.is_some();
        let [label, meanwhile] = self.labels;
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(
                Input::new(&self.code)
                    .aria_label("Recovery code")
                    .readonly(is_busy),
            )
            .child(
                Button::new("unlock")
                    .primary()
                    .label(label)
                    .disabled(is_busy)
                    .on_click(cx.listener(|form, _, window, cx| form.submit(window, cx))),
            )
            .children(self.problem.clone().map(problem))
            .when(is_busy, |form| form.child(progress(meanwhile)))
    }
}
