use cryterm_ui::tokens;
use cryterm_vault::{Backup, Password, PasswordError, RecoveryCode, VaultError};
use gpui_kit::{
    Context, Entity, EventEmitter, IntoElement, Render, SharedString, Subscription, Task, Window,
    component::{
        Disableable,
        button::{Button, ButtonVariants},
        input::{Input, InputContentType, InputEvent, InputState},
    },
    div,
    prelude::*,
};

use crate::{
    SyncState, VaultEvent, VaultPhase, VaultState,
    backup_texts::why_not_opened,
    vault_form::{password_field, problem, progress, typed_new_password, typed_secret},
    vault_state::explain,
};

/// What the new Master Password is for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    /// For a new Vault.
    Create,
    /// For a new Vault with the contents of a Backup.
    Restore,
    /// For the open Vault, with the current password.
    Change,
    /// For the locked Vault, with the Recovery Code.
    Reset,
    /// For the open Vault, which is not synced any more after that.
    TurnOffSync,
}

/// What the form says for each purpose.
struct Texts {
    /// What allows to set the password, if there is a Vault already.
    proof: Option<&'static str>,
    password: &'static str,
    repeated: &'static str,
    button_id: &'static str,
    button: &'static str,
    progress: &'static str,
}

impl Purpose {
    fn texts(self) -> Texts {
        let set = |proof| Texts {
            proof: Some(proof),
            password: "New master password",
            repeated: "Repeat the new master password",
            button_id: "set-new-password",
            button: "Set new password",
            progress: "Setting the new password…",
        };
        match self {
            Self::Create => Texts {
                proof: None,
                password: "Master password",
                repeated: "Repeat the master password",
                button_id: "create-vault",
                button: "Create vault",
                progress: "Creating the vault…",
            },
            Self::Restore => Texts {
                proof: None,
                password: "New master password",
                repeated: "Repeat the new master password",
                button_id: "restore-vault",
                button: "Restore backup",
                progress: "Restoring the backup…",
            },
            Self::Change => set("Current master password"),
            Self::Reset => set("Recovery code"),
            Self::TurnOffSync => Texts {
                proof: None,
                password: "Master password",
                repeated: "Repeat the master password",
                button_id: "confirm-turning-off",
                button: "Turn off sync",
                progress: "Turning the sync off…",
            },
        }
    }
}

/// All that has been typed, ready for the Vault.
enum Typed {
    Create(Password),
    Restore(Password),
    Change { current: Password, new: Password },
    Reset { code: RecoveryCode, new: Password },
    TurnOffSync(Password),
}

/// Why no Vault has come of the Backup. It has to be opened again.
pub(crate) struct NotRestored(pub SharedString);

/// Sets a Master Password. After that, the window shows the Recovery Code that
/// comes with it.
pub(crate) struct NewPasswordForm {
    vault: Entity<VaultState>,
    purpose: Purpose,
    /// Only for [`Purpose::Restore`], until it has been submitted.
    backup: Option<Backup>,
    /// Only for [`Purpose::TurnOffSync`].
    sync: Option<Entity<SyncState>>,
    /// Not used for a new Vault, nor to turn the sync off.
    proof: Entity<InputState>,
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
        purpose: Purpose,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let texts = purpose.texts();
        let mut field = |label, is_masked| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(is_masked)
                    .placeholder(label)
            })
        };
        // It is easier to copy a code from paper if it can be read.
        let proof = field(texts.proof.unwrap_or_default(), purpose != Purpose::Reset);
        let password = field(texts.password, true);
        let repeated = field(texts.repeated, true);
        let mut on_enter = |field, action: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            cx.subscribe_in(field, window, move |form, _, event, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    action(form, window, cx);
                }
            })
        };
        Self {
            _subscriptions: [
                on_enter(&proof, |form, window, cx| {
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
            purpose,
            backup: None,
            sync: None,
            proof,
            password,
            repeated,
            problem: None,
            setting: None,
        }
    }

    /// The form for [`Purpose::Restore`]. It is of no use after [`NotRestored`].
    pub fn for_backup(
        vault: Entity<VaultState>,
        backup: Backup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            backup: Some(backup),
            ..Self::new(vault, Purpose::Restore, window, cx)
        }
    }

    /// The form for [`Purpose::TurnOffSync`].
    pub fn for_synced_vault(
        vault: Entity<VaultState>,
        sync: Entity<SyncState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            sync: Some(sync),
            ..Self::new(vault, Purpose::TurnOffSync, window, cx)
        }
    }

    /// Gives the first field the keyboard.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let first = match self.purpose {
            Purpose::Create | Purpose::Restore | Purpose::TurnOffSync => &self.password,
            Purpose::Change | Purpose::Reset => &self.proof,
        };
        focus(first, window, cx);
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The key in the credential store may be opening the Vault just now.
        let is_busy = matches!(self.vault.read(cx).phase(), VaultPhase::Busy);
        if self.setting.is_some() || is_busy {
            return;
        }
        let typed = match self.typed(cx) {
            Ok(typed) => typed,
            Err(problem) => {
                self.problem = Some(problem.into());
                return cx.notify();
            }
        };
        let backup = self.backup.take();
        self.problem = None;
        // Nothing of it stays on the screen, whatever comes of it.
        self.clear(window, cx);
        let set = match typed {
            Typed::Create(password) => self
                .vault
                .update(cx, |vault, cx| vault.create(password, cx)),
            Typed::Restore(password) => {
                let backup = backup.expect("the form is gone after its first attempt");
                self.vault.update(cx, |vault, cx| {
                    vault.create_from_backup(backup, password, cx)
                })
            }
            Typed::Change { current, new } => self
                .vault
                .update(cx, |vault, cx| vault.change_password(current, new, cx)),
            Typed::Reset { code, new } => self
                .vault
                .update(cx, |vault, cx| vault.reset_password(code, new, cx)),
            Typed::TurnOffSync(password) => {
                let sync = self.sync.as_ref();
                sync.expect("the form has it for this purpose")
                    .update(cx, |sync, cx| sync.turn_off(password, cx))
            }
        };
        self.setting = Some(cx.spawn_in(window, async move |form, cx| {
            let result = set.await;
            // Fails when the window is gone.
            let _ = form.update_in(cx, |form, window, cx| {
                form.setting = None;
                if let Err(error) = result {
                    let problem = SharedString::from(form.explain(error));
                    if form.purpose == Purpose::Restore {
                        cx.emit(NotRestored(problem.clone()));
                    }
                    form.problem = Some(problem);
                    form.focus(window, cx);
                }
                cx.notify();
            });
        }));
    }

    /// What has been typed, or the first problem with it.
    fn typed(&self, cx: &Context<Self>) -> Result<Typed, String> {
        let proof = typed_secret(&self.proof, cx);
        match self.purpose {
            Purpose::Create => Ok(Typed::Create(self.new_password(cx)?)),
            Purpose::Restore => Ok(Typed::Restore(self.new_password(cx)?)),
            Purpose::TurnOffSync => Ok(Typed::TurnOffSync(self.new_password(cx)?)),
            Purpose::Change => {
                let current = Password::new(proof.as_str())
                    .map_err(|PasswordError::TooShort| self.explain(VaultError::WrongSecret))?;
                let new = self.new_password(cx)?;
                Ok(Typed::Change { current, new })
            }
            Purpose::Reset => {
                let code = RecoveryCode::parse(proof.as_str())
                    .ok_or("This is not a complete recovery code.")?;
                let new = self.new_password(cx)?;
                Ok(Typed::Reset { code, new })
            }
        }
    }

    fn new_password(&self, cx: &Context<Self>) -> Result<Password, String> {
        typed_new_password("master password", &self.password, &self.repeated, cx)
    }

    fn explain(&self, error: VaultError) -> String {
        match (error, self.purpose) {
            (VaultError::WrongSecret, Purpose::Reset) => {
                "This is not the recovery code of this vault.".to_owned()
            }
            // The Vault that it would replace has not even been read.
            (VaultError::Damaged, Purpose::Restore) => why_not_opened(error),
            _ => explain(error),
        }
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for field in [&self.proof, &self.password, &self.repeated] {
            field.update(cx, |field, cx| field.set_value("", window, cx));
        }
        cx.notify();
    }
}

fn focus(field: &Entity<InputState>, window: &mut Window, cx: &mut Context<NewPasswordForm>) {
    field.update(cx, |field, cx| field.focus(window, cx));
}

impl EventEmitter<NotRestored> for NewPasswordForm {}

impl Render for NewPasswordForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_busy = self.setting.is_some();
        let texts = self.purpose.texts();
        let proof = texts.proof.map(|label| {
            let field = match self.purpose {
                Purpose::Reset => Input::new(&self.proof).aria_label(label).readonly(is_busy),
                Purpose::Create | Purpose::Restore | Purpose::Change | Purpose::TurnOffSync => {
                    password_field(label, &self.proof, InputContentType::Password, is_busy)
                }
            };
            field.id("password-proof")
        });
        let new =
            |label, field| password_field(label, field, InputContentType::NewPassword, is_busy);
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .children(proof)
            .child(new(texts.password, &self.password))
            .child(new(texts.repeated, &self.repeated))
            .child(
                Button::new(texts.button_id)
                    .primary()
                    .label(texts.button)
                    .disabled(is_busy)
                    .on_click(cx.listener(|form, _, window, cx| form.submit(window, cx))),
            )
            .children(self.problem.clone().map(problem))
            .when(is_busy, |form| form.child(progress(texts.progress)))
    }
}
