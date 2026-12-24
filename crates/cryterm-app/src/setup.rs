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
    turn_on_sync::TurnOnSync,
    vault_form::{WIDTH, hint, named_problem, vault_form},
};

/// All that the window shows while there is no Vault.
pub(crate) struct Setup {
    vault: Entity<VaultState>,
    sessions: Entity<Sessions>,
    /// Another device has removed this one, so its Vault is gone.
    was_removed: bool,
    form: Form,
    _subscriptions: [Subscription; 2],
}

enum Form {
    Create(Entity<NewPasswordForm>),
    Restore(Entity<RestoreForm>),
    Sync(Entity<TurnOnSync>),
}

impl Setup {
    /// Takes the keyboard.
    pub fn new(
        vault: Entity<VaultState>,
        sessions: Entity<Sessions>,
        was_removed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            was_removed,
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

    fn show_sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = cx.new(|cx| TurnOnSync::new(self.vault.clone(), window, cx));
        form.update(cx, |form, cx| form.focus(window, cx));
        cx.observe(&form, |_, _, cx| cx.notify()).detach();
        self.form = Form::Sync(form);
        cx.notify();
    }

    fn back_button(is_busy: bool, cx: &mut Context<Self>) -> Button {
        Button::new("back-to-setup")
            .label("Back")
            .disabled(is_busy)
            .on_click(cx.listener(|setup, _, window, cx| setup.show_create(window, cx)))
    }
}

impl Render for Setup {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_busy = matches!(self.vault.read(cx).phase(), VaultPhase::Busy);
        let form = match &self.form {
            Form::Create(form) => vault_form("Create your vault")
                .when(self.was_removed, |view| {
                    let text = "Another device of yours has removed this one, so the vault here \
                                was deleted.";
                    view.child(named_problem("was-removed", text))
                })
                .child(hint(
                    "It keeps your hosts and keys encrypted on this device. Choose a master \
                     password with at least 12 characters to open it.",
                ))
                .child(form.clone())
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(
                            Button::new("restore-backup")
                                .link()
                                .label("Restore a backup")
                                .disabled(is_busy)
                                .on_click(cx.listener(|setup, _, window, cx| {
                                    setup.show_restore(window, cx);
                                })),
                        )
                        .child(
                            Button::new("set-up-sync")
                                .link()
                                .label("Sync with a server")
                                .disabled(is_busy)
                                .on_click(cx.listener(|setup, _, window, cx| {
                                    setup.show_sync(window, cx);
                                })),
                        ),
                ),
            Form::Restore(form) => vault_form(form.read(cx).title())
                .child(form.clone())
                .child(Self::back_button(is_busy, cx)),
            // It has the title of the Recovery Code.
            Form::Sync(form) if form.read(cx).shows_code(cx) => {
                div().w(WIDTH).m_auto().child(form.clone())
            }
            Form::Sync(form) => vault_form("Sync with a server")
                .child(hint(
                    "Enter the address of your sync server and sign in there. It keeps your vault \
                     the same on all your devices and cannot read it.",
                ))
                .child(form.clone())
                .when(form.read(cx).is_at_start(), |view| {
                    view.child(Self::back_button(is_busy, cx))
                }),
        };
        div()
            .id("setup")
            .test_support()
            .size_full()
            .flex()
            .child(form)
    }
}
