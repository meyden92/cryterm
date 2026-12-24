use cryterm_ui::tokens;
use gpui_kit::{
    Context, Entity, EventEmitter, IntoElement, Render, Subscription, Window,
    component::{
        Disableable,
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
    },
    div,
    prelude::*,
};

/// What the user has to type before something is deleted that nobody can bring back.
const CONFIRMATION: &str = "delete";

/// The user really wants to delete it.
pub(crate) struct DeletionConfirmed;

pub(crate) struct DeletionForm {
    typed: Entity<InputState>,
    /// What the button says.
    label: &'static str,
    is_busy: bool,
    _typed_events: Subscription,
}

impl DeletionForm {
    pub fn new(label: &'static str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let typed = cx.new(|cx| InputState::new(window, cx));
        Self {
            _typed_events: cx.subscribe(&typed, |form, _, event, cx| match event {
                InputEvent::PressEnter { .. } => form.confirm(cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
            typed,
            label,
            is_busy: false,
        }
    }

    /// Gives the field the keyboard.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.typed.update(cx, |typed, cx| typed.focus(window, cx));
    }

    pub fn set_busy(&mut self, is_busy: bool, cx: &mut Context<Self>) {
        self.is_busy = is_busy;
        cx.notify();
    }

    fn is_confirmed(&self, cx: &Context<Self>) -> bool {
        self.typed.read(cx).value() == CONFIRMATION && !self.is_busy
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if self.is_confirmed(cx) {
            cx.emit(DeletionConfirmed);
        }
    }
}

impl EventEmitter<DeletionConfirmed> for DeletionForm {}

impl Render for DeletionForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = format!("Type “{CONFIRMATION}” to confirm");
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(label.clone())
            .child(
                Input::new(&self.typed)
                    .aria_label(label)
                    .readonly(self.is_busy),
            )
            .child(
                Button::new("delete-vault")
                    .danger()
                    .label(self.label)
                    .disabled(!self.is_confirmed(cx))
                    .on_click(cx.listener(|form, _, _, cx| form.confirm(cx))),
            )
    }
}
