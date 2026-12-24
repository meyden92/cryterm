use cryterm_vault::{Contents, OwnTerminalSettings, TerminalSettings};
use gpui_kit::{Context, Entity, IntoElement, Render, Subscription, Task, Window, prelude::*};

use crate::{
    VaultState,
    terminal_settings_form::{Chosen, Scope, TerminalSettingsForm},
};

/// The Terminal Settings that apply wherever a Host has no value of its own. Whatever is
/// chosen applies at once.
pub(crate) struct GlobalTerminalSettings {
    vault: Entity<VaultState>,
    form: Entity<TerminalSettingsForm>,
    /// Only the last change matters. Without its task the Vault goes on.
    saving: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

impl GlobalTerminalSettings {
    pub fn new(vault: Entity<VaultState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let own = all_of(TerminalSettings::default());
        let form =
            cx.new(|cx| TerminalSettingsForm::new(vault.clone(), own, Scope::Global, window, cx));
        Self {
            _subscriptions: [
                cx.observe_in(&vault, window, |settings, _, window, cx| {
                    settings.show_saved(window, cx);
                }),
                cx.subscribe_in(&form, window, |settings, _, Chosen(chosen), window, cx| {
                    settings.save(chosen.clone(), window, cx);
                }),
            ],
            vault,
            form,
            saving: None,
        }
    }

    /// Unless the user has chosen something that is still being written.
    fn show_saved(&self, window: &mut Window, cx: &mut Context<Self>) {
        let contents = self.vault.read(cx).contents();
        if let (Some(contents), None) = (contents, &self.saving) {
            let saved = all_of(contents.terminal.clone());
            self.form
                .update(cx, |form, cx| form.show(saved, window, cx));
        }
    }

    fn save(&mut self, chosen: OwnTerminalSettings, window: &Window, cx: &mut Context<Self>) {
        let change = move |contents: &mut Contents| {
            contents.terminal = chosen.over(&contents.terminal);
        };
        let saved = self.vault.update(cx, |vault, cx| vault.change(change, cx));
        self.saving = Some(cx.spawn_in(window, async move |settings, cx| {
            // The window tells why it has failed.
            let _ = saved.await;
            // Fails when the window is gone.
            let _ = settings.update_in(cx, |settings, window, cx| {
                settings.saving = None;
                settings.show_saved(window, cx);
            });
        }));
    }
}

fn all_of(settings: TerminalSettings) -> OwnTerminalSettings {
    let TerminalSettings {
        theme,
        font,
        font_size,
        cursor,
        backspace,
    } = settings;
    OwnTerminalSettings {
        theme: Some(theme),
        font: Some(font),
        font_size: Some(font_size),
        cursor: Some(cursor),
        backspace: Some(backspace),
    }
}

impl Render for GlobalTerminalSettings {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        self.form.clone()
    }
}
