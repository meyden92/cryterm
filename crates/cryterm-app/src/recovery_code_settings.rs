use cryterm_ui::tokens;
use gpui_kit::{
    App, Context, IntoElement, Render, Window,
    component::{
        Disableable,
        button::{Button, ButtonVariants},
    },
    div,
    prelude::*,
};

use crate::{
    AreaContext, SyncState,
    question::{Question, ask},
    vault_form::progress,
};

/// Gives a synced Vault a new Recovery Code.
pub(crate) struct RecoveryCodeSettings {
    context: AreaContext,
}

impl RecoveryCodeSettings {
    pub fn new(context: AreaContext, cx: &mut Context<Self>) -> Self {
        cx.observe(&context.vault, |_, _, cx| cx.notify()).detach();
        Self { context }
    }

    fn ask(&self, window: &mut Window, cx: &mut App) {
        let question = Question {
            title: "Get a new recovery code?".into(),
            description: "The old one stops working. If you use Quick Unlock, switch it on again \
                          afterwards on every device, because the vault gets a new key."
                .into(),
            is_production: false,
            details: None,
            yes: || {
                let button = Button::new("get-recovery-code");
                button.primary().label("Get a new code")
            },
        };
        let sync = self.context.sync.clone();
        let on_yes =
            move |_: &mut Window, cx: &mut App| sync.update(cx, SyncState::new_recovery_code);
        ask(question, on_yes, self.context.sessions.clone(), window, cx);
    }
}

impl Render for RecoveryCodeSettings {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_coming = self.context.vault.read(cx).is_getting_new_key();
        let button = Button::new("new-recovery-code")
            .label("New recovery code…")
            .disabled(is_coming)
            .on_click(cx.listener(|settings, _, window, cx| settings.ask(window, cx)));
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(div().flex().child(button))
            .when(is_coming, |settings| {
                settings.child(progress(
                    "Waiting for the sync server. Until it has answered, the old code works.",
                ))
            })
    }
}
