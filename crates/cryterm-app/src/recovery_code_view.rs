use cryterm_ui::tokens;
use cryterm_vault::{RecoveryCode, SecretText};
use gpui_kit::{
    App, BorrowAppContext, Context, Entity, EventEmitter, Hsla, IntoElement, Render, Role,
    Subscription, TestSupportExt, Window,
    component::{
        ActiveTheme,
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
    },
    div,
    prelude::*,
};

use crate::{
    SecretClipboard,
    vault_form::{hint, problem, typed_secret, vault_form},
};

/// What the code of a synced Vault is for.
pub(crate) const SYNCED_CODE_HINT: &str = "It opens the vault when you cannot sign in, and brings \
     it to a new device when you have no other one left. CryTerm shows it only now. If you lose it \
     and all your devices, nobody can open the vault.";

/// The user has written the Recovery Code down.
pub(crate) struct Confirmed;

/// Shows a new Recovery Code until the user has typed a part of it back.
pub(crate) struct RecoveryCodeView {
    recovery_code: RecoveryCode,
    /// What the code is for.
    hint: &'static str,
    /// The index of the group to type back.
    asked: usize,
    typed: Entity<InputState>,
    is_wrong: bool,
    _typed_events: Subscription,
}

impl RecoveryCodeView {
    pub fn new(
        recovery_code: RecoveryCode,
        hint: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let random = getrandom::u32().expect("the operating system has random numbers");
        let asked = random as usize % recovery_code.groups().len();
        let typed = cx.new(|cx| InputState::new(window, cx));
        Self {
            _typed_events: cx.subscribe_in(&typed, window, |view, _, event, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    view.confirm(window, cx);
                }
            }),
            recovery_code,
            hint,
            asked,
            typed,
            is_wrong: false,
        }
    }

    /// Gives the field the keyboard.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.typed.update(cx, |typed, cx| typed.focus(window, cx));
    }

    /// As it is shown. Spaces do not matter when it is typed or pasted.
    fn copy(&self, cx: &mut App) {
        let code = SecretText::new(self.recovery_code.groups().join(" "));
        cx.update_global::<SecretClipboard, _>(|clipboard, cx| clipboard.copy(code, cx));
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = typed_secret(&self.typed, cx);
        let expected = self.recovery_code.groups();
        // Read as a part of a whole code, so that the same mistakes in typing are
        // forgiven.
        let mut groups = expected;
        groups[self.asked] = typed.as_str();
        let code = SecretText::new(groups.concat());
        let code = RecoveryCode::parse(code.as_str());
        if code.is_some_and(|code| code.groups() == expected) {
            cx.emit(Confirmed);
            return;
        }
        self.is_wrong = true;
        self.typed.update(cx, |typed, cx| {
            typed.set_value("", window, cx);
            typed.focus(window, cx);
        });
        cx.notify();
    }
}

impl EventEmitter<Confirmed> for RecoveryCodeView {}

impl Render for RecoveryCodeView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let groups = self.recovery_code.groups();
        let question = format!("Type group {} of the code to go on", self.asked + 1);
        vault_form("Write down your recovery code")
            .child(hint(self.hint))
            .child(
                div()
                    .id("recovery-code")
                    .test_support()
                    .role(Role::Label)
                    .aria_label(groups.join(" "))
                    .grid()
                    .grid_cols(4)
                    .gap(tokens::SPACE_M)
                    .p(tokens::SPACE_L)
                    .rounded(tokens::RADIUS_L)
                    .bg(Hsla::from(tokens::SURFACE))
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(tokens::FONT_SIZE_XL)
                    .children(groups.map(|group| div().text_center().child(group.to_owned()))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(tokens::SPACE_M)
                    .child(
                        Button::new("copy-recovery-code")
                            .label("Copy")
                            .on_click(cx.listener(|view, _, _, cx| view.copy(cx))),
                    )
                    .child(
                        div()
                            .text_color(tokens::TEXT_MUTED)
                            .child("CryTerm clears the clipboard after 30 seconds."),
                    ),
            )
            .child(
                div()
                    .id("asked-group")
                    .test_support()
                    .role(Role::Label)
                    .aria_label(question.clone())
                    .child(question.clone()),
            )
            .child(
                Input::new(&self.typed)
                    .aria_label(question)
                    .id("typed-group"),
            )
            .child(
                Button::new("confirm-recovery-code")
                    .primary()
                    .label("Continue")
                    .on_click(cx.listener(|view, _, window, cx| view.confirm(window, cx))),
            )
            .when(self.is_wrong, |form| {
                form.child(problem("This is not that group of the code."))
            })
    }
}
