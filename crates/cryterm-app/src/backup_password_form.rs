use cryterm_ui::tokens;
use cryterm_vault::Password;
use gpui_kit::{
    App, Context, DismissEvent, Entity, EventEmitter, IntoElement, Render, SharedString, Window,
    component::input::{InputContentType, InputState},
    div,
    prelude::*,
};

use crate::{
    form_dialog::{DialogForm, OnResult},
    vault_form::{hint, password_field, problem, typed_new_password},
};

/// Asks for the password of a new Backup.
pub(crate) struct BackupPasswordForm {
    password: Entity<InputState>,
    repeated: Entity<InputState>,
    problem: Option<SharedString>,
    on_password: OnResult<Password>,
}

impl BackupPasswordForm {
    pub fn new(
        on_password: impl Fn(Password, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut field =
            |label| cx.new(|cx| InputState::new(window, cx).masked(true).placeholder(label));
        Self {
            password: field("Backup password"),
            repeated: field("Repeat the backup password"),
            problem: None,
            on_password: Box::new(on_password),
        }
    }
}

impl DialogForm for BackupPasswordForm {
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match typed_new_password("backup password", &self.password, &self.repeated, cx) {
            Ok(password) => {
                (self.on_password)(password, window, cx);
                cx.emit(DismissEvent);
            }
            Err(problem) => {
                self.problem = Some(problem.into());
                cx.notify();
            }
        }
    }
}

impl EventEmitter<DismissEvent> for BackupPasswordForm {}

impl Render for BackupPasswordForm {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let field =
            |label, field| password_field(label, field, InputContentType::NewPassword, false);
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(hint(
                "Only this password opens the backup, neither your master password nor the \
                 recovery code does. CryTerm does not keep it, so write it down. It needs at least \
                 12 characters.",
            ))
            .child(field("Backup password", &self.password))
            .child(field("Repeat the backup password", &self.repeated))
            .children(self.problem.clone().map(problem))
    }
}
