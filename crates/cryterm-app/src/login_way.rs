//! What a connection has to know from the Vault and from the user to log in.

use std::sync::Arc;

use cryterm_ssh::{
    EndReason, Hop, HostKey, HostKeyPrompt, Login, LoginPrompt, LoginQuestion, Stop,
    UnusableHostKey, parse_private_key,
};
use cryterm_ui::DetailList;
use cryterm_vault::{self as vault, Host, SecretText, VaultError};
use gpui_kit::{
    App, AsyncWindowContext, Context, DismissEvent, Entity, EventEmitter, SharedString,
    Subscription, Task, WeakEntity, Window,
    component::{
        WindowExt,
        button::Button,
        dialog::{DialogEntrance, DialogFooter, DialogId},
    },
    prelude::*,
    px,
};

use crate::{
    Command, ConnectionQueue, Hosts, Place, Start,
    closed_dialogs::closed_dialogs,
    form_dialog::open_form_dialog,
    login_dialog::{LoginAnswers, LoginDialog},
    route::Waypoint,
    vault_state,
};

/// The way of one connection to its Host: the logins and the confirmed host keys, and
/// what the Hosts on the way ask the user. Whoever owns the connection passes its events
/// on. Notifies when a question is settled, and emits [`HasPlace`] when it is its turn to
/// connect and [`NoStart`] if the connection ends with it.
pub(crate) struct LoginWay {
    hosts: Entity<Hosts>,
    /// A sentence for the questions that tells what the connection is for. `None` for a
    /// Session.
    purpose: Option<SharedString>,
    /// As it was when the connection got its place in the queue, with the Host itself at
    /// the end. The Vault may have changed it since. Empty if there was none.
    way: Vec<Waypoint>,
    /// Which Host on the way the question and the end are about.
    stop: usize,
    /// An automatic connection does not count as a use of the key.
    start: Start,
    may_ask: bool,
    question: Option<Question>,
    /// As long as the connection is being set up and does not wait for the user.
    place: Option<Place>,
    /// The user wants to save them once the Hosts at these places on the way have
    /// accepted them.
    passwords_to_save: Vec<(usize, SecretText)>,
}

/// What a Host on the way asks.
pub(crate) enum HostQuestion {
    HostKey(HostKeyPrompt),
    Login(LoginPrompt),
}

/// The connection has its place in the queue.
pub(crate) struct HasPlace;

/// Why a connection is over before the login.
#[derive(Clone, Copy)]
pub(crate) enum NoStart {
    /// There is no way or no user, the key or the Identity is in the Trash, or the key
    /// cannot be read.
    WithoutKey,
    UnreadablePassword,
    /// Asking for another one instead would let anybody pose as the Host.
    UnreadableHostKey,
    /// The user's answer was not saved.
    UnsavedHostKey(VaultError),
    /// The Vault has got another key of the Host while it asked.
    HostKeyChanged,
}

/// The open question of the connection.
struct Question {
    prompt: HostQuestion,
    /// Open as long as [`LoginWay::set_may_ask`] allows it, unless another dialog was
    /// there first. What has been typed into it is gone when it closes.
    dialog: Option<DialogId>,
    /// Opens the dialog once there is no other one any more.
    waiting: Option<Task<()>>,
    /// Writes the key that the user has confirmed. The login waits for it.
    saving: Option<Task<()>>,
    /// Settles the question once the answer is in the Vault, no matter for which
    /// connection it was given.
    _vault_changes: Subscription,
}

impl LoginWay {
    /// Must not ask until [`Self::set_may_ask`] allows it.
    pub fn new(hosts: Entity<Hosts>, purpose: Option<SharedString>, _: &mut Context<Self>) -> Self {
        Self {
            hosts,
            purpose,
            way: Vec::new(),
            stop: 0,
            start: Start::ByHand,
            may_ask: false,
            question: None,
            place: None,
            passwords_to_save: Vec::new(),
        }
    }

    /// Waits for a place in the [`ConnectionQueue`], and then gets the private keys, the
    /// passwords and the confirmed host keys, all as the Vault has them by then. The Host
    /// itself comes last. Dropping the future gives up. Whoever polls it has to open the
    /// connection right away, because it already has its place.
    pub fn begin(
        &mut self,
        host: Host,
        start: Start,
        cx: &mut Context<Self>,
    ) -> impl Future<Output = Result<Vec<Hop>, NoStart>> + use<> {
        self.place = None;
        self.start = start;
        self.passwords_to_save.clear();
        self.stop = 0;
        let place = self.find_way(&host, cx);
        let place = place.map(|()| ConnectionQueue::wait(start, cx));
        let way = cx.entity();
        let mut cx = cx.to_async();
        async move {
            // Free again if the logins cannot be read.
            let place = place?.await;
            let logins = way.update(&mut cx, |way, cx| {
                way.find_way(&host, cx)?;
                let logins = way.read_logins(cx);
                // Only now, because the Vault does one after the other and writing what
                // follows from this takes longer.
                cx.emit(HasPlace);
                Ok(logins)
            })?;
            let mut read = Vec::new();
            for (stop, login) in logins.into_iter().enumerate() {
                match login.await {
                    Ok(login) => read.push(login),
                    Err(reason) => {
                        way.update(&mut cx, |way, _| way.stop = stop);
                        return Err(reason);
                    }
                }
            }
            way.update(&mut cx, |way, cx| {
                let hops = way.hops(read, cx)?;
                way.place = Some(place);
                Ok(hops)
            })
        }
    }

    /// Looks up the way to the Host as it is in the Vault now.
    fn find_way(&mut self, host: &Host, cx: &App) -> Result<(), NoStart> {
        let hosts = self.hosts.read(cx);
        let way = hosts.way(hosts.current(host, cx), cx);
        self.way = way.unwrap_or_default();
        match self.way.is_empty() {
            true => Err(NoStart::WithoutKey),
            false => Ok(()),
        }
    }

    /// Reads what the Hosts on the way need for their logins.
    fn read_logins(&self, cx: &mut Context<Self>) -> Vec<Task<Result<Login, NoStart>>> {
        let logins = self.way.iter();
        logins
            .map(|waypoint| read_login(&self.hosts, &waypoint.login, cx))
            .collect()
    }

    /// There is a login for every Host on the way.
    fn hops(&mut self, logins: Vec<Login>, cx: &App) -> Result<Vec<Hop>, NoStart> {
        let mut hops = Vec::new();
        for (stop, login) in logins.into_iter().enumerate() {
            let Ok(known_host_keys) = self.known_host_keys(stop, cx) else {
                self.stop = stop;
                return Err(NoStart::UnreadableHostKey);
            };
            let host = &self.way[stop].host;
            hops.push(Hop {
                host: host.address.clone(),
                port: host.port,
                login,
                known_host_keys,
            });
        }
        Ok(hops)
    }

    /// The Jump Hosts and then the Host itself, as they were when the connection got its
    /// place in the queue.
    /// Empty if there was no way.
    pub fn way(&self) -> &[Waypoint] {
        &self.way
    }

    /// The Jump Host that the question or the end is about. `None` if that is the Host
    /// itself.
    pub fn jump_host(&self) -> Option<&Host> {
        self.is_at_jump_host().then(|| &self.way[self.stop].host)
    }

    /// The Host that the question or the end is about.
    pub fn host_in_question(&self) -> Option<&Host> {
        Some(&self.way.get(self.stop)?.host)
    }

    /// What a Host wants to know, in words for a user who is not asked now.
    pub fn describe(&self, stop: Stop, question: &HostQuestion) -> String {
        let host = &self.way[self.place_of(stop)].host;
        let host = match stop {
            Stop::JumpHost(_) => host.name.as_str(),
            Stop::Target => "The host",
        };
        let question = match question {
            HostQuestion::HostKey(_) => "has a key that you have not confirmed yet",
            HostQuestion::Login(prompt) => match prompt.question() {
                LoginQuestion::Password(_) => "asks for a password",
                LoginQuestion::FromHost { .. } => "asks a question",
            },
        };
        format!("{host} {question}.")
    }

    /// The confirmed keys of a Host on the way.
    fn known_host_keys(&self, stop: usize, cx: &App) -> Result<Vec<HostKey>, UnusableHostKey> {
        let known_hosts = self.hosts.read(cx).known_hosts();
        let host = &self.way[stop].host;
        known_hosts.keys(&host.address, host.port, host.jump_host, cx)
    }

    /// Notes which Host is next. Those before it have accepted their passwords.
    fn go_to(&mut self, stop: Stop, cx: &mut Context<Self>) {
        self.stop = self.place_of(stop);
        self.save_passwords(self.stop, cx);
    }

    fn is_at_jump_host(&self) -> bool {
        self.stop + 1 < self.way.len()
    }

    fn place_of(&self, stop: Stop) -> usize {
        match stop {
            Stop::JumpHost(index) => index,
            Stop::Target => self.way.len() - 1,
        }
    }

    /// The Hosts before this one have accepted their passwords. The connection goes on
    /// without its place in the queue, because the Host does not wait for long.
    pub fn ask(
        &mut self,
        stop: Stop,
        question: HostQuestion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.go_to(stop, cx);
        self.place = None;
        if let HostQuestion::Login(prompt) = &question {
            let is_over = match prompt.question() {
                // The Host has not accepted the last one, or wants another.
                LoginQuestion::Password(_) => true,
                // The last one has expired.
                LoginQuestion::FromHost { prompts, .. } => prompts.iter().any(|prompt| {
                    let text = prompt.text.to_lowercase();
                    text.contains("new") && text.contains("password")
                }),
            };
            if is_over {
                // Only this one is left.
                self.passwords_to_save.clear();
            }
        }
        self.question = Some(Question {
            prompt: question,
            dialog: None,
            waiting: None,
            saving: None,
            _vault_changes: cx.observe_in(&self.hosts, window, |way, _, window, cx| {
                way.review(window, cx);
            }),
        });
        self.review(window, cx);
    }

    /// A Host asks something, but nobody is there to answer. Whoever owns the connection
    /// ends it. The Hosts before this one have accepted their passwords.
    pub fn leave_unanswered(&mut self, stop: Stop, window: &mut Window, cx: &mut Context<Self>) {
        self.go_to(stop, cx);
        self.refuse(window, cx);
    }

    /// Whether the connection goes on only after an answer of the user.
    pub fn is_waiting(&self) -> bool {
        let question = self.question.as_ref();
        question.is_some_and(|question| question.saving.is_none())
    }

    /// Whether the dialog with the question is open.
    pub fn is_asking(&self) -> bool {
        let question = self.question.as_ref();
        question.is_some_and(|question| question.dialog.is_some())
    }

    /// While it may not ask, an open question waits without its dialog.
    pub fn set_may_ask(&mut self, may_ask: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.may_ask = may_ask;
        if may_ask {
            self.review(window, cx);
        } else if let Some(question) = &mut self.question
            && let Some(dialog) = question.dialog.take()
        {
            window.close_dialog_by_id(dialog, cx);
        }
    }

    /// Means no to an open question, also if the answer of the user is still being
    /// written, and forgets the passwords that are not saved yet. For whoever ends the
    /// connection, so it notifies nobody.
    pub fn refuse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.take_prompt(window, cx);
        self.place = None;
        self.passwords_to_save.clear();
    }

    /// All Hosts have accepted their logins.
    pub fn connected(&mut self, cx: &mut Context<Self>) {
        self.place = None;
        self.stop = self.place_of(Stop::Target);
        self.save_passwords(self.way.len(), cx);
        if let Some(Waypoint { host, login }) = self.way.last()
            && self.start == Start::ByHand
        {
            self.hosts
                .update(cx, |hosts, cx| hosts.mark_connected(host.id, login.key, cx))
                .detach();
        }
    }

    pub fn ended(
        &mut self,
        stop: Stop,
        reason: EndReason,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.take_prompt(window, cx);
        self.place = None;
        self.stop = self.place_of(stop);
        let accepted = match reason {
            // Says nothing about the logins.
            EndReason::ClosedByUser => 0,
            EndReason::JumpRefused | EndReason::UnreachableFromJumpHost => self.stop + 1,
            _ => self.stop,
        };
        self.save_passwords(accepted, cx);
        self.passwords_to_save.clear();
    }

    /// Settles a question about the host key if the Vault has got a key of this
    /// address since the connection began. Otherwise asks, but not twice, and not while
    /// it may not or while another dialog has the keyboard. Whoever closes that one may
    /// call this. Otherwise the question follows with the next frame.
    pub fn review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(question) = &self.question else {
            return;
        };
        let known = match question.prompt {
            HostQuestion::HostKey(_) => self.known_host_keys(self.stop, cx),
            HostQuestion::Login(_) => Ok(Vec::new()),
        };
        if known.as_ref().is_ok_and(Vec::is_empty) {
            let is_asked = question.dialog.is_some() || question.saving.is_some();
            if self.may_ask && !is_asked && window.has_active_dialog(cx) {
                let waiting = cx.spawn_in(window, wait_for_dialogs);
                if let Some(question) = &mut self.question {
                    question.waiting.get_or_insert(waiting);
                }
            } else if self.may_ask && !is_asked {
                let dialog = match &question.prompt {
                    HostQuestion::HostKey(prompt) => {
                        self.ask_about_host_key(prompt.host_key(), window, cx)
                    }
                    HostQuestion::Login(prompt) => {
                        self.ask_for_login(prompt.question().clone(), window, cx)
                    }
                };
                if let Some(question) = &mut self.question {
                    question.dialog = Some(dialog);
                    question.waiting = None;
                }
            }
            return;
        }
        let Some(HostQuestion::HostKey(prompt)) = self.take_prompt(window, cx) else {
            return;
        };
        match known {
            Ok(known) if known.contains(prompt.host_key()) => {
                prompt.accept();
                cx.notify();
            }
            Ok(_) => {
                prompt.reject();
                cx.emit(NoStart::HostKeyChanged);
            }
            Err(UnusableHostKey) => {
                prompt.reject();
                cx.emit(NoStart::UnreadableHostKey);
            }
        }
    }

    /// Ends the open question, whose prompt is still to be answered.
    fn take_prompt(&mut self, window: &mut Window, cx: &mut App) -> Option<HostQuestion> {
        let Question { prompt, dialog, .. } = self.question.take()?;
        if let Some(dialog) = dialog {
            window.close_dialog_by_id(dialog, cx);
        }
        Some(prompt)
    }

    /// The user trusts the key that the dialog has shown. This counts only once it
    /// is in the Vault, which every connection that asks about this address observes.
    fn trust(&mut self, host_key: HostKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some(question) = &mut self.question else {
            return;
        };
        if let Some(dialog) = question.dialog.take() {
            window.close_dialog_by_id(dialog, cx);
        }
        let known_hosts = self.hosts.read(cx).known_hosts();
        let host = &self.way[self.stop].host;
        let saved = known_hosts.trust(&host.address, host.port, host.jump_host, host_key, cx);
        question.saving = Some(cx.spawn_in(window, async move |way, cx| {
            if let Err(error) = saved.await {
                // Fails when the connection is gone.
                let _ = way.update_in(cx, |way, window, cx| {
                    if let Some(HostQuestion::HostKey(prompt)) = way.take_prompt(window, cx) {
                        prompt.reject();
                        cx.emit(NoStart::UnsavedHostKey(error));
                    }
                });
            }
        }));
        cx.notify();
    }

    /// Means no, or that the user does not want to log in.
    fn reject(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.take_prompt(window, cx) else {
            return;
        };
        match prompt {
            HostQuestion::HostKey(prompt) => prompt.reject(),
            HostQuestion::Login(prompt) => prompt.cancel(),
        }
        cx.notify();
    }

    /// Opens the dialog that asks whether to trust a Host on the way. Only `Trust and
    /// connect` means yes.
    fn ask_about_host_key(
        &self,
        host_key: &HostKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> DialogId {
        let host = &self.way[self.stop].host;
        let description = format!(
            "CryTerm does not know {} yet.{} Compare the fingerprint with the one you got from its \
             administrator.",
            host.name,
            self.addition()
        );
        let address = host.address.clone();
        let port = host.port.to_string();
        let host_key = host_key.clone();
        let way = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let reject = || {
                let way = way.clone();
                move |window: &mut Window, cx: &mut App| {
                    // The connection may be gone by now.
                    way.update(cx, |way, cx| way.reject(window, cx)).ok();
                }
            };
            let (confirm, escape, cancel) = (reject(), reject(), reject());
            let accept = {
                let way = way.clone();
                let host_key = host_key.clone();
                move |window: &mut Window, cx: &mut App| {
                    way.update(cx, |way, cx| way.trust(host_key.clone(), window, cx))
                        .ok();
                }
            };
            alert
                .title("Trust this host?")
                .description(description.clone())
                .width(px(660.))
                // An animated exit would go on above the lock screen.
                .entrance(DialogEntrance::None)
                .child(
                    DetailList::new("host-key")
                        .row("Address", address.clone())
                        .row("Port", port.clone())
                        .row("Key type", host_key.key_type().to_owned())
                        .row("Fingerprint", host_key.fingerprint())
                        .terminal_font(),
                )
                // Enter without a focused button and Escape. The answer closes the
                // dialog.
                .on_ok(move |_, window, cx| {
                    confirm(window, cx);
                    false
                })
                .on_cancel(move |_, window, cx| {
                    escape(window, cx);
                    false
                })
                .footer(
                    DialogFooter::new()
                        // The first button gets the focus.
                        .child(
                            Button::new("reject-host-key")
                                .label("Cancel")
                                .on_click(move |_, window, cx| cancel(window, cx)),
                        )
                        .child(
                            Button::new("accept-host-key")
                                .label("Trust and connect")
                                .on_click(move |_, window, cx| accept(window, cx)),
                        ),
                )
        })
    }

    /// Opens the dialog that asks for what the login needs.
    fn ask_for_login(
        &self,
        question: LoginQuestion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> DialogId {
        let Waypoint { host, login } = &self.way[self.stop];
        let title = LoginDialog::title(&question, &login.user, &host.name);
        let place = format!("The host is at {}, port {}.", host.address, host.port);
        let place = place + &self.addition();
        let save_place = match question {
            LoginQuestion::Password(_) => {
                let hosts = self.hosts.read(cx);
                hosts.save_place(host, &login.user, cx)
            }
            LoginQuestion::FromHost { .. } => None,
        };
        let way = cx.weak_entity();
        let on_answers = move |answers, window: &mut Window, cx: &mut App| {
            // The connection may be gone by now.
            way.update(cx, |way, cx| way.log_in(answers, window, cx))
                .ok();
        };
        let form =
            cx.new(|cx| LoginDialog::new(question, place, save_place, on_answers, window, cx));
        cx.subscribe_in(&form, window, |way, _, _: &DismissEvent, window, cx| {
            way.reject(window, cx);
        })
        .detach();
        open_form_dialog(title, ("Log in", "Cancel"), form, window, cx)
    }

    fn log_in(&mut self, answers: LoginAnswers, window: &mut Window, cx: &mut Context<Self>) {
        let Some(HostQuestion::Login(prompt)) = self.take_prompt(window, cx) else {
            return;
        };
        let LoginAnswers { answers, save } = answers;
        let to_send = answers
            .iter()
            .map(|answer| answer.as_str().to_owned().into());
        prompt.answer(to_send.collect());
        if save {
            let password = answers.into_iter().next();
            let password = password.map(|password| (self.stop, password));
            self.passwords_to_save.extend(password);
        }
        cx.notify();
    }

    /// The Hosts before this place on the way have accepted them. If one cannot be
    /// saved, the window tells.
    fn save_passwords(&mut self, end: usize, cx: &mut Context<Self>) {
        let accepted = self
            .passwords_to_save
            .extract_if(.., |(stop, _)| *stop < end);
        for (stop, password) in accepted {
            let Waypoint { host, login } = &self.way[stop];
            let user = login.user.clone();
            self.hosts
                .update(cx, |hosts, cx| {
                    hosts.save_password(host, user, password, cx)
                })
                .detach();
        }
    }

    /// What a question says in addition about the connection.
    fn addition(&self) -> String {
        let target = self.way.last().filter(|_| self.is_at_jump_host());
        let on_the_way = target.map(|target| format!(" It is on the way to {}.", target.host.name));
        let purpose = self.purpose.iter().map(|purpose| format!(" {purpose}"));
        on_the_way.into_iter().chain(purpose).collect()
    }

    /// Leads to the confirmed keys of the Host that the end is about.
    pub fn known_host_keys_command(&self) -> Command {
        Command::show_host_keys(&self.way[self.stop].host)
    }

    /// Why the connection has ended, in words for the user. `in_side_panel` tells
    /// whether the side panel offers “Forget host key” for the Host at the end of the way.
    pub fn explain(&self, reason: EndReason, in_side_panel: bool) -> String {
        let Waypoint { host, login } = &self.way[self.stop];
        let Host {
            name,
            address,
            port,
            ..
        } = host;
        // The user knows which Host the connection is to.
        let (host, at_start) = match self.is_at_jump_host() {
            true => (name.as_str(), name.as_str()),
            false => ("the host", "The host"),
        };
        let connection = match self.purpose {
            Some(_) => "connection",
            None => "session",
        };
        match reason {
            EndReason::ClosedByUser => format!("You closed the {connection}."),
            EndReason::ClosedByHost {
                exit_status: None | Some(0),
            } => format!("{at_start} closed the {connection}."),
            EndReason::ClosedByHost {
                exit_status: Some(status),
            } => format!("{at_start} closed the {connection} with exit status {status}."),
            EndReason::Unreachable => {
                let server = match self.is_at_jump_host() {
                    true => name,
                    false => "an SSH server",
                };
                format!("Cannot reach {server} at {address}, port {port}.")
            }
            EndReason::JumpRefused => {
                format!("{name} does not allow connections to other hosts.")
            }
            EndReason::UnreachableFromJumpHost => {
                let Host { address, port, .. } = &self.way[self.stop + 1].host;
                format!("{name} cannot reach {address}, port {port}.")
            }
            EndReason::TimedOut => format!("{at_start} did not answer in time."),
            EndReason::NegotiationFailed => format!(
                "Cannot agree on a secure connection with {host}. It may only support outdated \
                 algorithms."
            ),
            EndReason::HostKeyRejected => {
                format!("You did not trust {host}, so CryTerm did not log in.")
            }
            EndReason::HostKeyChanged => {
                // The side panel is about another Host then.
                let or_there = match in_side_panel && !self.is_at_jump_host() {
                    true => ", or “Forget host key” in the side panel,",
                    false => "",
                };
                format!(
                    "{at_start} has another key than the one you trusted, so CryTerm did not log \
                     in. Someone may be intercepting the connection. Only if you know that {host} \
                     was reinstalled is it right to forget the old key. Then choose “Show host \
                     keys”{or_there} and connect again."
                )
            }
            EndReason::AuthenticationRejected => {
                format!("{at_start} rejected the login as {}.", login.user)
            }
            EndReason::ShellRefused => {
                format!("{at_start} accepted the login, but did not open a shell.")
            }
            EndReason::ConnectionLost => format!("The connection to {host} was lost."),
        }
    }
}

impl LoginWay {
    /// The same if the connection is over before the login.
    pub fn explain_no_start(&self, reason: NoStart, in_side_panel: bool) -> String {
        let jump_host = self.jump_host();
        let host = jump_host.map_or("this host", |host| &host.name);
        match reason {
            NoStart::WithoutKey => format!("The key of {host} cannot be read from the vault."),
            NoStart::UnreadablePassword => {
                format!("The password of {host} cannot be read from the vault.")
            }
            NoStart::UnreadableHostKey if in_side_panel && jump_host.is_none() => {
                "The host key you trusted cannot be read from the vault, so CryTerm did not \
                 connect. Choose “Forget host key” in the side panel to be asked about it again."
                    .to_owned()
            }
            NoStart::UnreadableHostKey => format!(
                "The host key of {host} that you trusted cannot be read from the vault, so CryTerm \
                 did not connect. Choose “Show host keys” to forget it and be asked again."
            ),
            NoStart::UnsavedHostKey(error) => format!(
                "Your trust in {} is not saved, so CryTerm did not log in. {}",
                jump_host.map_or("the host", |host| &host.name),
                vault_state::explain(error)
            ),
            NoStart::HostKeyChanged => self.explain(EndReason::HostKeyChanged, in_side_panel),
        }
    }
}

impl EventEmitter<HasPlace> for LoginWay {}

impl EventEmitter<NoStart> for LoginWay {}

/// Lets the question go ahead once no dialog is open.
async fn wait_for_dialogs(way: WeakEntity<LoginWay>, cx: &mut AsyncWindowContext) {
    let Ok(mut closed) = cx.update(|_, cx| closed_dialogs(cx)) else {
        return;
    };
    // Fails when the app or the connection is gone.
    while closed.changed().await.is_ok() {
        let has_dialog = way.update_in(cx, |way, window, cx| {
            let has_dialog = window.has_active_dialog(cx);
            if !has_dialog {
                if let Some(question) = &mut way.question {
                    question.waiting = None;
                }
                way.review(window, cx);
            }
            has_dialog
        });
        if !has_dialog.unwrap_or(false) {
            return;
        }
    }
}

/// Reads what the login needs from the Vault.
fn read_login(
    hosts: &Entity<Hosts>,
    login: &vault::Login,
    cx: &mut Context<LoginWay>,
) -> Task<Result<Login, NoStart>> {
    let user = login.user.clone();
    let (key, password) = hosts.update(cx, |hosts, cx| {
        let password = login.password.as_ref();
        (
            login.key.map(|key| hosts.private_key(key, cx)),
            password.map(|password| hosts.unseal(password, cx)),
        )
    });
    cx.background_spawn(async move {
        let key = match key {
            Some(text) => {
                let text = text.await.map_err(|_| NoStart::WithoutKey)?;
                let key = parse_private_key(text.as_str(), None);
                Some(Arc::new(key.map_err(|_| NoStart::WithoutKey)?))
            }
            None => None,
        };
        let password = match password {
            Some(text) => {
                let text = text.await.map_err(|_| NoStart::UnreadablePassword)?;
                Some(text.as_str().to_owned().into())
            }
            None => None,
        };
        Ok(Login {
            user,
            key,
            password,
        })
    })
}
