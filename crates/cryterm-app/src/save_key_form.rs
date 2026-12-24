use cryterm_ui::tokens;
use cryterm_vault::SecretText;
use gpui_kit::{
    App, Context, DismissEvent, Entity, EventEmitter, IntoElement, Render, Role, SharedString,
    Subscription, TestSupportExt, Window,
    component::input::{InputContentType, InputEvent, InputState},
    div,
    prelude::*,
};

use crate::{
    form_dialog::{DialogForm, OnResult},
    vault_form::{password_field, problem, typed_secret},
};

const UNENCRYPTED: &str = "Without a passphrase the file is not encrypted. Anyone who can read it \
                           can log in as you.";

/// The name of the main button until something has been typed.
pub(crate) const SAVE_UNENCRYPTED: &str = "Save without passphrase";

/// Asks for the passphrase of the file that a private key is saved in. `None` if
/// the user wants none.
pub(crate) struct SaveKeyForm {
    passphrase: Entity<InputState>,
    repeated: Entity<InputState>,
    is_different: bool,
    on_passphrase: OnResult<Option<SecretText>>,
    _subscriptions: [Subscription; 2],
}

impl SaveKeyForm {
    pub fn new(
        on_passphrase: impl Fn(Option<SecretText>, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut field =
            |label| cx.new(|cx| InputState::new(window, cx).masked(true).placeholder(label));
        let passphrase = field("Passphrase");
        let repeated = field("Repeat the passphrase");
        let follow = |form: &mut Self, _, event: &InputEvent, cx: &mut Context<Self>| {
            if let InputEvent::Change = event {
                form.is_different = false;
                cx.notify();
            }
        };
        Self {
            _subscriptions: [
                cx.subscribe(&passphrase, follow),
                cx.subscribe(&repeated, follow),
            ],
            passphrase,
            repeated,
            is_different: false,
            on_passphrase: Box::new(on_passphrase),
        }
    }

    /// One filled field is enough to expect a passphrase.
    fn has_passphrase(&self, cx: &App) -> bool {
        let fields = [&self.passphrase, &self.repeated];
        fields.iter().any(|field| field.read(cx).text().len() > 0)
    }
}

impl DialogForm for SaveKeyForm {
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let passphrase = typed_secret(&self.passphrase, cx);
        if passphrase.as_str() != typed_secret(&self.repeated, cx).as_str() {
            self.is_different = true;
            return cx.notify();
        }
        let passphrase = Some(passphrase).filter(|passphrase| !passphrase.as_str().is_empty());
        (self.on_passphrase)(passphrase, window, cx);
        cx.emit(DismissEvent);
    }

    fn main_button(&self, cx: &App) -> Option<SharedString> {
        self.has_passphrase(cx)
            .then(|| "Save with passphrase".into())
    }
}

impl EventEmitter<DismissEvent> for SaveKeyForm {}

impl Render for SaveKeyForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let field =
            |label, field| password_field(label, field, InputContentType::NewPassword, false);
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(field("Passphrase", &self.passphrase))
            .child(field("Repeat the passphrase", &self.repeated))
            .when(!self.has_passphrase(cx), |form| {
                form.child(
                    div()
                        .id("unencrypted-warning")
                        .test_support()
                        .role(Role::Alert)
                        .aria_label(UNENCRYPTED)
                        .text_color(tokens::DANGER)
                        .child(UNENCRYPTED),
                )
            })
            .when(self.is_different, |form| {
                form.child(problem("The two passphrases are not the same."))
            })
    }
}
