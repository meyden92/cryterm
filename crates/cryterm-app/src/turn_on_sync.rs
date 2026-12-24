use std::mem;

use cryterm_sync::SignInFor;
use cryterm_sync_protocol::{ServerAddress, SignedIn};
use cryterm_ui::tokens;
use cryterm_vault::{DeviceKeys, JoinSync, RecoveryCode};
use gpui_kit::{
    AnyElement, Context, Entity, FocusHandle, IntoElement, Render, Subscription, Window,
    component::{
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
    },
    div,
    prelude::*,
};

use crate::{
    VaultEvent, VaultState,
    join_view::{JoinView, Joined},
    recovery_code_view::{Confirmed, RecoveryCodeView},
    sign_in_view::{SignInEnded, SignInView},
    sync_texts::{TURNED_DOWN, why_no_address, why_not_signed_in},
    vault_form::{problem, progress},
    vault_state::explain,
};

const CODE_HINT: &str = "It opens the vault when you cannot sign in, and brings it to a new \
     device when you have no other one left. CryTerm shows it only now. If you lose it and all \
     your devices, nobody can open the vault.";

/// Turns the sync on for the open Vault, or for a new one if there is none. Until the
/// user has written the Recovery Code down, nothing has changed.
pub(crate) struct TurnOnSync {
    vault: Entity<VaultState>,
    address: Entity<InputState>,
    step: Step,
    problem: Option<String>,
    /// Tells whether the user is still here when the browser is done.
    focus_handle: FocusHandle,
    _subscriptions: [Subscription; 2],
}

enum Step {
    Address,
    SigningIn {
        view: Entity<SignInView>,
        server: ServerAddress,
        keys: DeviceKeys,
        _ended: Subscription,
    },
    WritingDown {
        view: Entity<RecoveryCodeView>,
        code: RecoveryCode,
        join: Box<JoinSync>,
        _confirmed: Subscription,
    },
    Saving,
    /// The user has a Vault on the server already.
    Joining {
        view: Entity<JoinView>,
        _joined: Subscription,
    },
}

impl TurnOnSync {
    pub fn new(vault: Entity<VaultState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let address = cx.new(|cx| InputState::new(window, cx).placeholder("sync.example.org"));
        Self {
            _subscriptions: [
                cx.subscribe_in(&address, window, |form, _, event, window, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        form.sign_in(window, cx);
                    }
                }),
                // It was meant for the former one.
                cx.subscribe_in(&vault, window, |form, _, event, _, cx| {
                    if *event == VaultEvent::Replaced {
                        form.show(Step::Address, cx);
                    }
                }),
            ],
            vault,
            address,
            step: Step::Address,
            problem: None,
            focus_handle: cx.focus_handle(),
        }
    }

    /// Whether it shows the Recovery Code, which has a title of its own.
    pub fn shows_code(&self) -> bool {
        matches!(self.step, Step::WritingDown { .. })
    }

    /// Whether there is nothing to cancel.
    pub fn is_at_start(&self) -> bool {
        matches!(self.step, Step::Address)
    }

    /// Gives the first field the keyboard.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.address
            .update(cx, |address, cx| address.focus(window, cx));
    }

    fn show(&mut self, step: Step, cx: &mut Context<Self>) {
        self.step = step;
        self.problem = None;
        cx.notify();
    }

    fn fail(&mut self, problem: impl Into<String>, cx: &mut Context<Self>) {
        self.show(Step::Address, cx);
        self.problem = Some(problem.into());
    }

    fn sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let server = match ServerAddress::parse(self.address.read(cx).value().as_ref()) {
            Ok(server) => server,
            Err(error) => return self.fail(why_no_address(error), cx),
        };
        let keys = DeviceKeys::random();
        let device = SignInFor::NewDevice {
            id: keys.id,
            public_key: keys.private_key.public_key(),
            unlock_secret: keys.unlock_secret.clone(),
        };
        let view = cx.new(|cx| SignInView::new(server.clone(), device, cx));
        let ended =
            cx.subscribe_in(
                &view,
                window,
                |form, _, ended: &SignInEnded, window, cx| match &ended.0 {
                    Ok(signed_in) => form.go_on(signed_in.clone(), window, cx),
                    Err(error) => form.fail(why_not_signed_in(*error), cx),
                },
            );
        let step = Step::SigningIn {
            view,
            server,
            keys,
            _ended: ended,
        };
        self.show(step, cx);
        self.focus_handle.focus(window, cx);
    }

    fn go_on(&mut self, signed_in: SignedIn, window: &mut Window, cx: &mut Context<Self>) {
        let Step::SigningIn { server, keys, .. } = mem::replace(&mut self.step, Step::Address)
        else {
            return;
        };
        let (token, vault) = match signed_in {
            SignedIn::Waiting { token, vault } => (token, vault),
            // Only a device that the server knows gets these.
            SignedIn::Unlock { .. } | SignedIn::Removed => {
                return self.fail(TURNED_DOWN, cx);
            }
        };
        let join = JoinSync {
            server,
            device_name: gethostname::gethostname().to_string_lossy().into_owned(),
            keys,
            token,
        };
        if vault.is_some() {
            return self.join(join, cx);
        }
        let code = RecoveryCode::random();
        let view = cx.new(|cx| RecoveryCodeView::new(code.clone(), CODE_HINT, window, cx));
        if self.focus_handle.contains_focused(window, cx) {
            view.update(cx, |view, cx| view.focus(window, cx));
        }
        let confirmed = cx.subscribe(&view, |form, _, _: &Confirmed, cx| form.save(cx));
        let step = Step::WritingDown {
            view,
            code,
            join: Box::new(join),
            _confirmed: confirmed,
        };
        self.show(step, cx);
    }

    fn join(&mut self, device: JoinSync, cx: &mut Context<Self>) {
        let vault = self.vault.clone();
        let view = cx.new(|cx| JoinView::new(vault, Some(device), cx));
        let joined = cx.subscribe(&view, |form, _, _: &Joined, cx| {
            form.show(Step::Address, cx);
        });
        let step = Step::Joining {
            view,
            _joined: joined,
        };
        self.show(step, cx);
    }

    /// From here on, the sync goes on by itself.
    fn save(&mut self, cx: &mut Context<Self>) {
        let Step::WritingDown { code, join, .. } = mem::replace(&mut self.step, Step::Saving)
        else {
            return;
        };
        cx.notify();
        let saved = self.vault.update(cx, |vault, cx| match vault.contents() {
            Some(_) => vault.enable_sync(*join, code, cx),
            None => vault.create_synced(*join, code, cx),
        });
        cx.spawn(async move |form, cx| {
            let result = saved.await;
            // Fails when the window shows the new Vault.
            let _ = form.update(cx, |form, cx| match result {
                Ok(()) => form.show(Step::Address, cx),
                Err(error) => form.fail(explain(error), cx),
            });
        })
        .detach();
    }

    fn cancel_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let cancel = Button::new("cancel-sync")
            .label("Cancel")
            .on_click(cx.listener(|form, _, _, cx| form.show(Step::Address, cx)));
        div().flex().child(cancel).into_any_element()
    }
}

impl Render for TurnOnSync {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let form = div()
            .track_focus(&self.focus_handle)
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M);
        let form = match &self.step {
            Step::Address => form
                .child(
                    Input::new(&self.address)
                        .aria_label("Address of the sync server")
                        .id("sync-address"),
                )
                .child(
                    div().flex().child(
                        Button::new("turn-on-sync")
                            .primary()
                            .label("Turn on sync…")
                            .on_click(cx.listener(|form, _, window, cx| form.sign_in(window, cx))),
                    ),
                ),
            Step::SigningIn { view, .. } => form.child(view.clone()).child(self.cancel_button(cx)),
            Step::WritingDown { view, .. } => {
                form.child(view.clone()).child(self.cancel_button(cx))
            }
            Step::Saving => form.child(progress("Turning the sync on…")),
            Step::Joining { view, .. } => form
                .child(view.clone())
                .children(view.read(cx).can_be_left().then(|| self.cancel_button(cx))),
        };
        form.children(self.problem.clone().map(problem))
    }
}
