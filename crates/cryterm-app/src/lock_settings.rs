use cryterm_ui::tokens;
use cryterm_vault::AutoLock;
use gpui_kit::{
    Context, Entity, IntoElement, Render, Role, Subscription, Task, TestSupportExt, Window,
    component::{
        input::{InputEvent, InputState, NumberInput},
        radio::{Radio, RadioGroup},
    },
    div,
    prelude::*,
    px,
};

use crate::{VaultEvent, VaultState};

/// Chooses when the Vault locks by itself. Whatever is chosen or typed applies
/// at once.
pub(crate) struct LockSettings {
    vault: Entity<VaultState>,
    /// What is shown, also while it is still being written.
    chosen: Option<AutoLock>,
    minutes: Entity<InputState>,
    /// Only the last change matters. Without its task the Vault goes on.
    _saving: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

impl LockSettings {
    pub fn new(vault: Entity<VaultState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let minutes = cx.new(|cx| {
            InputState::new(window, cx)
                .validate(|text, _| parse_minutes(text).is_some())
                .step(1.)
                .min(1.)
                .max(60.)
        });
        Self {
            _subscriptions: [
                cx.subscribe_in(&vault, window, |settings, _, event, window, cx| {
                    if *event == VaultEvent::Opened {
                        settings.show_saved(window, cx);
                    }
                }),
                cx.subscribe_in(&minutes, window, |settings, minutes, event, window, cx| {
                    let typed = parse_minutes(&minutes.read(cx).value());
                    match (event, typed) {
                        (InputEvent::Change, Some(typed)) => {
                            settings.choose(AutoLock::AfterMinutes(typed), window, cx);
                        }
                        (InputEvent::Blur, None) => settings.show_minutes(window, cx),
                        _ => {}
                    }
                }),
            ],
            vault,
            chosen: None,
            minutes,
            _saving: None,
        }
    }

    fn show_saved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let contents = self.vault.read(cx).contents();
        self.chosen = contents.map(|contents| contents.settings.auto_lock);
        self.show_minutes(window, cx);
        cx.notify();
    }

    /// Without a time in use, the field offers the one that a new Vault has.
    fn show_minutes(&self, window: &mut Window, cx: &mut Context<Self>) {
        let minutes = match self.chosen {
            Some(AutoLock::AfterMinutes(minutes)) => minutes,
            _ => AutoLock::DEFAULT_MINUTES,
        };
        self.minutes.update(cx, |field, cx| {
            field.set_value(minutes.to_string(), window, cx);
        });
    }

    fn choose(&mut self, chosen: AutoLock, window: &mut Window, cx: &mut Context<Self>) {
        if self.chosen == Some(chosen) {
            return;
        }
        self.chosen = Some(chosen);
        let saved = self.vault.update(cx, |vault, cx| {
            vault.change(move |contents| contents.settings.auto_lock = chosen, cx)
        });
        self._saving = Some(cx.spawn_in(window, async move |settings, cx| {
            // The window tells the reason.
            if saved.await.is_err() {
                // Fails when the window is gone.
                let _ = settings.update_in(cx, Self::show_saved);
            }
        }));
        cx.notify();
    }
}

/// `None` if the Vault cannot lock after such a time.
fn parse_minutes(text: &str) -> Option<u8> {
    text.parse()
        .ok()
        .filter(|minutes| (1..=60).contains(minutes))
}

impl Render for LockSettings {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Whatever else the Vault says stays until the user chooses.
        let selected = match self.chosen {
            Some(AutoLock::AfterMinutes(_)) => Some(0),
            Some(AutoLock::WhenQuitting) => Some(1),
            Some(AutoLock::Never) | None => None,
        };
        let choices = RadioGroup::vertical("auto-lock")
            .child(Radio::new("after-inactivity").label("After inactivity"))
            .child(Radio::new("when-quitting").label("When CryTerm quits"))
            .selected_index(selected)
            .on_change(cx.listener(|settings, index, window, cx| {
                let chosen = match index {
                    0 => AutoLock::AfterMinutes(
                        parse_minutes(&settings.minutes.read(cx).value())
                            .unwrap_or(AutoLock::DEFAULT_MINUTES),
                    ),
                    _ => AutoLock::WhenQuitting,
                };
                settings.choose(chosen, window, cx);
            }));
        let details = match self.chosen {
            Some(AutoLock::AfterMinutes(_)) => div()
                .flex()
                .items_center()
                .gap(tokens::SPACE_S)
                .child(div().id("minutes").test_support().w(px(120.)).child(
                    NumberInput::new(&self.minutes).accessibility_label("Minutes without input"),
                ))
                .child("minutes without input")
                .into_any_element(),
            _ => unattended_hint().into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(choices)
            .child(details)
    }
}

fn unattended_hint() -> impl IntoElement {
    let text = "Anyone who gets to this computer while CryTerm is running can use your vault and \
                your sessions, also after the computer was asleep.";
    div()
        .id("unattended-hint")
        .test_support()
        .role(Role::Label)
        .aria_label(text)
        .text_color(tokens::TEXT_MUTED)
        .child(text)
}
