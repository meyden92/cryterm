//! What the forms about the Vault are made of.

use cryterm_ui::tokens;
use cryterm_vault::{Password, PasswordError, SecretText};
use gpui_kit::{
    App, Div, Entity, FontWeight, IntoElement, Pixels, Role, SharedString, TestSupportExt,
    assets::IconName,
    component::{
        Icon,
        input::{Input, InputContentType, InputState},
        spinner::Spinner,
    },
    div,
    prelude::*,
    px,
};

/// Some desktops on Linux have none.
pub(crate) const NO_FILE_DIALOG: &str = "The system cannot show a dialog to choose files.";

pub(crate) const WIDTH: Pixels = px(380.);

/// A column in the middle of its flex container, for the parts of the form.
pub(crate) fn vault_form(title: &'static str) -> Div {
    div()
        .w(WIDTH)
        .m_auto()
        .flex()
        .flex_col()
        .gap(tokens::SPACE_M)
        .child(
            Icon::new(IconName::Lock)
                .size(tokens::SPACE_XL)
                .text_color(tokens::TEXT_MUTED),
        )
        .child(
            div()
                .id("vault-form-title")
                .test_support()
                .role(Role::Heading)
                .aria_label(title)
                .text_size(tokens::FONT_SIZE_XL)
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
}

/// A paragraph that explains the form.
pub(crate) fn hint(text: &'static str) -> impl IntoElement {
    div()
        .id("vault-form-hint")
        .test_support()
        .role(Role::Label)
        .aria_label(text)
        .text_color(tokens::TEXT_MUTED)
        .child(text)
}

/// The content type keeps assistive technologies from reading the password.
pub(crate) fn password_field(
    label: &'static str,
    state: &Entity<InputState>,
    content_type: InputContentType,
    is_busy: bool,
) -> Input {
    Input::new(state)
        .aria_label(label)
        .content_type(content_type)
        .readonly(is_busy)
}

/// What has been typed. The field itself does not overwrite its text when it is
/// cleared, which only GPUI Kit could change.
pub(crate) fn typed_secret(field: &Entity<InputState>, cx: &App) -> SecretText {
    SecretText::new(field.read(cx).text().to_string())
}

/// The new password that has been typed twice, or what is wrong with it. `name`
/// tells which password it is.
pub(crate) fn typed_new_password(
    name: &str,
    password: &Entity<InputState>,
    repeated: &Entity<InputState>,
    cx: &App,
) -> Result<Password, String> {
    let typed = typed_secret(password, cx);
    let password = Password::new(typed.as_str())
        .map_err(|PasswordError::TooShort| format!("The {name} needs at least 12 characters."))?;
    match typed.as_str() == typed_secret(repeated, cx).as_str() {
        true => Ok(password),
        false => Err("The two passwords are not the same.".to_owned()),
    }
}

pub(crate) fn problem(message: impl Into<SharedString>) -> impl IntoElement {
    named_problem("vault-problem", message)
}

/// For a form that may show several at once.
pub(crate) fn named_problem(
    id: &'static str,
    message: impl Into<SharedString>,
) -> impl IntoElement {
    let message = message.into();
    div()
        .id(id)
        .test_support()
        .role(Role::Alert)
        .aria_label(message.clone())
        .text_color(tokens::DANGER)
        .child(message)
}

pub(crate) fn progress(label: impl Into<SharedString>) -> impl IntoElement {
    let label = label.into();
    div()
        .id("vault-progress")
        .test_support()
        .role(Role::Status)
        .aria_label(label.clone())
        .flex()
        .items_center()
        .gap(tokens::SPACE_S)
        .text_color(tokens::TEXT_MUTED)
        .child(Spinner::new())
        .child(label)
}
