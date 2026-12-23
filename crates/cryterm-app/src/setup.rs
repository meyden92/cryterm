use cryterm_vault::{Password, PasswordError, RecoveryCode};
use gpui_kit::{
    AnyElement, Context, Entity, EventEmitter, IntoElement, Render, SharedString, Subscription,
    Task, TestSupportExt, Window,
    component::{
        Disableable,
        button::{Button, ButtonVariants},
        input::{InputContentType, InputEvent, InputState},
    },
    div,
    prelude::*,
};

use crate::{
    VaultPhase, VaultState,
    recovery_code_view::{Confirmed, RecoveryCodeView},
    vault_form::{hint, password_field, problem, progress, typed_secret, vault_form},
    vault_state::explain,
};

/// The Vault has been created, and its Recovery Code written down.
pub(crate) struct SetupFinished;

/// Leads through creating the Vault.
pub(crate) struct Setup {
    vault: Entity<VaultState>,
    password: Entity<InputState>,
    repeated: Entity<InputState>,
    problem: Option<SharedString>,
    _creating: Option<Task<()>>,
    /// The second step.
    recovery_code: Option<Entity<RecoveryCodeView>>,
    _subscriptions: Vec<Subscription>,
}

impl Setup {
    /// Takes the keyboard.
    pub fn new(vault: Entity<VaultState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut field = |placeholder| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .placeholder(placeholder)
            })
        };
        let password = field("Master password");
        let repeated = field("Repeat the master password");
        password.update(cx, |password, cx| password.focus(window, cx));
        let subscriptions = vec![
            cx.observe(&vault, |_, _, cx| cx.notify()),
            cx.subscribe_in(&password, window, |setup, _, event, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    setup
                        .repeated
                        .update(cx, |repeated, cx| repeated.focus(window, cx));
                }
            }),
            cx.subscribe_in(&repeated, window, |setup, _, event, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    setup.create(window, cx);
                }
            }),
        ];
        Self {
            vault,
            password,
            repeated,
            problem: None,
            _creating: None,
            recovery_code: None,
            _subscriptions: subscriptions,
        }
    }

    /// Whatever takes its place now takes the code away from the user for good.
    pub fn shows_recovery_code(&self) -> bool {
        self.recovery_code.is_some()
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_busy(cx) {
            return;
        }
        let typed = typed_secret(&self.password, cx);
        let password = match Password::new(typed.as_str()) {
            Ok(password) => password,
            Err(PasswordError::TooShort) => {
                return self.reject("The master password needs at least 12 characters.", cx);
            }
        };
        if typed.as_str() != typed_secret(&self.repeated, cx).as_str() {
            return self.reject("The two passwords are not the same.", cx);
        }
        self.problem = None;
        for field in [&self.password, &self.repeated] {
            field.update(cx, |field, cx| field.set_value("", window, cx));
        }
        let created = self
            .vault
            .update(cx, |vault, cx| vault.create(password, cx));
        self._creating = Some(cx.spawn_in(window, async move |setup, cx| {
            let result = created.await;
            // Fails when the window is gone.
            let _ = setup.update_in(cx, |setup, window, cx| match result {
                Ok(recovery_code) => setup.show_recovery_code(recovery_code, window, cx),
                Err(error) => setup.reject(explain(error), cx),
            });
        }));
    }

    fn reject(&mut self, problem: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.problem = Some(problem.into());
        cx.notify();
    }

    fn show_recovery_code(
        &mut self,
        recovery_code: RecoveryCode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.new(|cx| RecoveryCodeView::new(recovery_code, window, cx));
        self._subscriptions
            .push(cx.subscribe(&view, |_, _, _: &Confirmed, cx| cx.emit(SetupFinished)));
        self.recovery_code = Some(view);
        cx.notify();
    }

    fn is_busy(&self, cx: &Context<Self>) -> bool {
        matches!(self.vault.read(cx).phase(), VaultPhase::Busy)
    }

    fn password_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_busy = self.is_busy(cx);
        let field =
            |label, state| password_field(label, state, InputContentType::NewPassword, is_busy);
        vault_form("Create your vault")
            .child(hint(
                "It keeps your hosts and keys encrypted on this device. Choose a master \
                 password with at least 12 characters to open it.",
            ))
            .child(field("Master password", &self.password))
            .child(field("Repeat the master password", &self.repeated))
            .child(
                Button::new("create-vault")
                    .primary()
                    .label("Create vault")
                    .disabled(is_busy)
                    .on_click(cx.listener(|setup, _, window, cx| setup.create(window, cx))),
            )
            .children(self.problem.clone().map(problem))
            .when(is_busy, |form| form.child(progress("Creating the vault…")))
            .into_any_element()
    }
}

impl EventEmitter<SetupFinished> for Setup {}

impl Render for Setup {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let step = match &self.recovery_code {
            Some(view) => view.clone().into_any_element(),
            None => self.password_step(cx),
        };
        div()
            .id("setup")
            .test_support()
            .size_full()
            .flex()
            .child(step)
    }
}
