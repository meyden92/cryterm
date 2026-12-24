use cryterm_sync::{SignInFor, Stopped};
use cryterm_sync_protocol::{DeviceToken, SignedIn};
use cryterm_ui::tokens;
use cryterm_vault::DeviceKeys;
use gpui_kit::{
    AnyElement, Context, Entity, IntoElement, Render, Role, Subscription, TestSupportExt, Window,
    component::button::{Button, ButtonVariants},
    div,
    prelude::*,
};

use crate::{
    AreaContext, SyncState, VaultState,
    deletion_form::{DeletionConfirmed, DeletionForm},
    join_view::{JoinView, Joined},
    leave_sync::LeaveSync,
    sign_in_view::{SignInEnded, SignInView},
    sync_texts::{TURNED_DOWN, describe, unlock_secret, why_not_signed_in, why_stopped},
    turn_on_sync::TurnOnSync,
    vault_form::{named_problem, problem},
    vault_state::explain,
};

/// Turns the sync on, and shows how it is going after that.
pub(crate) struct SyncSettings {
    vault: Entity<VaultState>,
    sync: Entity<SyncState>,
    turn_on: Entity<TurnOnSync>,
    /// While the user signs in again.
    signing_in: Option<(Entity<SignInView>, Subscription)>,
    /// Why that has not worked.
    not_signed_in: Option<String>,
    /// Once this device has had no access to the Vault on the server. It still tells how
    /// the last attempt to get it has ended after the Vault was locked meanwhile.
    joining: Option<(Entity<JoinView>, Subscription)>,
    /// While the user may delete the Vault, because the server says that this device was
    /// removed.
    deleting: Option<(Entity<DeletionForm>, Subscription)>,
    leave: Entity<LeaveSync>,
    _changes: Subscription,
}

impl SyncSettings {
    pub fn new(context: &AreaContext, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let vault = context.vault.clone();
        Self {
            turn_on: cx.new(|cx| TurnOnSync::new(vault.clone(), window, cx)),
            leave: cx.new(|cx| LeaveSync::new(vault.clone(), context.sync.clone(), cx)),
            vault,
            signing_in: None,
            not_signed_in: None,
            joining: None,
            deleting: None,
            _changes: cx.observe(&context.sync, |settings, sync, cx| {
                let stopped = sync.read(cx).stopped();
                // It goes on, or the Vault has locked.
                if stopped.is_none() {
                    settings.signing_in = None;
                    settings.not_signed_in = None;
                    settings.deleting = None;
                }
                if let Some(reason @ (Stopped::NeedsApproval { .. } | Stopped::VaultDeleted)) =
                    stopped
                {
                    settings.offer_joining(reason, cx);
                }
                cx.notify();
            }),
            sync: context.sync.clone(),
        }
    }

    fn offer_joining(&mut self, reason: Stopped, cx: &mut Context<Self>) {
        if let Some((view, _)) = &self.joining {
            return view.update(cx, |view, _| view.set_reason(reason));
        }
        let view = cx.new(|cx| JoinView::new(self.vault.clone(), None, cx));
        view.update(cx, |view, _| view.set_reason(reason));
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
                Err(problem) => settings.not_signed_in = Some(problem.to_owned()),
            }
            cx.notify();
        });
        self.show_sign_in(view, ended, cx);
    }

    fn show_sign_in(
        &mut self,
        view: Entity<SignInView>,
        ended: Subscription,
        cx: &mut Context<Self>,
    ) {
        self.signing_in = Some((view, ended));
        self.not_signed_in = None;
        cx.notify();
    }

    /// Signs in as a new device, because the Sync Server does not know this one any more.
    fn sign_in_anew(&mut self, cx: &mut Context<Self>) {
        let Some(server) = self.vault.read(cx).sync_server().cloned() else {
            return;
        };
        let keys = DeviceKeys::random();
        let device = SignInFor::new_device(&keys);
        let view = cx.new(|cx| SignInView::new(server, device, cx));
        let ended = cx.subscribe(&view, move |settings, _, ended: &SignInEnded, cx| {
            settings.signing_in = None;
            match &ended.0 {
                Ok(SignedIn::Waiting { token, .. }) => {
                    settings.register_again(keys.clone(), token.clone(), cx);
                }
                // Only a device that the server knows gets these.
                Ok(SignedIn::Unlock { .. } | SignedIn::Removed) => {
                    settings.not_signed_in = Some(TURNED_DOWN.to_owned());
                }
                Err(error) => {
                    settings.not_signed_in = Some(why_not_signed_in(*error).to_owned());
                }
            }
            cx.notify();
        });
        self.show_sign_in(view, ended, cx);
    }

    fn register_again(&mut self, keys: DeviceKeys, token: DeviceToken, cx: &mut Context<Self>) {
        let registered = self
            .vault
            .update(cx, |vault, cx| vault.register_again(keys, token, cx));
        cx.spawn(async move |settings, cx| {
            let result = registered.await;
            // Fails when the window is gone.
            let _ = settings.update(cx, |settings, cx| {
                match result {
                    Ok(()) => settings.sync.update(cx, SyncState::try_again),
                    Err(error) => settings.not_signed_in = Some(explain(error)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn ask_to_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = cx.new(|cx| DeletionForm::new("Delete the vault", window, cx));
        form.update(cx, |form, cx| form.focus(window, cx));
        let confirmed = cx.subscribe(&form, |settings, _, _: &DeletionConfirmed, cx| {
            settings.vault.update(cx, VaultState::start_over).detach();
        });
        self.deleting = Some((form, confirmed));
        cx.notify();
    }

    /// What the user can do here about the reason why the sync has stopped.
    fn way_on(&self, reason: Stopped, cx: &mut Context<Self>) -> Option<AnyElement> {
        let way_on = div().flex().flex_col().gap(tokens::SPACE_M);
        let under_way = match (&self.signing_in, &self.deleting) {
            (Some((view, _)), _) => {
                Some(("cancel-signing-in-again", view.clone().into_any_element()))
            }
            (None, Some((form, _))) => Some(("cancel-deletion", form.clone().into_any_element())),
            (None, None) => None,
        };
        if let Some((cancel, view)) = under_way {
            let on_click = cx.listener(|settings, _, _, cx| {
                settings.signing_in = None;
                settings.deleting = None;
                cx.notify();
            });
            let cancel = Button::new(cancel).label("Cancel").on_click(on_click);
            let way_on = way_on.child(view).child(div().flex().child(cancel));
            return Some(way_on.into_any_element());
        }
        let button = match reason {
            Stopped::SignedOut => Button::new("sign-in-again")
                .label("Sign in again")
                .on_click(cx.listener(|settings, _, _, cx| settings.sign_in(cx))),
            Stopped::UnknownDevice => Button::new("sign-in-again")
                .label("Sign in again")
                .on_click(cx.listener(|settings, _, _, cx| settings.sign_in_anew(cx))),
            Stopped::UpdateServer | Stopped::TooLarge => Button::new("try-sync-again")
                .label("Try again")
                .on_click(cx.listener(|settings, _, _, cx| {
                    settings.sync.update(cx, SyncState::try_again);
                })),
            // Only what another device has proved deletes the Vault by itself.
            Stopped::Removed { .. } => Button::new("delete-removed")
                .label("Delete the vault here…")
                .on_click(cx.listener(|settings, _, window, cx| {
                    settings.ask_to_delete(window, cx);
                })),
            _ => return None,
        };
        let way_on = way_on
            .children(
                self.not_signed_in
                    .clone()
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
            let is_still_known = self.sync.read(cx).is_still_known();
            let still_known = is_still_known.then(|| {
                let text = "The sync is off on this device, but the server could not be told. Your \
                            other devices list this one until you remove it there.";
                named_problem("still-known", text)
            });
            return settings.children(still_known).child(self.turn_on.clone());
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
        let is_leaving = !self.leave.read(cx).is_at_start();
        let (text, is_problem) = match (stopped, sync.status()) {
            (Some(Stopped::NeedsApproval { .. } | Stopped::VaultDeleted), _) => {
                let join = self.joining.as_ref().map(|(view, _)| view);
                let can_leave = join.is_none_or(|view| view.read(cx).can_be_left());
                return settings
                    .child(server)
                    .children(join.filter(|_| !is_leaving).cloned())
                    .children(can_leave.then(|| self.leave.clone()));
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
        let stopped = stopped.filter(|_| !is_leaving);
        let can_leave = self.signing_in.is_none() && self.deleting.is_none();
        settings
            .child(server)
            .child(status)
            .children(stopped.and_then(|reason| self.way_on(reason, cx)))
            .children(can_leave.then(|| self.leave.clone()))
    }
}
