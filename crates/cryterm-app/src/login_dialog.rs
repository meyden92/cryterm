//! The dialogs in which a connection asks for what the login needs.

use cryterm_ssh::{HostPrompt, LoginQuestion, PasswordReason};
use cryterm_ui::tokens;
use cryterm_vault::SecretText;
use gpui_kit::{
    AnyElement, App, Context, DismissEvent, Entity, EventEmitter, IntoElement, Render, Role,
    SharedString, TestSupportExt, Window,
    component::{
        ActiveTheme,
        checkbox::Checkbox,
        input::{Input, InputContentType, InputState},
    },
    div,
    prelude::*,
    px,
};

use crate::{
    form_dialog::{DialogForm, OnResult},
    vault_form::{password_field, typed_secret},
};

/// What the user has typed.
pub(crate) struct LoginAnswers {
    /// One for each question.
    pub answers: Vec<SecretText>,
    /// Only possible for a password.
    pub save: bool,
}

/// Where a password would be saved.
pub(crate) enum SavePlace {
    Host,
    /// With its name and the number of its Hosts.
    Identity(String, usize),
}

/// The content of the dialog.
pub(crate) struct LoginDialog {
    question: LoginQuestion,
    /// Tells where the Host is.
    place: String,
    /// One for each question.
    fields: Vec<Entity<InputState>>,
    /// `None` if there is nothing to save, or no place for it.
    save_place: Option<SavePlace>,
    save: bool,
    on_answers: OnResult<LoginAnswers>,
}

impl LoginDialog {
    pub fn new(
        question: LoginQuestion,
        place: String,
        save_place: Option<SavePlace>,
        on_answers: impl Fn(LoginAnswers, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let hidden = match &question {
            LoginQuestion::Password(_) => vec![true],
            LoginQuestion::FromHost { prompts, .. } => {
                prompts.iter().map(|prompt| !prompt.echo).collect()
            }
        };
        let fields = hidden.into_iter();
        let fields = fields.map(|hidden| cx.new(|cx| InputState::new(window, cx).masked(hidden)));
        Self {
            fields: fields.collect(),
            question,
            place,
            save_place,
            save: false,
            on_answers: Box::new(on_answers),
        }
    }

    pub fn title(question: &LoginQuestion, user: &str, host: &str) -> String {
        match question {
            LoginQuestion::Password(_) => format!("Password for {user}@{host}"),
            LoginQuestion::FromHost { .. } => format!("“{host}” asks"),
        }
    }

    fn password(&self, reason: PasswordReason, cx: &Context<Self>) -> AnyElement {
        let reason = match reason {
            PasswordReason::NoneSaved => "The host wants a password, and none is saved.",
            PasswordReason::KeyRejected => {
                "The host does not take the key, but you can log in with a password."
            }
            PasswordReason::Rejected => "The host has rejected the password. Try again.",
        };
        let kind = InputContentType::Password;
        let save = self.save_place.as_ref().map(|place| {
            let (label, hosts) = match place {
                SavePlace::Host => ("Save password".to_owned(), None),
                SavePlace::Identity(name, hosts) => (
                    format!("Save password in identity “{name}”"),
                    Some(match hosts {
                        1 => "1 host uses this identity.".to_owned(),
                        hosts => format!("{hosts} hosts use this identity."),
                    }),
                ),
            };
            div()
                .flex()
                .flex_col()
                .gap(tokens::SPACE_XS)
                .child(
                    Checkbox::new("save-password")
                        .label(label)
                        .checked(self.save)
                        .on_change(cx.listener(|dialog, save, _, cx| {
                            dialog.save = *save;
                            cx.notify();
                        })),
                )
                .children(hosts.map(|text| note("identity-hosts", text)))
        });
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(note("password-reason", reason))
            .child(password_field("Password", &self.fields[0], kind, false).id("login-password"))
            .children(save)
            .into_any_element()
    }

    /// The text of the Host stands apart from that of the app, because nothing in
    /// it has to be true.
    fn host_questions(
        &self,
        name: &str,
        instructions: &str,
        prompts: &[HostPrompt],
        cx: &Context<Self>,
    ) -> AnyElement {
        let font = cx.theme().mono_font_family.clone();
        let foreign = |id: SharedString, text: &str| {
            div()
                .id(id)
                .test_support()
                .role(Role::Label)
                .aria_label(text.to_owned())
                .font_family(font.clone())
                .child(text.to_owned())
        };
        let head = [("host-text-name", name), ("host-text", instructions)];
        let head = head.into_iter().filter(|(_, text)| !text.is_empty());
        let head = head.map(|(id, text)| foreign(id.into(), text));
        let prompts = prompts.iter().zip(&self.fields).enumerate();
        let prompts = prompts.map(|(index, (prompt, field))| {
            let input = match prompt.echo {
                true => Input::new(field).aria_label(prompt.text.clone()),
                // Keeps assistive technologies from reading it.
                false => Input::new(field)
                    .aria_label(prompt.text.clone())
                    .content_type(InputContentType::Password),
            };
            div()
                .flex()
                .flex_col()
                .gap(tokens::SPACE_XS)
                .child(foreign(format!("question-{index}").into(), &prompt.text))
                .child(input.id(SharedString::from(format!("answer-{index}"))))
        });
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(note(
                "host-text-hint",
                "The text in the frame comes from the host, not from CryTerm.",
            ))
            .child(
                div()
                    .id("host-questions")
                    .flex()
                    .flex_col()
                    .gap(tokens::SPACE_M)
                    .p(tokens::SPACE_M)
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .border_1()
                    .border_color(tokens::BORDER)
                    .rounded(tokens::RADIUS_S)
                    .children(head)
                    .children(prompts),
            )
            .into_any_element()
    }
}

fn note(id: &'static str, text: impl Into<SharedString>) -> impl IntoElement {
    let text = text.into();
    div()
        .id(id)
        .test_support()
        .role(Role::Label)
        .aria_label(text.clone())
        .text_color(tokens::TEXT_MUTED)
        .child(text)
}

impl DialogForm for LoginDialog {
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let fields = self.fields.iter();
        let answers = LoginAnswers {
            answers: fields.map(|field| typed_secret(field, cx)).collect(),
            save: self.save,
        };
        (self.on_answers)(answers, window, cx);
    }
}

impl EventEmitter<DismissEvent> for LoginDialog {}

impl Render for LoginDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match &self.question {
            LoginQuestion::Password(reason) => self.password(*reason, cx),
            LoginQuestion::FromHost {
                name,
                instructions,
                prompts,
            } => self.host_questions(name, instructions, prompts, cx),
        };
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(note("login-host", self.place.clone()))
            .child(content)
    }
}
