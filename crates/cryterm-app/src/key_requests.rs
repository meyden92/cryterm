//! What the Host of a session may do with the keys of the Vault that are
//! forwarded to it, and the bar that asks for them.

use std::{
    collections::{HashSet, VecDeque},
    sync::Arc,
};

use cryterm_ssh::{PublicKey, SignaturePrompt, SignaturePurpose, parse_private_key};
use cryterm_ui::tokens;
use cryterm_vault::{Host, KeyId, SshKey};
use gpui_kit::{
    ClickEvent, Context, Entity, FocusHandle, Hsla, IntoElement, KeyDownEvent, Render, Role,
    SharedString, Task, TestSupportExt, Window,
    component::{Sizable, button::Button},
    div,
    prelude::*,
};
use tracing::warn;

use crate::Hosts;

/// Approvals and open questions of one session after the other. Shows the oldest
/// question, or nothing.
pub(crate) struct KeyRequests {
    hosts: Entity<Hosts>,
    host_name: String,
    /// The keys that the Host knows about.
    forwarded: Vec<(KeyId, PublicKey)>,
    /// What the user has allowed until the session ends. The key itself is read
    /// again for every signature.
    allowed: HashSet<KeyId>,
    /// At most one for each key.
    open: VecDeque<KeyRequest>,
    last_number: usize,
    /// Gets the keyboard back after an answer.
    terminal: FocusHandle,
    bar: FocusHandle,
    deny: FocusHandle,
}

struct KeyRequest {
    number: usize,
    key: KeyId,
    prompt: SignaturePrompt,
    /// Takes the question back when the Host no longer waits.
    _withdrawn: Task<()>,
}

impl KeyRequests {
    pub fn new(hosts: Entity<Hosts>, terminal: FocusHandle, cx: &mut Context<Self>) -> Self {
        Self {
            hosts,
            host_name: String::new(),
            forwarded: Vec::new(),
            allowed: HashSet::new(),
            open: VecDeque::new(),
            last_number: 0,
            terminal,
            bar: cx.focus_handle(),
            deny: cx.focus_handle(),
        }
    }

    /// Begins a session in which nothing is allowed yet, and returns the keys that
    /// the Host gets to know.
    pub fn begin(&mut self, host: &Host, cx: &mut Context<Self>) -> Vec<PublicKey> {
        let hosts = self.hosts.read(cx);
        let keys = host.forwarded_keys.iter();
        let keys = keys.filter_map(|id| {
            let key = hosts.usable_key(*id, cx)?;
            match PublicKey::from_openssh(&key.public_key) {
                Ok(public) => Some((*id, public)),
                Err(_) => {
                    warn!("a public key in the vault cannot be read, so it is not forwarded");
                    None
                }
            }
        });
        self.forwarded = keys.collect();
        self.host_name.clone_from(&host.name);
        self.allowed.clear();
        self.open.clear();
        cx.notify();
        let keys = self.forwarded.iter();
        keys.map(|(_, key)| key.clone()).collect()
    }

    /// Whether the user has to decide something.
    pub fn is_asking(&self) -> bool {
        !self.open.is_empty()
    }

    /// Signs if the user has allowed it before, and asks otherwise.
    pub fn handle(&mut self, prompt: SignaturePrompt, window: &Window, cx: &mut Context<Self>) {
        let mut keys = self.forwarded.iter();
        let Some((id, _)) = keys.find(|(_, key)| key == prompt.key()) else {
            return prompt.refuse();
        };
        let id = *id;
        if self.usable_key(id, cx).is_none() {
            return prompt.refuse();
        }
        if self.allowed.contains(&id) {
            return self.sign(id, prompt, cx);
        }
        self.last_number += 1;
        let number = self.last_number;
        let withdrawn = prompt.withdrawn();
        self.open.push_back(KeyRequest {
            number,
            key: id,
            prompt,
            _withdrawn: cx.spawn_in(window, async move |requests, cx| {
                withdrawn.await;
                // Fails when the tab is gone.
                let _ = requests.update_in(cx, |requests, window, cx| {
                    requests.keep(|request| request.number != number, window, cx);
                });
            }),
        });
        cx.notify();
    }

    /// Refuses everything that is still open. What is allowed stays so.
    pub fn refuse_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keep(|_| false, window, cx);
    }

    /// Refuses what needs a key that is gone by now.
    pub fn review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let keys = self.open.iter().map(|request| request.key);
        let usable: HashSet<_> = keys
            .filter(|key| self.usable_key(*key, cx).is_some())
            .collect();
        self.keep(|request| usable.contains(&request.key), window, cx);
    }

    /// Dropping a request refuses it.
    fn keep(
        &mut self,
        keep: impl FnMut(&KeyRequest) -> bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shown = self.shown();
        self.open.retain(keep);
        self.leave(shown, window, cx);
    }

    fn shown(&self) -> Option<usize> {
        self.open.front().map(|request| request.number)
    }

    /// The next question does not get the keys that were meant for this one.
    fn leave(&mut self, shown: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if shown != self.shown() && self.bar.contains_focused(window, cx) {
            self.terminal.focus(window, cx);
        }
        cx.notify();
    }

    /// Gives the keyboard to the button that allows nothing.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_asking() {
            self.deny.focus(window, cx);
        }
    }

    fn answer(&mut self, allow: bool, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.shown();
        let Some(KeyRequest { key, prompt, .. }) = self.open.pop_front() else {
            return;
        };
        self.leave(shown, window, cx);
        if allow {
            self.allowed.insert(key);
            self.sign(key, prompt, cx);
        }
    }

    fn sign(&self, key: KeyId, prompt: SignaturePrompt, cx: &mut Context<Self>) {
        let key = self
            .hosts
            .update(cx, |hosts, cx| hosts.private_key(key, cx));
        cx.background_spawn(async move {
            let text = key.await.ok();
            let key = text.and_then(|text| parse_private_key(text.as_str(), None).ok());
            match key {
                Some(key) => prompt.sign_with(Arc::new(key)),
                None => warn!("refused a signature, because the vault has not given the key away"),
            }
        })
        .detach();
    }

    fn usable_key<'a>(&self, id: KeyId, cx: &'a Context<Self>) -> Option<&'a SshKey> {
        self.hosts.read(cx).usable_key(id, cx)
    }

    fn question(&self, request: &KeyRequest, cx: &Context<Self>) -> SharedString {
        let key = self.usable_key(request.key, cx);
        let key = key.map(|key| key.name.as_str()).unwrap_or_default();
        let purpose = match request.prompt.purpose() {
            SignaturePurpose::Login { user } => format!("to log in as {user}"),
            SignaturePurpose::Data { namespace } => format!("to sign data for {namespace}"),
            SignaturePurpose::Unknown => "for an unknown purpose".to_owned(),
        };
        format!(
            "“{}” wants to use the key “{key}” {purpose}",
            self.host_name
        )
        .into()
    }
}

impl Render for KeyRequests {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bar = self.open.front().map(|request| {
            let question = self.question(request, cx);
            let answer = |allow| {
                cx.listener(move |requests: &mut Self, event: &ClickEvent, window, cx| {
                    // The second click of a double click may meet the next question.
                    if event.click_count() == 1 {
                        requests.answer(allow, window, cx);
                    }
                })
            };
            let bar = div()
                .id("key-request")
                .test_support()
                .track_focus(&self.bar)
                .role(Role::Alert)
                .aria_label(question.clone())
                .on_key_down(cx.listener(|requests, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
                        cx.stop_propagation();
                        requests.terminal.focus(window, cx);
                    }
                }))
                // The terminal below gets no clicks.
                .occlude()
                .flex()
                .items_center()
                .gap(tokens::SPACE_S)
                .p(tokens::SPACE_S)
                .bg(Hsla::from(tokens::RAISED))
                .border_b_1()
                .border_color(tokens::BORDER_STRONG)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        // The end of the text comes from the Host.
                        .child(div().line_clamp(3).child(question))
                        .child(
                            div()
                                .text_size(tokens::FONT_SIZE_S)
                                .text_color(tokens::TEXT_MUTED)
                                .child("This applies until the session ends."),
                        ),
                )
                .child(
                    Button::new("deny-key-request")
                        .small()
                        .label("Deny")
                        .track_focus(&self.deny)
                        .on_click(answer(false)),
                )
                .child(
                    Button::new("allow-key-request")
                        .small()
                        .label("Allow")
                        .on_click(answer(true)),
                );
            // A press that began on one question is no click on the next one.
            div().id(("question", request.number)).child(bar)
        });
        // Above the terminal, so that its size stays.
        div().absolute().top_0().left_0().right_0().children(bar)
    }
}
