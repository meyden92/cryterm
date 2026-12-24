use cryterm_sync::Stopped;
use cryterm_ui::tokens;
use gpui_kit::{
    Context, Entity, IntoElement, Render, Role, Subscription, TestSupportExt, Window, div,
    prelude::*,
};

use crate::{
    AreaContext, SyncState, VaultState,
    join_view::join_view,
    sync_texts::{describe, why_stopped},
    turn_on_sync::TurnOnSync,
    vault_form::problem,
};

/// Turns the sync on, and shows how it is going after that.
pub(crate) struct SyncSettings {
    vault: Entity<VaultState>,
    sync: Entity<SyncState>,
    turn_on: Entity<TurnOnSync>,
    _changes: Subscription,
}

impl SyncSettings {
    pub fn new(context: &AreaContext, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let vault = context.vault.clone();
        Self {
            turn_on: cx.new(|cx| TurnOnSync::new(vault.clone(), window, cx)),
            vault,
            _changes: cx.observe(&context.sync, |_, _, cx| cx.notify()),
            sync: context.sync.clone(),
        }
    }
}

impl Render for SyncSettings {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = div().flex().flex_col().gap(tokens::SPACE_M);
        let Some(server) = self.vault.read(cx).sync_server() else {
            return settings.child(self.turn_on.clone());
        };
        let label = |id: &'static str, role, text: String| {
            div()
                .id(id)
                .test_support()
                .role(role)
                .aria_label(text.clone())
                .child(text)
        };
        let server = label("sync-server", Role::Label, server.to_string());
        let sync = self.sync.read(cx);
        let (text, is_problem) = match (sync.stopped(), sync.status()) {
            (Some(Stopped::NeedsApproval), _) => return settings.child(server).child(join_view()),
            (Some(reason), _) => (why_stopped(reason).to_owned(), true),
            (None, Some(status)) => describe(status),
            (None, None) => return settings.child(server),
        };
        let status = match is_problem {
            true => problem(text).into_any_element(),
            false => label("sync-status", Role::Status, text)
                .text_color(tokens::TEXT_MUTED)
                .into_any_element(),
        };
        settings.child(server).child(status)
    }
}
