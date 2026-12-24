use std::time::{Duration, Instant};

use cryterm_vault::{Password, RecoveryCode, VaultError};
use gpui_kit::{
    App, Context, Div, Entity, FocusHandle, IntoElement, Render, Subscription, TestSupportExt,
    Window,
    component::{
        Disableable,
        button::{Button, ButtonVariants},
        input::{InputContentType, InputEvent, InputState},
    },
    div,
    prelude::*,
};

use crate::{
    AutoLocker, Sessions, VaultEvent, VaultPhase, VaultState,
    auto_locker::Slept,
    new_password_form::{NewPasswordForm, Purpose},
    recovery_code_form::RecoveryCodeForm,
    restore_form::RestoreForm,
    sign_in_view::{SignInEnded, SignInView},
    start_over_form::StartOverForm,
    sync_texts::{WRONG_RECOVERY_CODE, unlock_secret},
    vault_form::{
        hint, named_problem, password_field, problem, progress, typed_secret, vault_form,
    },
    vault_state::{OTHER_SECRET, explain},
};

/// How long after a press of a key the user may still be typing.
const TYPING_PAUSE: Duration = Duration::from_secs(3);

/// What the lock screen offers.
enum Form {
    Unlock,
    ResetPassword(Entity<NewPasswordForm>),
    RecoveryCode(Entity<RecoveryCodeForm>),
    Restore(Entity<RestoreForm>),
    StartOver(Entity<StartOverForm>),
}

/// When the lock screen asks for Quick Unlock by itself, which it does once at most, and
/// once more after the computer has slept.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OwnQuestion {
    /// As soon as the window is active and the Vault can be opened that way.
    Due,
    /// Only when the user comes back from another window.
    AfterReturn,
    /// Somebody has asked already.
    Over,
}

/// How far the user has come with signing in to open a synced Vault.
#[derive(Default)]
enum SigningIn {
    #[default]
    No,
    InBrowser {
        view: Entity<SignInView>,
        _ended: Subscription,
    },
    /// Tells why.
    Failed(&'static str),
}

/// All that the window shows while the Vault is locked.
pub(crate) struct LockScreen {
    vault: Entity<VaultState>,
    sessions: Entity<Sessions>,
    auto_locker: Entity<AutoLocker>,
    form: Form,
    /// Only for a Vault with a Master Password.
    password: Entity<InputState>,
    /// Only for a synced Vault.
    signing_in: SigningIn,
    /// Keeps the keyboard while there is no field.
    focus_handle: FocusHandle,
    /// What was entered last cannot be a Master Password.
    too_short: bool,
    /// A form has set a new Master Password, but the Vault was locked right after that.
    has_new_password: bool,
    /// Another device has removed this one, which has locked the Vault.
    was_removed: bool,
    own_question: OwnQuestion,
    /// When a key was last pressed, unless it has submitted something since then.
    last_key: Option<Instant>,
    _subscriptions: [Subscription; 6],
}

impl LockScreen {
    /// Whoever has just locked the Vault by hand does not want to open it at once.
    pub fn new(
        vault: Entity<VaultState>,
        sessions: Entity<Sessions>,
        auto_locker: Entity<AutoLocker>,
        is_locked_by_hand: bool,
        was_removed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Master password")
        });
        let screen = cx.weak_entity();
        Self {
            _subscriptions: [
                cx.observe_in(&vault, window, |screen, _, window, cx| {
                    let is_in_browser = matches!(screen.signing_in, SigningIn::InBrowser { .. });
                    // The user has chosen another way meanwhile, such as their finger.
                    if is_in_browser && screen.is_busy(cx) {
                        screen.signing_in = SigningIn::No;
                    }
                    screen.ask_by_itself(window, cx);
                    cx.notify();
                }),
                cx.observe_window_activation(window, |screen, window, cx| {
                    if !window.is_window_active() && screen.own_question == OwnQuestion::AfterReturn
                    {
                        screen.own_question = OwnQuestion::Due;
                    }
                    screen.ask_by_itself(window, cx);
                }),
                cx.subscribe_in(&vault, window, |screen, vault, event, window, cx| {
                    match event {
                        VaultEvent::RestoringStopped => {}
                        // The Vault was locked while a form was still opening it.
                        VaultEvent::Locked => {
                            screen.has_new_password = !matches!(screen.form, Form::Unlock)
                                && vault.read(cx).has_unconfirmed_code();
                        }
                        _ => return,
                    }
                    screen.show(Form::Unlock, window, cx);
                }),
                cx.subscribe_in(&password, window, |screen, _, event, window, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        screen.unlock(window, cx);
                    }
                }),
                cx.subscribe_in(&auto_locker, window, |screen, _, _: &Slept, window, cx| {
                    screen.ask_after_sleep(cx);
                    screen.ask_by_itself(window, cx);
                }),
                // Unlike the field, it also gets the keys while the Vault is busy.
                cx.intercept_keystrokes(move |_, _, cx| {
                    let now = cx.background_executor().now();
                    // Fails when the Vault is open.
                    let _ = screen.update(cx, |screen, cx| {
                        // Whoever signs in has no field for anything secret.
                        if !matches!(screen.form, Form::Unlock) || !screen.is_synced(cx) {
                            screen.last_key = Some(now);
                        }
                    });
                }),
            ],
            vault,
            sessions,
            auto_locker,
            form: Form::Unlock,
            password,
            signing_in: SigningIn::No,
            focus_handle: cx.focus_handle(),
            too_short: false,
            has_new_password: false,
            was_removed,
            own_question: match is_locked_by_hand {
                true => OwnQuestion::AfterReturn,
                false => OwnQuestion::Due,
            },
            last_key: None,
        }
    }

    /// Asks for Quick Unlock if it is time for that.
    pub fn ask_by_itself(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.own_question == OwnQuestion::Due
            && matches!(self.form, Form::Unlock)
            && window.is_window_active()
            && !self.auto_locker.read(cx).is_asleep()
            && self.vault.read(cx).is_ready_for_quick_unlock()
        {
            self.ask_for_quick_unlock(cx);
        }
    }

    /// The computer goes to sleep or wakes up. The system may end a question that was open
    /// before, and the user would find only the button when they come back.
    fn ask_after_sleep(&mut self, cx: &mut Context<Self>) {
        let is_in_browser = matches!(self.signing_in, SigningIn::InBrowser { .. });
        if matches!(self.form, Form::Unlock) && !is_in_browser {
            self.own_question = OwnQuestion::Due;
            self.vault
                .update(cx, |vault, cx| vault.stop_asking_for_quick_unlock(cx));
        }
    }

    fn ask_for_quick_unlock(&mut self, cx: &mut Context<Self>) {
        self.own_question = OwnQuestion::Over;
        self.vault
            .update(cx, |vault, cx| vault.ask_for_quick_unlock(cx));
    }

    /// Gives the first field of the form the keyboard.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.form {
            Form::Unlock if self.is_synced(cx) => self.focus_handle.focus(window, cx),
            Form::Unlock => self
                .password
                .update(cx, |password, cx| password.focus(window, cx)),
            Form::ResetPassword(form) => form.update(cx, |form, cx| form.focus(window, cx)),
            Form::RecoveryCode(form) => form.update(cx, |form, cx| form.focus(window, cx)),
            Form::Restore(form) => form.update(cx, |form, cx| form.focus(window, cx)),
            Form::StartOver(form) => form.update(cx, |form, cx| form.focus(window, cx)),
        }
    }

    /// Whether there is a part of the Master Password or the Recovery Code that was not
    /// submitted, or the user has just pressed a key. The field may be empty then, because
    /// they are starting anew or the Vault is still busy with what they entered before.
    pub fn is_typing(&self, cx: &App) -> bool {
        let now = cx.background_executor().now();
        let is_pressing_keys = self
            .last_key
            .is_some_and(|at| now.duration_since(at) < TYPING_PAUSE);
        is_pressing_keys
            || match &self.form {
                Form::Unlock => !typed_secret(&self.password, cx).as_str().is_empty(),
                Form::RecoveryCode(form) => form.read(cx).is_typing(cx),
                _ => false,
            }
    }

    fn is_synced(&self, cx: &App) -> bool {
        self.vault.read(cx).sync_server().is_some()
    }

    fn show(&mut self, form: Form, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(form, Form::Unlock) {
            // The user has decided against it, and nothing may open the Vault underneath.
            self.vault
                .update(cx, |vault, cx| vault.stop_asking_for_quick_unlock(cx));
        }
        self.signing_in = SigningIn::No;
        self.form = form;
        self.focus(window, cx);
        cx.notify();
    }

    fn show_reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let vault = self.vault.clone();
        let form = cx.new(|cx| NewPasswordForm::new(vault, Purpose::Reset, window, cx));
        self.show(Form::ResetPassword(form), window, cx);
    }

    fn show_recovery_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (vault, screen) = (self.vault.clone(), cx.weak_entity());
        let unlock = move |code: RecoveryCode, cx: &mut App| {
            // The key in the credential store may be opening the Vault just now.
            if matches!(vault.read(cx).phase(), VaultPhase::Busy) {
                return None;
            }
            // Fails when the lock screen is gone.
            let _ = screen.update(cx, |screen, _| screen.last_key = None);
            let unlock = |vault: &mut VaultState, cx: &mut Context<_>| {
                vault.unlock_with_recovery_code(code, cx)
            };
            let unlocked = vault.update(cx, unlock);
            Some(cx.spawn(async move |_| {
                unlocked.await.map_err(|error| match error {
                    VaultError::WrongSecret => WRONG_RECOVERY_CODE.to_owned(),
                    _ => explain(error),
                })
            }))
        };
        let labels = ["Unlock", "Unlocking…"];
        let form = cx.new(|cx| RecoveryCodeForm::new(labels, unlock, window, cx));
        self.show(Form::RecoveryCode(form), window, cx);
    }

    fn show_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (vault, sessions) = (self.vault.clone(), self.sessions.clone());
        let form = cx.new(|cx| RestoreForm::new(vault, sessions, window, cx));
        self.show(Form::Restore(form), window, cx);
    }

    fn show_start_over(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let vault = self.vault.clone();
        let form = cx.new(|cx| StartOverForm::new(vault, window, cx));
        self.show(Form::StartOver(form), window, cx);
    }

    fn unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = typed_secret(&self.password, cx);
        if self.is_busy(cx) || typed.as_str().is_empty() {
            return;
        }
        self.password
            .update(cx, |password, cx| password.set_value("", window, cx));
        self.last_key = None;
        // The button may have it.
        self.focus(window, cx);
        let password = Password::new(typed.as_str());
        self.too_short = password.is_err();
        if let Ok(password) = password {
            self.vault
                .update(cx, |vault, cx| vault.unlock(password, cx))
                .detach();
        }
        cx.notify();
    }

    fn sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.vault.update(cx, |vault, cx| vault.sign_in(cx)) else {
            return;
        };
        // Coming back from the browser is no reason to ask for something else.
        self.own_question = OwnQuestion::Over;
        let ended = cx.subscribe(&view, |screen, _, ended: &SignInEnded, cx| {
            screen.unlock_signed_in(ended, cx);
        });
        self.signing_in = SigningIn::InBrowser {
            view,
            _ended: ended,
        };
        // The button is gone.
        self.focus(window, cx);
        cx.notify();
    }

    fn unlock_signed_in(&mut self, ended: &SignInEnded, cx: &mut Context<Self>) {
        cx.notify();
        self.signing_in = SigningIn::No;
        let secret = match unlock_secret(ended.0.clone()) {
            Ok(secret) => secret,
            Err(problem) => {
                self.signing_in = SigningIn::Failed(problem);
                return;
            }
        };
        let unlocked = self
            .vault
            .update(cx, |vault, cx| vault.unlock_with_secret(secret, cx));
        cx.spawn(async move |screen, cx| {
            // The Vault tells about any other problem.
            if unlocked.await == Err(VaultError::WrongSecret) {
                // Fails when the window is gone.
                let _ = screen.update(cx, |screen, cx| {
                    screen.signing_in = SigningIn::Failed(OTHER_SECRET);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn is_busy(&self, cx: &Context<Self>) -> bool {
        matches!(self.vault.read(cx).phase(), VaultPhase::Busy)
    }
}

impl LockScreen {
    fn unlock_form(&self, cx: &mut Context<Self>) -> Div {
        let is_synced = self.is_synced(cx);
        let is_busy = self.is_busy(cx);
        let vault = self.vault.read(cx);
        let is_asking = vault.is_asking_for_quick_unlock();
        let quick_unlock = vault.has_quick_unlock().then(|| {
            Button::new("quick-unlock")
                .label("Use Quick Unlock")
                .disabled(is_busy || is_asking)
                .on_click(cx.listener(|screen, _, window, cx| {
                    if matches!(screen.signing_in, SigningIn::Failed(_)) {
                        screen.signing_in = SigningIn::No;
                    }
                    // Pressing the button is not typing.
                    screen.last_key = None;
                    screen.ask_for_quick_unlock(cx);
                    // The button has it now.
                    screen.focus(window, cx);
                }))
        });
        let quick_unlock_problem = vault
            .quick_unlock_problem()
            .map(|problem| problem.explain(is_synced));
        let progress_text = if is_busy {
            Some("Unlocking…")
        } else if matches!(self.signing_in, SigningIn::InBrowser { .. }) {
            // That shows its own.
            None
        } else if vault.is_asking_for_key() {
            Some("Looking for the key in the credential store of the system…")
        } else if is_asking && is_synced {
            Some("Confirm with your fingerprint, or sign in.")
        } else if is_asking {
            Some("Confirm with your fingerprint, or enter your master password.")
        } else {
            None
        };
        let form = vault_form("CryTerm is locked").when(self.has_new_password, |form| {
            form.child(hint(
                "The new master password is set. Unlock the vault with it to see the new \
                 recovery code.",
            ))
        });
        let form = form.when(self.was_removed, |form| {
            let text = "Another device of yours has removed this one. Only the recovery code \
                        opens the vault here now.";
            form.child(named_problem("was-removed", text))
        });
        let form = match is_synced {
            true => self.sign_in_parts(form, cx),
            false => self.password_parts(form, cx),
        };
        let other_way = match is_synced {
            true => Button::new("use-recovery-code")
                .label("Use the recovery code")
                .on_click(cx.listener(|screen, _, window, cx| {
                    screen.show_recovery_code(window, cx);
                })),
            false => Button::new("forgot-password")
                .label("Forgot your password?")
                .on_click(cx.listener(|screen, _, window, cx| {
                    screen.show_reset(window, cx);
                })),
        };
        form.children(quick_unlock)
            .children(self.problem(cx).map(problem))
            .children(
                quick_unlock_problem.map(|problem| named_problem("quick-unlock-problem", problem)),
            )
            .children(progress_text.map(progress))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(other_way.link().disabled(is_busy))
                    .child(
                        Button::new("restore-backup")
                            .link()
                            .label("Restore a backup")
                            .disabled(is_busy)
                            .on_click(cx.listener(|screen, _, window, cx| {
                                screen.show_restore(window, cx);
                            })),
                    )
                    .child(
                        Button::new("start-over")
                            .link()
                            .label("Start over")
                            .disabled(is_busy)
                            .on_click(cx.listener(|screen, _, window, cx| {
                                screen.show_start_over(window, cx);
                            })),
                    ),
            )
    }

    fn password_parts(&self, form: Div, cx: &mut Context<Self>) -> Div {
        let is_busy = self.is_busy(cx);
        form.child(password_field(
            "Master password",
            &self.password,
            InputContentType::Password,
            is_busy,
        ))
        .child(
            Button::new("unlock")
                .primary()
                .label("Unlock")
                .disabled(is_busy)
                .on_click(cx.listener(|screen, _, window, cx| screen.unlock(window, cx))),
        )
    }

    fn sign_in_parts(&self, form: Div, cx: &mut Context<Self>) -> Div {
        match &self.signing_in {
            SigningIn::InBrowser { view, .. } => form.child(view.clone()).child(
                Button::new("cancel-sign-in")
                    .label("Cancel")
                    .on_click(cx.listener(|screen, _, window, cx| {
                        screen.show(Form::Unlock, window, cx);
                    })),
            ),
            SigningIn::No | SigningIn::Failed(_) => form.child(
                Button::new("sign-in-to-unlock")
                    .primary()
                    .label("Sign in to unlock")
                    .disabled(self.is_busy(cx))
                    .on_click(cx.listener(|screen, _, window, cx| screen.sign_in(window, cx))),
            ),
        }
    }

    /// Why the Vault is still locked.
    fn problem(&self, cx: &App) -> Option<String> {
        let vault = self.vault.read(cx);
        let VaultPhase::Locked(error) = vault.phase() else {
            return None;
        };
        if !self.is_synced(cx) {
            // What keeps the Vault from opening matters more.
            let error = error.or(self.too_short.then_some(VaultError::WrongSecret));
            return error.map(explain);
        }
        if let SigningIn::Failed(problem) = self.signing_in {
            let other_ways = match vault.has_quick_unlock() {
                true => "Quick Unlock and the recovery code still open the vault.",
                false => "The recovery code still opens the vault.",
            };
            return Some(format!("{problem} {other_ways}"));
        }
        // Whoever has entered a wrong secret has been told already.
        error
            .filter(|error| *error != VaultError::WrongSecret)
            .map(explain)
    }

    fn back_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("back-to-unlocking")
            .label("Back")
            .disabled(self.is_busy(cx))
            .on_click(cx.listener(|screen, _, window, cx| {
                screen.show(Form::Unlock, window, cx);
            }))
    }
}

impl Render for LockScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let form = match &self.form {
            Form::Unlock => self.unlock_form(cx),
            Form::ResetPassword(form) => vault_form("Reset your master password")
                .child(hint(
                    "Choose a new master password with at least 12 characters. You also get a \
                     new recovery code, and this one stops working.",
                ))
                .child(form.clone())
                .child(self.back_button(cx)),
            Form::RecoveryCode(form) => vault_form("Use your recovery code")
                .child(hint(
                    "It opens the vault without the sync server, and you can use it again later.",
                ))
                .child(form.clone())
                .child(self.back_button(cx)),
            Form::Restore(form) => vault_form(form.read(cx).title())
                .child(form.clone())
                .child(self.back_button(cx)),
            Form::StartOver(form) => vault_form("Start over")
                .child(hint(match self.is_synced(cx) {
                    true => {
                        "This deletes the vault on this device and ends all sessions. What has \
                         not been synced yet is lost for good."
                    }
                    false => {
                        "This deletes the vault with all hosts, keys and passwords in it for \
                         good, and ends all sessions. After that you create a new vault."
                    }
                }))
                .child(form.clone())
                .child(self.back_button(cx)),
        };
        let has_no_field = matches!(self.form, Form::Unlock) && self.is_synced(cx);
        div()
            .id("lock-screen")
            .test_support()
            // Otherwise a click beside the field would take the keyboard from it.
            .when(has_no_field, |screen| {
                screen.track_focus(&self.focus_handle)
            })
            .size_full()
            .flex()
            .child(form)
    }
}
