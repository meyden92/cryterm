use gpui_kit::{Context, Entity, IntoElement, Render, TestSupportExt, Window, div, prelude::*};

use crate::{
    VaultState,
    new_password_form::{NewPasswordForm, Purpose},
    vault_form::{hint, vault_form},
};

/// All that the window shows while there is no Vault.
pub(crate) struct Setup {
    form: Entity<NewPasswordForm>,
}

impl Setup {
    /// Takes the keyboard.
    pub fn new(vault: Entity<VaultState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let form = cx.new(|cx| NewPasswordForm::new(vault, Purpose::Create, window, cx));
        form.update(cx, |form, cx| form.focus(window, cx));
        Self { form }
    }
}

impl Render for Setup {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let form = vault_form("Create your vault")
            .child(hint(
                "It keeps your hosts and keys encrypted on this device. Choose a master \
                 password with at least 12 characters to open it.",
            ))
            .child(self.form.clone());
        div()
            .id("setup")
            .test_support()
            .size_full()
            .flex()
            .child(form)
    }
}
