use gpui_kit::{
    Context, Entity, IntoElement, Render, Subscription, TestSupportExt, Window,
    component::{
        Disableable,
        button::{Button, ButtonVariants},
    },
    div,
    prelude::*,
};

use crate::{
    Sessions, VaultEvent, VaultPhase, VaultState,
    new_password_form::{NewPasswordForm, Purpose},
    restore_form::RestoreForm,
    vault_form::{hint, vault_form},
};

/// All that the window shows while there is no Vault.
pub(crate) struct Setup {
    vault: Entity<VaultState>,
    sessions: Entity<Sessions>,
    form: Form,
    _subscriptions: [Subscription; 2],
}

enum Form {
    Create(Entity<NewPasswordForm>),
    Restore(Entity<RestoreForm>),
}

impl Setup {
    /// Takes the keyboard.
    pub fn new(
        vault: Entity<VaultState>,
        sessions: Entity<Sessions>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            _subscriptions: [
                cx.observe(&vault, |_, _, cx| cx.notify()),
                cx.subscribe_in(&vault, window, |setup, _, event, window, cx| {
                    if *event == VaultEvent::RestoringStopped {
                        setup.show_create(window, cx);
                    }
                }),
            ],
            form: Self::create_form(&vault, window, cx),
            vault,
            sessions,
        }
    }

    /// Takes the keyboard.
    fn create_form(
        vault: &Entity<VaultState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Form {
        let form = cx.new(|cx| NewPasswordForm::new(vault.clone(), Purpose::Create, window, cx));
        form.update(cx, |form, cx| form.focus(window, cx));
        Form::Create(form)
    }

    fn show_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form = Self::create_form(&self.vault, window, cx);
        cx.notify();
    }

    fn show_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (vault, sessions) = (self.vault.clone(), self.sessions.clone());
        let form = cx.new(|cx| RestoreForm::new(vault, sessions, window, cx));
        form.update(cx, |form, cx| form.focus(window, cx));
        self.form = Form::Restore(form);
        cx.notify();
    }
}

impl Render for Setup {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_busy = matches!(self.vault.read(cx).phase(), VaultPhase::Busy);
        let form = match &self.form {
            Form::Create(form) => vault_form("Create your vault")
                .child(hint(
                    "It keeps your hosts and keys encrypted on this device. Choose a master \
                     password with at least 12 characters to open it.",
                ))
                .child(form.clone())
                .child(
                    div().flex().child(
                        Button::new("restore-backup")
                            .link()
                            .label("Restore a backup")
                            .disabled(is_busy)
                            .on_click(cx.listener(|setup, _, window, cx| {
                                setup.show_restore(window, cx);
                            })),
                    ),
                ),
            Form::Restore(form) => vault_form(form.read(cx).title()).child(form.clone()).child(
                Button::new("back-to-setup")
                    .label("Back")
                    .disabled(is_busy)
                    .on_click(cx.listener(|setup, _, window, cx| setup.show_create(window, cx))),
            ),
        };
        div()
            .id("setup")
            .test_support()
            .size_full()
            .flex()
            .child(form)
    }
}
