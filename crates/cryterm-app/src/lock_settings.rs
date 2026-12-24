use cryterm_ui::tokens;
use cryterm_vault::AutoLock;
use gpui_kit::{
    App, Context, Entity, IntoElement, Render, Role, Subscription, Task, TestSupportExt, Window,
    component::{
        input::{InputEvent, InputState, NumberInput},
        radio::{Radio, RadioGroup},
    },
    div,
    prelude::*,
    px,
};

use crate::{
    AreaContext, Sessions, VaultEvent, VaultState,
    question::{Question, answer, ask},
    vault_form::progress,
    vault_state::KeyStoreStatus,
};

/// Chooses when the Vault locks by itself. Whatever is chosen or typed applies
/// at once.
pub(crate) struct LockSettings {
    vault: Entity<VaultState>,
    sessions: Entity<Sessions>,
    /// What is shown, also while it is still being written.
    chosen: Option<AutoLock>,
    minutes: Entity<InputState>,
    /// Only the last change matters. Without its task the Vault goes on.
    _saving: Option<Task<()>>,
    _subscriptions: [Subscription; 3],
}

impl LockSettings {
    pub fn new(context: AreaContext, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let vault = context.vault;
        let minutes = cx.new(|cx| {
            InputState::new(window, cx)
                .validate(|text, _| parse_minutes(text).is_some())
                .step(1.)
                .min(1.)
                .max(60.)
        });
        Self {
            _subscriptions: [
                cx.observe_in(&vault, window, |settings, _, window, cx| {
                    settings.follow_vault(window, cx);
                }),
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
            sessions: context.sessions,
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

    /// Shows the saved setting again if the Vault could not be kept open.
    fn follow_vault(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let vault = self.vault.read(cx);
        let saved = vault.contents().map(|contents| contents.settings.auto_lock);
        if self.chosen == Some(AutoLock::Never)
            && saved != self.chosen
            && !vault.is_about_to_be_kept_open()
        {
            self.show_saved(window, cx);
        }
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
        let saved = self
            .vault
            .update(cx, |vault, cx| vault.set_auto_lock(chosen, cx));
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

/// Tells what it means before anything changes.
fn ask_to_keep_open(settings: &LockSettings, window: &mut Window, cx: &mut Context<LockSettings>) {
    let question = Question {
        title: "Keep the vault open?".into(),
        description: "CryTerm puts the key of the vault into the credential store of the system \
                      and opens the vault with it, also after a restart, until you lock it \
                      yourself. From then on, the vault is only as safe as your user account and \
                      the disk encryption of this device. Whoever gets into your account, or reads \
                      a disk that is not encrypted, may get all your hosts, keys and passwords."
            .into(),
        is_production: false,
        details: None,
        yes: || answer("Keep it open"),
    };
    let on_yes = {
        let settings = cx.weak_entity();
        move |_: &mut Window, cx: &mut App| {
            // Fails when the window is gone.
            let _ = settings.update(cx, |settings, cx| {
                settings.chosen = Some(AutoLock::Never);
                settings._saving = None;
                settings.vault.update(cx, |vault, cx| vault.keep_open(cx));
                cx.notify();
            });
        }
    };
    ask(question, on_yes, settings.sessions.clone(), window, cx);
}

/// `None` if the Vault cannot lock after such a time.
fn parse_minutes(text: &str) -> Option<u8> {
    text.parse()
        .ok()
        .filter(|minutes| (1..=60).contains(minutes))
}

impl Render for LockSettings {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vault = self.vault.read(cx);
        let status = vault.key_store_status();
        let is_waiting = vault.is_about_to_be_kept_open();
        let selected = match self.chosen {
            Some(AutoLock::AfterMinutes(_)) => Some(0),
            Some(AutoLock::WhenQuitting) => Some(1),
            // Without a store, the Vault does not stay open.
            Some(AutoLock::Never) if status != KeyStoreStatus::Missing => Some(2),
            Some(AutoLock::Never) | None => None,
        };
        let choices = RadioGroup::vertical("auto-lock")
            .child(Radio::new("after-inactivity").label("After inactivity"))
            .child(Radio::new("when-quitting").label("When CryTerm quits"))
            .child(
                Radio::new("only-by-hand")
                    .label("Only when I lock it")
                    .disabled(status != KeyStoreStatus::Ready),
            )
            .selected_index(selected)
            .on_change(cx.listener(|settings, index, window, cx| {
                let chosen = match index {
                    0 => AutoLock::AfterMinutes(
                        parse_minutes(&settings.minutes.read(cx).value())
                            .unwrap_or(AutoLock::DEFAULT_MINUTES),
                    ),
                    1 => AutoLock::WhenQuitting,
                    _ => {
                        if settings.chosen != Some(AutoLock::Never) {
                            ask_to_keep_open(settings, window, cx);
                        }
                        return;
                    }
                };
                settings.choose(chosen, window, cx);
            }));
        let store_hint = match status {
            KeyStoreStatus::Ready => None,
            KeyStoreStatus::Checking => Some("Waiting for the credential store of the system…"),
            KeyStoreStatus::Missing => Some(
                "CryTerm cannot stay unlocked after a restart here: that needs a credential store \
                 of the system for the key, and there is none it can use.",
            ),
        };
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
            Some(AutoLock::Never) if status != KeyStoreStatus::Missing => {
                named_hint("unattended-hint", ACCOUNT_IS_ENOUGH).into_any_element()
            }
            _ => named_hint("unattended-hint", UNATTENDED).into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(choices)
            .children(store_hint.map(|text| named_hint("key-store-hint", text)))
            .children(
                is_waiting.then(|| progress("Waiting for the credential store of the system…")),
            )
            .child(details)
    }
}

const UNATTENDED: &str = "Anyone who gets to this computer while CryTerm is running can use your \
                          vault and your sessions, also after the computer was asleep.";

const ACCOUNT_IS_ENOUGH: &str = "Anyone who gets into your user account on this computer can use \
                                 your vault and your sessions, also after a restart.";

fn named_hint(id: &'static str, text: &'static str) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .role(Role::Label)
        .aria_label(text)
        .text_color(tokens::TEXT_MUTED)
        .child(text)
}
