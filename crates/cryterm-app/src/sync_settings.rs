use cryterm_sync::Stopped;
use cryterm_ui::tokens;
use gpui_kit::{
    AnyElement, Context, Entity, IntoElement, Render, Role, Subscription, TestSupportExt, Window,
    component::button::{Button, ButtonVariants},
    div,
    prelude::*,
};

use crate::{
    AreaContext, SyncState, VaultState,
    join_view::{JoinView, Joined},
    sign_in_view::{SignInEnded, SignInView},
    sync_texts::{describe, unlock_secret, why_stopped},
    turn_on_sync::TurnOnSync,
    vault_form::{named_problem, problem},
};

/// Turns the sync on, and shows how it is going after that.
pub(crate) struct SyncSettings {
    vault: Entity<VaultState>,
    sync: Entity<SyncState>,
    turn_on: Entity<TurnOnSync>,
    /// While the user signs in again.
    signing_in: Option<(Entity<SignInView>, Subscription)>,
    /// Why that has not worked.
    not_signed_in: Option<&'static str>,
    /// Once this device has needed an approval. It still tells how the last one has ended
    /// after the Vault was locked meanwhile.
    joining: Option<(Entity<JoinView>, Subscription)>,
    _changes: Subscription,
}

impl SyncSettings {
    pub fn new(context: &AreaContext, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let vault = context.vault.clone();
        Self {
            turn_on: cx.new(|cx| TurnOnSync::new(vault.clone(), window, cx)),
            vault,
            signing_in: None,
            not_signed_in: None,
            joining: None,
            _changes: cx.observe(&context.sync, |settings, sync, cx| {
                let stopped = sync.read(cx).stopped();
                // It goes on, or the Vault has locked.
                if stopped.is_none() {
                    settings.signing_in = None;
                    settings.not_signed_in = None;
                }
                if stopped == Some(Stopped::NeedsApproval) && settings.joining.is_none() {
                    settings.offer_joining(cx);
                }
                cx.notify();
            }),
            sync: context.sync.clone(),
        }
    }

    fn offer_joining(&mut self, cx: &mut Context<Self>) {
        let view = cx.new(|cx| JoinView::new(self.vault.clone(), None, cx));
        let joined = cx.subscribe(&view, |settings, _, _: &Joined, cx| {
            settings.joining = None;
            settings.sync.update(cx, SyncState::try_again);
        });
        self.joining = Some((view, joined));
    }

    fn sign_in(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.vault.update(cx, |vault, cx| vault.sign_in(cx)) else {
            return;
        };
        let ended = cx.subscribe(&view, |settings, _, ended: &SignInEnded, cx| {
            settings.signing_in = None;
            // Only that it has worked counts here.
            match unlock_secret(ended.0.clone()) {
                Ok(_) => settings.sync.update(cx, SyncState::try_again),
                Err(problem) => settings.not_signed_in = Some(problem),
            }
            cx.notify();
        });
        self.signing_in = Some((view, ended));
        self.not_signed_in = None;
        cx.notify();
    }

    /// What the user can do here about the reason why the sync has stopped.
    fn way_on(&self, reason: Stopped, cx: &mut Context<Self>) -> Option<AnyElement> {
        let way_on = div().flex().flex_col().gap(tokens::SPACE_M);
        if let Some((view, _)) = &self.signing_in {
            let cancel = cx.listener(|settings, _, _, cx| {
                settings.signing_in = None;
                cx.notify();
            });
            let cancel = Button::new("cancel-signing-in-again")
                .label("Cancel")
                .on_click(cancel);
            let way_on = way_on.child(view.clone()).child(div().flex().child(cancel));
            return Some(way_on.into_any_element());
        }
        let button = match reason {
            Stopped::SignedOut => Button::new("sign-in-again")
                .label("Sign in again")
                .on_click(cx.listener(|settings, _, _, cx| settings.sign_in(cx))),
            Stopped::UpdateServer | Stopped::TooLarge => Button::new("try-sync-again")
                .label("Try again")
                .on_click(cx.listener(|settings, _, _, cx| {
                    settings.sync.update(cx, SyncState::try_again);
                })),
            _ => return None,
        };
        let way_on = way_on
            .children(
                self.not_signed_in
                    .map(|text| named_problem("sign-in-problem", text)),
            )
            .child(div().flex().child(button.primary()));
        Some(way_on.into_any_element())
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
        let stopped = sync.stopped();
        let (text, is_problem) = match (stopped, sync.status()) {
            (Some(Stopped::NeedsApproval), _) => {
                let view = self.joining.iter().map(|(view, _)| view.clone());
                return settings.child(server).children(view);
            }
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
        settings
            .child(server)
            .child(status)
            .children(stopped.and_then(|reason| self.way_on(reason, cx)))
    }
}
