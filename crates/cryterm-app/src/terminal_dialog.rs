use cryterm_vault::OwnTerminalSettings;
use gpui_kit::{
    App, Context, DismissEvent, Entity, EventEmitter, IntoElement, Pixels, Render, SharedString,
    Window, prelude::*, px,
};

use crate::{
    AreaContext,
    form_dialog::{DialogForm, OnResult, open_form},
    terminal_settings_form::{Scope, TerminalSettingsForm},
};

/// Chooses the Terminal Settings that a Host has of its own.
struct TerminalDialog {
    form: Entity<TerminalSettingsForm>,
    on_apply: OnResult<OwnTerminalSettings>,
}

pub(crate) fn open_terminal_dialog(
    title: impl Into<SharedString>,
    own: OwnTerminalSettings,
    on_apply: OnResult<OwnTerminalSettings>,
    context: &AreaContext,
    window: &mut Window,
    cx: &mut App,
) {
    let vault = context.vault.clone();
    let form = cx.new(|cx| TerminalSettingsForm::new(vault, own, Scope::Host, window, cx));
    let dialog = cx.new(|_| TerminalDialog { form, on_apply });
    let sessions = context.sessions.clone();
    open_form(title, ("Apply", "Cancel"), dialog, sessions, window, cx);
}

impl DialogForm for TerminalDialog {
    /// Has room for 80 columns of the usual size.
    const WIDTH: Option<Pixels> = Some(px(780.));

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = self.form.read(cx).chosen().clone();
        (self.on_apply)(chosen, window, cx);
        cx.emit(DismissEvent);
    }
}

impl EventEmitter<DismissEvent> for TerminalDialog {}

impl Render for TerminalDialog {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        self.form.clone()
    }
}
