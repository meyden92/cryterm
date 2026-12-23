use cryterm_ui::tokens;
use cryterm_vault::{Password, PasswordError, RecoveryCode, VaultError};
use gpui_kit::{
    Context, Entity, IntoElement, Render, SharedString, Subscription, Task, Window,
    component::{
        Disableable,
        button::{Button, ButtonVariants},
        input::{Input, InputContentType, InputEvent, InputState},
    },
    div,
    prelude::*,
};

use crate::{
    VaultEvent, VaultState,
    vault_form::{password_field, problem, progress, typed_secret},
    vault_state::explain,
};

/// What allows the user to set a new Master Password.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Proof {
    /// While the Vault is open.
    MasterPassword,
    /// While it is locked.
    RecoveryCode,
}

impl Proof {
    fn label(self) -> &'static str {
        match self {
            Self::MasterPassword => "Current master password",
            Self::RecoveryCode => "Recovery code",
        }
    }
}

/// The proof as typed.
enum TypedProof {
    MasterPassword(Password),
    RecoveryCode(RecoveryCode),
}

/// Sets a new Master Password. After that, the window shows the Recovery Code
/// that comes with it.
pub(crate) struct NewPasswordForm {
    vault: Entity<VaultState>,
    proof: Proof,
    typed_proof: Entity<InputState>,
    password: Entity<InputState>,
    repeated: Entity<InputState>,
    problem: Option<SharedString>,
    /// While the Vault is at it.
    setting: Option<Task<()>>,
    _subscriptions: [Subscription; 4],
}

impl NewPasswordForm {
    pub fn new(
        vault: Entity<VaultState>,
        proof: Proof,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut field = |label, is_masked| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(is_masked)
                    .placeholder(label)
            })
        };
        // It is easier to copy a code from paper if it can be read.
        let typed_proof = field(proof.label(), proof == Proof::MasterPassword);
        let password = field("New master password", true);
        let repeated = field("Repeat the new master password", true);
        let mut on_enter = |field, action: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            cx.subscribe_in(field, window, move |form, _, event, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    action(form, window, cx);
                }
            })
        };
        Self {
            _subscriptions: [
                on_enter(&typed_proof, |form, window, cx| {
                    focus(&form.password, window, cx);
                }),
                on_enter(&password, |form, window, cx| {
                    focus(&form.repeated, window, cx);
                }),
                on_enter(&repeated, Self::submit),
                cx.subscribe_in(&vault, window, |form, _, event, window, cx| {
                    if *event == VaultEvent::Locked {
                        // The Vault goes on without it.
                        form.setting = None;
                        form.problem = None;
                        form.clear(window, cx);
                    }
                }),
            ],
            vault,
            proof,
            typed_proof,
            password,
            repeated,
            problem: None,
            setting: None,
        }
    }

    /// Gives the first field the keyboard.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        focus(&self.typed_proof, window, cx);
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.setting.is_some() {
            return;
        }
        let (proof, password) = match self.typed(cx) {
            Ok(typed) => typed,
            Err((field, problem)) => return self.reject(&field, problem, window, cx),
        };
        let set = self.vault.update(cx, |vault, cx| match proof {
            TypedProof::MasterPassword(current) => vault.change_password(current, password, cx),
            TypedProof::RecoveryCode(code) => vault.reset_password(code, password, cx),
        });
        self.problem = None;
        self.setting = Some(cx.spawn_in(window, async move |form, cx| {
            let result = set.await;
            // Fails when the window is gone.
            let _ = form.update_in(cx, |form, window, cx| {
                form.setting = None;
                match result {
                    Ok(()) => form.clear(window, cx),
                    Err(VaultError::WrongSecret) => {
                        let field = form.typed_proof.clone();
                        form.reject(&field, form.wrong_proof(), window, cx);
                    }
                    Err(error) => {
                        let field = form.password.clone();
                        form.reject(&field, explain(error), window, cx);
                    }
                }
            });
        }));
        cx.notify();
    }

    /// What has been typed, or the first field with a problem.
    fn typed(
        &self,
        cx: &Context<Self>,
    ) -> Result<(TypedProof, Password), (Entity<InputState>, String)> {
        let typed_proof = typed_secret(&self.typed_proof, cx);
        let proof = match self.proof {
            Proof::MasterPassword => Password::new(typed_proof.as_str())
                .map(TypedProof::MasterPassword)
                .map_err(|PasswordError::TooShort| self.wrong_proof()),
            Proof::RecoveryCode => RecoveryCode::parse(typed_proof.as_str())
                .map(TypedProof::RecoveryCode)
                .ok_or_else(|| "This is not a complete recovery code.".to_owned()),
        };
        let proof = proof.map_err(|problem| (self.typed_proof.clone(), problem))?;
        let typed = typed_secret(&self.password, cx);
        let password = Password::new(typed.as_str()).map_err(|PasswordError::TooShort| {
            let problem = "The master password needs at least 12 characters.";
            (self.password.clone(), problem.to_owned())
        })?;
        if typed.as_str() != typed_secret(&self.repeated, cx).as_str() {
            let problem = "The two passwords are not the same.";
            return Err((self.repeated.clone(), problem.to_owned()));
        }
        Ok((proof, password))
    }

    fn wrong_proof(&self) -> String {
        match self.proof {
            Proof::MasterPassword => explain(VaultError::WrongSecret),
            Proof::RecoveryCode => "This is not the recovery code of this vault.".to_owned(),
        }
    }

    fn reject(
        &mut self,
        field: &Entity<InputState>,
        problem: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.problem = Some(problem.into());
        focus(field, window, cx);
        cx.notify();
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for field in [&self.typed_proof, &self.password, &self.repeated] {
            field.update(cx, |field, cx| field.set_value("", window, cx));
        }
        cx.notify();
    }
}

fn focus(field: &Entity<InputState>, window: &mut Window, cx: &mut Context<NewPasswordForm>) {
    field.update(cx, |field, cx| field.focus(window, cx));
}

impl Render for NewPasswordForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_busy = self.setting.is_some();
        let label = self.proof.label();
        let typed_proof = match self.proof {
            Proof::MasterPassword => {
                let kind = InputContentType::Password;
                password_field(label, &self.typed_proof, kind, is_busy)
            }
            Proof::RecoveryCode => Input::new(&self.typed_proof)
                .aria_label(label)
                .readonly(is_busy),
        };
        let new =
            |label, field| password_field(label, field, InputContentType::NewPassword, is_busy);
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(typed_proof.id("password-proof"))
            .child(new("New master password", &self.password))
            .child(new("Repeat the new master password", &self.repeated))
            .child(
                Button::new("set-new-password")
                    .primary()
                    .label("Set new password")
                    .disabled(is_busy)
                    .on_click(cx.listener(|form, _, window, cx| form.submit(window, cx))),
            )
            .children(self.problem.clone().map(problem))
            .when(is_busy, |form| {
                form.child(progress("Setting the new password…"))
            })
    }
}
