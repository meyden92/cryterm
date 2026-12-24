use std::{
    mem,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use cryterm_ssh::{
    EndReason, Hop, HostKey, HostKeyPrompt, Login, LoginPrompt, LoginQuestion, SessionEvent,
    SessionEvents, SessionHandle, SessionOptions, SessionTimings, Stop, UnusableHostKey,
    WindowSize, parse_private_key,
};
use cryterm_terminal::{Monitor, TerminalSize, TerminalView, TerminalViewEvent, UserInput};
use cryterm_ui::{DetailList, TruncatedText, tokens};
use cryterm_vault::{self as vault, Host, SecretText, VaultError};
use gpui_kit::{
    App, AsyncApp, AsyncWindowContext, Context, DismissEvent, Entity, EventEmitter, Focusable,
    Global, IntoElement, Render, Role, SharedString, Subscription, Task, TestSupportExt,
    WeakEntity, Window,
    component::{
        Disableable, Sizable, WindowExt,
        button::{Button, ButtonVariants},
        dialog::{DialogEntrance, DialogFooter, DialogId},
    },
    div,
    prelude::*,
    px,
};
use tokio::{sync::Mutex, time::sleep};

use crate::{
    Command, Hosts, Run,
    app_window::notice,
    form_dialog::open_form_dialog,
    key_requests::KeyRequests,
    login_dialog::{LoginAnswers, LoginDialog},
    route::{ARROW, Waypoint},
    runtime::RUNTIME,
    vault_state::explain,
};

/// Output is shown in pieces this small, between which the time is checked. A
/// few bytes can ask the terminal to do a lot of work.
const FEED_SIZE: usize = 256;

/// How many pieces one step shows at most, so that the sessions take turns often.
/// Tests also see the screen only between two steps, and would miss what scrolls
/// away within one.
const FEED_STEP: usize = 4;

/// How long all sessions together show output at a stretch before the rest of the
/// user interface gets its turn, and for how long.
const FEED_BUDGET: Duration = Duration::from_millis(4);
const FEED_PAUSE: Duration = Duration::from_millis(4);

/// How long the sessions have shown output since the last pause. Whoever feeds a
/// terminal holds the lock, also during the pause, and they take turns.
#[derive(Clone, Default)]
struct FeedTime(Rc<Mutex<Duration>>);

impl Global for FeedTime {}

/// Every session that is not over yet. The app quits after its window and with it
/// the tabs are gone, but still has to say goodbye to the Hosts.
#[derive(Default)]
struct OpenSessions(Vec<Rc<SessionHandle>>);

impl Global for OpenSessions {}

/// Ends all sessions and waits until the Hosts have been told.
pub(crate) fn end_all(cx: &mut App) -> impl Future<Output = ()> + use<> {
    let sessions = mem::take(&mut cx.default_global::<OpenSessions>().0);
    for session in &sessions {
        session.close();
    }
    async move {
        for session in sessions {
            session.ended().await;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionState {
    Connecting,
    /// A dialog asks the user whether to trust the Host.
    AwaitingHostKey,
    /// A dialog asks the user for what the login needs.
    AwaitingLogin,
    Connected,
    Ended(EndReason),
    /// Over before it began, because there is no way or no user, because the key or the
    /// Identity is in the Trash, or because the key cannot be read.
    WithoutKey,
    /// Over before it began, because the saved password cannot be read.
    UnreadablePassword,
    /// Over before it began, because a confirmed host key cannot be read. Asking
    /// for another one instead would let anybody pose as the Host.
    UnreadableHostKey,
    /// Over before the login, because the user's answer was not saved.
    UnsavedHostKey(VaultError),
}

impl SessionState {
    /// Whether the session goes on only after an answer of the user.
    pub(crate) fn needs_answer(self) -> bool {
        matches!(self, Self::AwaitingHostKey | Self::AwaitingLogin)
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Connecting => "Connecting…",
            Self::AwaitingHostKey => "Waiting for your confirmation",
            Self::AwaitingLogin => "Waiting for your answer",
            Self::Connected => "Connected",
            Self::Ended(_)
            | Self::WithoutKey
            | Self::UnreadablePassword
            | Self::UnreadableHostKey
            | Self::UnsavedHostKey(_) => "Ended",
        }
    }
}

/// The user wants to connect again. Whoever owns the tab does that with
/// [`SessionPane::reconnect`].
pub(crate) struct ReconnectRequested;

/// The open question of the session.
struct Question {
    prompt: Prompt,
    /// Open as long as the window shows the tab, unless another dialog was there
    /// first. What has been typed into it is gone when it closes.
    dialog: Option<DialogId>,
    /// Writes the key that the user has confirmed. The login waits for it.
    saving: Option<Task<()>>,
}

enum Prompt {
    HostKey(HostKeyPrompt),
    Login(LoginPrompt),
}

/// What a tab has only while its session is connected.
struct Running {
    since: Instant,
    monitor: Entity<Monitor>,
    /// Announces every minute.
    _minutes: Task<()>,
}

/// A terminal that is connected to a Host.
pub struct SessionPane {
    /// As it was when the session began. The Vault may have changed it since.
    host: Host,
    /// The same for the way there, with the Host itself at the end. Empty if there was
    /// none.
    way: Vec<Waypoint>,
    /// Which Host on the way the state and the question are about.
    stop: usize,
    /// Stays the same, whatever the program on the Host calls itself.
    title: SharedString,
    hosts: Entity<Hosts>,
    /// Whether the Host was not in the Vault when the tab was opened.
    is_unsaved: bool,
    timings: SessionTimings,
    state: SessionState,
    /// Whether the window shows this tab. Another one may have the keyboard.
    shown: bool,
    /// Whether the Vault is locked, so that nobody can type.
    locked: bool,
    /// The title that the program on the Host has set.
    program_title: Option<String>,
    terminal: Entity<TerminalView>,
    /// `None` until the private key and the password are there.
    session: Option<Rc<SessionHandle>>,
    question: Option<Question>,
    /// The user wants to save them once the Hosts at these places on the way have
    /// accepted them.
    passwords_to_save: Vec<(usize, SecretText)>,
    /// What the Host may do with the keys that are forwarded to it.
    key_requests: Entity<KeyRequests>,
    /// Whether the Host has refused to forward an agent, until the user has seen it.
    forwarding_refused: bool,
    /// Set as long as the session is connected.
    running: Option<Running>,
    /// Gets the private key and the password first.
    session_events: Task<()>,
    _subscriptions: [Subscription; 3],
}

impl SessionPane {
    /// Connects to the Host at once.
    pub fn new(
        host: Host,
        title: SharedString,
        hosts: Entity<Hosts>,
        timings: SessionTimings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let terminal = cx.new(|cx| {
            let mut terminal = TerminalView::new(window, cx);
            terminal.set_input_enabled(false, cx);
            terminal
        });
        // Settles the question once the answer is in the Vault, no matter in which
        // tab it was given.
        let vault_changes = cx.observe_in(&hosts, window, |tab, _, window, cx| {
            tab.follow_terminal_settings(cx);
            tab.review_question(window, cx);
            tab.key_requests
                .update(cx, |requests, cx| requests.review(window, cx));
        });
        let key_requests = cx.new(|cx| {
            let terminal = terminal.focus_handle(cx);
            KeyRequests::new(hosts.clone(), terminal, cx)
        });
        let request_changes = cx.observe(&key_requests, |_, _, cx| cx.notify());
        let terminal_events = cx.subscribe(&terminal, Self::handle_terminal_event);
        cx.on_release(|tab, _| tab.disconnect()).detach();
        let mut tab = Self {
            is_unsaved: !hosts.read(cx).is_known(host.id, cx),
            host,
            way: Vec::new(),
            stop: 0,
            title,
            hosts,
            timings,
            state: SessionState::Connecting,
            shown: false,
            locked: false,
            program_title: None,
            terminal,
            session: None,
            question: None,
            passwords_to_save: Vec::new(),
            key_requests,
            forwarding_refused: false,
            running: None,
            session_events: Task::ready(()),
            _subscriptions: [terminal_events, vault_changes, request_changes],
        };
        tab.follow_terminal_settings(cx);
        tab.connect(window, cx);
        tab
    }

    /// While the Vault is locked, the terminal stays as it is.
    fn follow_terminal_settings(&self, cx: &mut Context<Self>) {
        let hosts = self.hosts.read(cx);
        if let Some(settings) = hosts.terminal_settings(Some(&self.host), cx) {
            self.terminal
                .update(cx, |terminal, cx| terminal.set_settings(settings, cx));
        }
    }

    pub fn host(&self) -> &Host {
        &self.host
    }

    /// Whether the user has connected without a saved Host and can still save it.
    pub(crate) fn can_save_host(&self, cx: &App) -> bool {
        self.is_unsaved && self.hosts.read(cx).can_save(&self.host, cx)
    }

    /// How the session has logged in, or else how it would now.
    pub(crate) fn login<'a>(&'a self, cx: &'a App) -> Option<&'a vault::Login> {
        let target = self.way.last().map(|target| &target.login);
        target.or_else(|| self.hosts.read(cx).login(&self.host, cx))
    }

    /// The Jump Hosts of the session, or else those that it would have now. `None` for
    /// a direct connection.
    pub(crate) fn through(&self, cx: &App) -> Option<String> {
        let Some((_, jump_hosts)) = self.way.split_last() else {
            return self.hosts.read(cx).through(&self.host, cx);
        };
        let names: Vec<_> = jump_hosts
            .iter()
            .map(|jump| jump.host.name.as_str())
            .collect();
        (!names.is_empty()).then(|| names.join(ARROW))
    }

    /// The name of the tab, by which the Sessions of a Host can be told apart.
    pub fn title(&self) -> SharedString {
        self.title.clone()
    }

    pub fn state(&self) -> SessionState {
        self.state
    }

    /// Whether a dialog above the window asks what this session has to know.
    pub(crate) fn is_asking(&self) -> bool {
        let question = self.question.as_ref();
        question.is_some_and(|question| question.dialog.is_some())
    }

    /// Whether the user has to decide something for the session to go on, or for
    /// what the Host wants to do with a key.
    pub(crate) fn needs_answer(&self, cx: &App) -> bool {
        self.state.needs_answer() || self.wants_key(cx)
    }

    /// Whether the bar with the question about a key is open.
    pub(crate) fn wants_key(&self, cx: &App) -> bool {
        self.key_requests.read(cx).is_asking()
    }

    /// Gives that bar the keyboard, which it never takes itself.
    pub(crate) fn focus_key_request(&self, window: &mut Window, cx: &mut App) {
        self.key_requests
            .update(cx, |requests, cx| requests.focus(window, cx));
    }

    pub(crate) fn has_ended(&self) -> bool {
        matches!(
            self.state,
            SessionState::Ended(_)
                | SessionState::WithoutKey
                | SessionState::UnreadablePassword
                | SessionState::UnreadableHostKey
                | SessionState::UnsavedHostKey(_)
        )
    }

    /// When the session was connected, unless it is over. The tab notifies its
    /// observers whenever another minute has passed since then.
    pub fn connected_since(&self) -> Option<Instant> {
        self.running.as_ref().map(|running| running.since)
    }

    /// The small live picture of the terminal while the session is connected.
    pub fn monitor(&self) -> Option<&Entity<Monitor>> {
        self.running.as_ref().map(|running| &running.monitor)
    }

    /// Ends the session. The tab stays.
    pub fn disconnect(&self) {
        if let Some(session) = &self.session {
            session.close();
        }
    }

    /// Ends the session, also if it still waits for the private key or the password.
    pub(crate) fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.session.is_none() && self.state == SessionState::Connecting {
            self.session_events = Task::ready(());
            self.state = SessionState::Ended(EndReason::ClosedByUser);
            cx.notify();
        }
        self.disconnect();
    }

    pub fn terminal(&self) -> &Entity<TerminalView> {
        &self.terminal
    }

    /// Tells whether the window shows the terminal. Only then may a question open a
    /// dialog.
    pub(crate) fn set_shown(&mut self, shown: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.shown = shown;
        if let Some(question) = &mut self.question
            && let Some(dialog) = question.dialog.take()
        {
            window.close_dialog_by_id(dialog, cx);
        }
        if shown {
            self.review_question(window, cx);
        }
    }

    /// Hides the tab while the Vault is locked. A connected session goes on, but
    /// one that still needs the user ends without a login.
    pub(crate) fn lock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_shown(false, window, cx);
        self.locked = true;
        // The system hands typed text to the terminal until the next frame.
        self.terminal
            .update(cx, |terminal, cx| terminal.set_input_enabled(false, cx));
        match self.state {
            SessionState::Connecting
            | SessionState::AwaitingHostKey
            | SessionState::AwaitingLogin => self.cancel(cx),
            SessionState::Connected
            | SessionState::Ended(_)
            | SessionState::WithoutKey
            | SessionState::UnreadablePassword
            | SessionState::UnreadableHostKey
            | SessionState::UnsavedHostKey(_) => {}
        }
        // Means no, also if the answer of the user is still being written. Only
        // after the session is told to end, so that this is its reason.
        self.question = None;
        self.passwords_to_save.clear();
        self.pause_forwarding(true);
        self.key_requests
            .update(cx, |requests, cx| requests.refuse_all(window, cx));
    }

    fn pause_forwarding(&self, paused: bool) {
        if let Some(session) = &self.session {
            session.pause_forwarding(paused);
        }
    }

    pub(crate) fn unlock(&mut self, cx: &mut Context<Self>) {
        self.locked = false;
        self.pause_forwarding(false);
        let enabled = self.state == SessionState::Connected;
        self.terminal
            .update(cx, |terminal, cx| terminal.set_input_enabled(enabled, cx));
    }

    /// The output of the new session goes on below the old one.
    pub(crate) fn reconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.host = self.hosts.read(cx).current(&self.host, cx).clone();
        self.connect(window, cx);
        // The button that was pressed is gone now. Later the keyboard may be in
        // use elsewhere.
        self.terminal.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// Gets the private keys and the passwords, and then opens a session with the Host.
    fn connect(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.session = None;
        self.passwords_to_save.clear();
        self.forwarding_refused = false;
        self.stop = 0;
        let way = self.hosts.read(cx).way(&self.host, cx);
        self.way = way.unwrap_or_default();
        if self.way.is_empty() {
            self.state = SessionState::WithoutKey;
            return;
        }
        self.state = SessionState::Connecting;
        let logins = self.way.iter();
        let logins = logins.map(|waypoint| read_login(&self.hosts, &waypoint.login, cx));
        let logins: Vec<_> = logins.collect();
        // Only now, because the Vault does one after the other and writing takes
        // longer.
        self.hosts
            .update(cx, |hosts, cx| hosts.mark_used(self.host.id, cx))
            .detach();
        self.session_events = cx.spawn_in(window, async move |tab, cx| {
            let mut read = Vec::new();
            for (stop, login) in logins.into_iter().enumerate() {
                match login.await {
                    Ok(login) => read.push(login),
                    Err(end) => {
                        // Fails when the tab is gone.
                        let _ = tab.update(cx, |tab, cx| {
                            tab.stop = stop;
                            tab.state = end;
                            cx.notify();
                        });
                        return;
                    }
                }
            }
            if let Ok(Some((events, feed_time))) = tab.update(cx, |tab, cx| tab.open(read, cx)) {
                // Fails when the tab is gone.
                let _ = follow(events, feed_time, tab, cx).await;
            }
        });
    }

    /// Opens the session in the size that the terminal has reported last, unless a
    /// confirmed host key cannot be read. There is a login for every Host on the way.
    fn open(
        &mut self,
        logins: Vec<Login>,
        cx: &mut Context<Self>,
    ) -> Option<(SessionEvents, FeedTime)> {
        let mut hops = Vec::new();
        for (stop, login) in logins.into_iter().enumerate() {
            let Ok(known_host_keys) = self.known_host_keys(stop, cx) else {
                self.stop = stop;
                self.state = SessionState::UnreadableHostKey;
                cx.notify();
                return None;
            };
            let host = &self.way[stop].host;
            hops.push(Hop {
                host: host.address.clone(),
                port: host.port,
                login,
                known_host_keys,
            });
        }
        let target = hops.pop()?;
        let forwarded_keys = self
            .key_requests
            .update(cx, |requests, cx| requests.begin(&self.host, cx));
        let options = SessionOptions {
            jump_hosts: hops,
            target,
            forwarded_keys,
            size: window_size(self.terminal.read(cx).reported_size()),
            erase: self.terminal.read(cx).settings().backspace.byte(),
            timings: self.timings,
        };
        let (session, events) = cryterm_ssh::open(options, RUNTIME.handle());
        let session = Rc::new(session);
        let open_sessions = &mut cx.default_global::<OpenSessions>().0;
        open_sessions.retain(|session| !session.is_ended());
        open_sessions.push(Rc::clone(&session));
        self.session = Some(session);
        Some((events, cx.default_global::<FeedTime>().clone()))
    }

    /// The confirmed keys of a Host on the way.
    fn known_host_keys(&self, stop: usize, cx: &App) -> Result<Vec<HostKey>, UnusableHostKey> {
        let known_hosts = self.hosts.read(cx).known_hosts();
        let host = &self.way[stop].host;
        known_hosts.keys(&host.address, host.port, host.jump_host, cx)
    }

    /// The Host that the state and the question are about.
    fn host_in_question(&self) -> &Host {
        let waypoint = self.way.get(self.stop);
        waypoint.map_or(&self.host, |waypoint| &waypoint.host)
    }

    fn is_at_jump_host(&self) -> bool {
        self.stop + 1 < self.way.len()
    }

    /// Notes which Host is next. Those before it have accepted their passwords.
    fn go_to(&mut self, stop: Stop, cx: &mut Context<Self>) {
        self.stop = self.place_of(stop);
        self.save_passwords(self.stop, cx);
    }

    fn place_of(&self, stop: Stop) -> usize {
        match stop {
            Stop::JumpHost(index) => index,
            Stop::Target => self.way.len() - 1,
        }
    }

    fn handle_session_event(
        &mut self,
        event: SessionEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SessionEvent::HostKey { stop, prompt } => {
                self.go_to(stop, cx);
                self.state = SessionState::AwaitingHostKey;
                self.ask(Prompt::HostKey(prompt), window, cx);
            }
            SessionEvent::LoginQuestion { stop, prompt } => {
                self.go_to(stop, cx);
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
                self.state = SessionState::AwaitingLogin;
                self.ask(Prompt::Login(prompt), window, cx);
            }
            SessionEvent::ForwardingRefused => self.forwarding_refused = true,
            // May come before `Connected`.
            SessionEvent::SignatureRequest(prompt) => {
                self.key_requests
                    .update(cx, |requests, cx| requests.handle(prompt, window, cx));
            }
            SessionEvent::Connected => {
                self.state = SessionState::Connected;
                self.stop = self.place_of(Stop::Target);
                self.save_passwords(self.way.len(), cx);
                let key = self.way.last().and_then(|target| target.login.key);
                self.hosts
                    .update(cx, |hosts, cx| hosts.mark_connected(self.host.id, key, cx))
                    .detach();
                self.program_title = None;
                self.terminal.update(cx, |terminal, cx| {
                    // A former session may have left modes behind.
                    terminal.restart(cx);
                    terminal.set_input_enabled(!self.locked, cx);
                });
                let since = cx.background_executor().now();
                self.running = Some(Running {
                    since,
                    monitor: cx.new(|cx| Monitor::new(&self.terminal, cx)),
                    _minutes: cx.spawn(announce_minutes(since)),
                });
            }
            SessionEvent::Output(_) => unreachable!("goes to the terminal"),
            // The tab has given the reason for the end itself.
            SessionEvent::Ended { .. } if self.has_ended() => {}
            SessionEvent::Ended { stop, reason } => {
                self.take_prompt(window, cx);
                self.stop = self.place_of(stop);
                let accepted = match reason {
                    // Says nothing about the logins.
                    EndReason::ClosedByUser => 0,
                    EndReason::JumpRefused | EndReason::UnreachableFromJumpHost => self.stop + 1,
                    _ => self.stop,
                };
                self.save_passwords(accepted, cx);
                self.passwords_to_save.clear();
                self.forwarding_refused = false;
                self.key_requests
                    .update(cx, |requests, cx| requests.refuse_all(window, cx));
                self.state = SessionState::Ended(reason);
                self.running = None;
                self.terminal
                    .update(cx, |terminal, cx| terminal.set_input_enabled(false, cx));
            }
        }
        cx.notify();
    }

    fn ask(&mut self, prompt: Prompt, window: &mut Window, cx: &mut Context<Self>) {
        self.question = Some(Question {
            prompt,
            dialog: None,
            saving: None,
        });
        self.review_question(window, cx);
    }

    /// Settles a question about the host key if the Vault has got a key of this
    /// address since the session began. Otherwise asks, but not twice, and not while
    /// another tab is shown or while another dialog has the keyboard. Whoever closes
    /// that one calls this.
    pub(crate) fn review_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(question) = &self.question else {
            return;
        };
        let known = match question.prompt {
            Prompt::HostKey(_) => self.known_host_keys(self.stop, cx),
            Prompt::Login(_) => Ok(Vec::new()),
        };
        if known.as_ref().is_ok_and(Vec::is_empty) {
            let is_asked = question.dialog.is_some() || question.saving.is_some();
            if self.shown && !is_asked && !window.has_active_dialog(cx) {
                let dialog = match &question.prompt {
                    Prompt::HostKey(prompt) => {
                        self.ask_about_host_key(prompt.host_key(), window, cx)
                    }
                    Prompt::Login(prompt) => {
                        self.ask_for_login(prompt.question().clone(), window, cx)
                    }
                };
                if let Some(question) = &mut self.question {
                    question.dialog = Some(dialog);
                }
            }
            return;
        }
        let Some(Prompt::HostKey(prompt)) = self.take_prompt(window, cx) else {
            return;
        };
        self.state = match known {
            Ok(known) if known.contains(prompt.host_key()) => {
                prompt.accept();
                SessionState::Connecting
            }
            Ok(_) => {
                prompt.reject();
                SessionState::Ended(EndReason::HostKeyChanged)
            }
            Err(UnusableHostKey) => {
                prompt.reject();
                SessionState::UnreadableHostKey
            }
        };
        cx.notify();
    }

    /// Ends the open question, whose prompt is still to be answered.
    fn take_prompt(&mut self, window: &mut Window, cx: &mut App) -> Option<Prompt> {
        let Question { prompt, dialog, .. } = self.question.take()?;
        if let Some(dialog) = dialog {
            window.close_dialog_by_id(dialog, cx);
        }
        Some(prompt)
    }

    /// The user trusts the key that the dialog has shown. This counts only once it
    /// is in the Vault, which every tab that asks about this address observes.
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
        question.saving = Some(cx.spawn_in(window, async move |tab, cx| {
            if let Err(error) = saved.await {
                // Fails when the tab is gone.
                let _ = tab.update_in(cx, |tab, window, cx| {
                    if let Some(Prompt::HostKey(prompt)) = tab.take_prompt(window, cx) {
                        tab.state = SessionState::UnsavedHostKey(error);
                        prompt.reject();
                        cx.notify();
                    }
                });
            }
        }));
        self.state = SessionState::Connecting;
        cx.notify();
    }

    /// Means no, or that the user does not want to log in.
    fn reject(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.take_prompt(window, cx) else {
            return;
        };
        self.state = SessionState::Connecting;
        match prompt {
            Prompt::HostKey(prompt) => prompt.reject(),
            Prompt::Login(prompt) => prompt.cancel(),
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
        let host = self.host_in_question();
        let description = format!(
            "CryTerm does not know {} yet.{} Compare the fingerprint with the one you got from its \
             administrator.",
            host.name,
            self.on_the_way()
        );
        let address = host.address.clone();
        let port = host.port.to_string();
        let host_key = host_key.clone();
        let tab = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let reject = || {
                let tab = tab.clone();
                move |window: &mut Window, cx: &mut App| {
                    // The tab may be gone by now, and its session with it.
                    tab.update(cx, |tab, cx| tab.reject(window, cx)).ok();
                }
            };
            let (confirm, escape, cancel) = (reject(), reject(), reject());
            let accept = {
                let tab = tab.clone();
                let host_key = host_key.clone();
                move |window: &mut Window, cx: &mut App| {
                    tab.update(cx, |tab, cx| tab.trust(host_key.clone(), window, cx))
                        .ok();
                }
            };
            alert
                .title("Trust this host?")
                .description(description.clone())
                .width(px(660.))
                // An animated exit would go on above the next tab.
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
        let place = place + &self.on_the_way();
        let save_place = match question {
            LoginQuestion::Password(_) => {
                let hosts = self.hosts.read(cx);
                hosts.save_place(host, &login.user, cx)
            }
            LoginQuestion::FromHost { .. } => None,
        };
        let tab = cx.weak_entity();
        let on_answers = move |answers, window: &mut Window, cx: &mut App| {
            // The tab may be gone by now, and its session with it.
            tab.update(cx, |tab, cx| tab.log_in(answers, window, cx))
                .ok();
        };
        let form =
            cx.new(|cx| LoginDialog::new(question, place, save_place, on_answers, window, cx));
        cx.subscribe_in(&form, window, |tab, _, _: &DismissEvent, window, cx| {
            tab.reject(window, cx);
        })
        .detach();
        open_form_dialog(title, ("Log in", "Cancel"), form, window, cx)
    }

    fn log_in(&mut self, answers: LoginAnswers, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Prompt::Login(prompt)) = self.take_prompt(window, cx) else {
            return;
        };
        let LoginAnswers { answers, save } = answers;
        let to_send = answers
            .iter()
            .map(|answer| answer.as_str().to_owned().into());
        self.state = SessionState::Connecting;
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

    /// What a question about a Jump Host says in addition.
    fn on_the_way(&self) -> String {
        match self.is_at_jump_host() {
            true => format!(" It is on the way to {}.", self.host.name),
            false => String::new(),
        }
    }

    /// Sends an input to the Host, in the way that the program there expects it.
    pub(crate) fn send(&self, input: &UserInput, cx: &App) {
        if let Some(session) = &self.session
            && let Some(bytes) = self.terminal.read(cx).bytes_for(input, cx)
        {
            session.send(bytes);
        }
    }

    fn handle_terminal_event(
        &mut self,
        _: Entity<TerminalView>,
        event: &TerminalViewEvent,
        cx: &mut Context<Self>,
    ) {
        if let TerminalViewEvent::TitleChanged(title) = event {
            self.program_title.clone_from(title);
            return cx.notify();
        }
        // Everything else goes nowhere without a session or once it is over.
        let Some(session) = &self.session else {
            return;
        };
        match event {
            TerminalViewEvent::Scrolled(bytes) => session.send(bytes.clone()),
            TerminalViewEvent::Reply(bytes) => session.reply(bytes.clone()),
            TerminalViewEvent::Resized(size) => session.resize(window_size(*size)),
            // Whoever owns the terminal decides where an input goes.
            TerminalViewEvent::Input(_) | TerminalViewEvent::TitleChanged(_) => {}
        }
    }

    fn user(&self, cx: &App) -> String {
        let login = self.login(cx);
        login.map(|login| login.user.clone()).unwrap_or_default()
    }

    /// Why the session has ended, in words for the user.
    fn explain(&self, reason: EndReason) -> String {
        let Host {
            name,
            address,
            port,
            ..
        } = self.host_in_question();
        // The user knows which Host the tab is about.
        let (host, at_start) = match self.is_at_jump_host() {
            true => (name.as_str(), name.as_str()),
            false => ("the host", "The host"),
        };
        match reason {
            EndReason::ClosedByUser => "You closed the session.".to_owned(),
            EndReason::ClosedByHost {
                exit_status: None | Some(0),
            } => format!("{at_start} closed the session."),
            EndReason::ClosedByHost {
                exit_status: Some(status),
            } => format!("{at_start} closed the session with exit status {status}."),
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
                let or_there = match self.is_at_jump_host() {
                    true => "",
                    false => ", or “Forget host key” in the side panel,",
                };
                format!(
                    "{at_start} has another key than the one you trusted, so CryTerm did not log \
                     in. Someone may be intercepting the connection. Only if you know that {host} \
                     was reinstalled is it right to forget the old key. Then choose “Show host \
                     keys”{or_there} and connect again."
                )
            }
            EndReason::AuthenticationRejected => {
                let user = &self.way[self.stop].login.user;
                format!("{at_start} rejected the login as {user}.")
            }
            EndReason::ShellRefused => {
                format!("{at_start} accepted the login, but did not open a shell.")
            }
            EndReason::ConnectionLost => format!("The connection to {host} was lost."),
        }
    }
}

impl EventEmitter<ReconnectRequested> for SessionPane {}

impl Render for SessionPane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self
            .program_title
            .clone()
            .unwrap_or_else(|| format!("{}@{}", self.user(cx), self.host.address));
        let connecting = self.state == SessionState::Connecting || self.state.needs_answer();
        let row = || {
            div()
                .flex()
                .items_center()
                .gap(tokens::SPACE_S)
                .px(tokens::SPACE_S)
                .py(tokens::SPACE_XS)
                .border_b_1()
                .border_color(tokens::BORDER)
        };

        let bar = row()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(TruncatedText::new("session-title", title)),
            )
            .child(
                div()
                    .text_color(tokens::TEXT_MUTED)
                    .child(self.state.label()),
            )
            .when(connecting, |bar| {
                bar.child(
                    Button::new("cancel-connecting")
                        .small()
                        .label("Cancel")
                        .on_click(cx.listener(|tab, _, _, cx| tab.cancel(cx))),
                )
            });
        let obstacle = self.hosts.read(cx).obstacle(&self.host, cx);
        let is_blocked = obstacle.is_some();
        let is_at_jump_host = self.is_at_jump_host();
        let host = match is_at_jump_host {
            true => &self.host_in_question().name,
            false => "this host",
        };
        let end = match self.state {
            SessionState::Ended(reason) => Some(self.explain(reason)),
            SessionState::UnreadablePassword => Some(format!(
                "The password of {host} cannot be read from the vault."
            )),
            SessionState::UnreadableHostKey if is_at_jump_host => Some(format!(
                "The host key of {host} that you trusted cannot be read from the vault, so CryTerm \
                 did not connect. Choose “Show host keys” to forget it and be asked again."
            )),
            SessionState::UnreadableHostKey => Some(
                "The host key you trusted cannot be read from the vault, so CryTerm did not \
                 connect. Choose “Forget host key” in the side panel to be asked about it again."
                    .to_owned(),
            ),
            SessionState::UnsavedHostKey(error) => Some(format!(
                "Your trust in {} is not saved, so CryTerm did not log in. {}",
                if is_at_jump_host { host } else { "the host" },
                explain(error)
            )),
            _ => None,
        };
        let is_about_known_keys = matches!(
            self.state,
            SessionState::Ended(EndReason::HostKeyChanged) | SessionState::UnreadableHostKey
        );
        let show_host_keys = is_about_known_keys.then(|| {
            let host = self.host_in_question();
            let command = Command::ShowHostKeys {
                address: host.address.clone(),
                port: host.port,
                jump_host: host.jump_host,
            };
            Button::new("show-host-keys")
                .small()
                .label("Show host keys")
                .on_click(move |_, window, cx| {
                    window.dispatch_action(Box::new(Run(command.clone())), cx);
                })
        });
        let ended = match (self.state, end, obstacle) {
            (_, Some(end), None) => Some(end),
            (_, Some(end), Some(obstacle)) => Some(format!("{end} {obstacle}")),
            (SessionState::WithoutKey, None, Some(obstacle)) => Some(obstacle.to_string()),
            (SessionState::WithoutKey, None, None) => {
                Some(format!("The key of {host} cannot be read from the vault."))
            }
            _ => None,
        }
        .map(|message| {
            row()
                .id("session-notice")
                .test_support()
                .role(Role::Alert)
                .aria_label(message.clone())
                .child(div().flex_1().min_w_0().child(message))
                .children(show_host_keys)
                .child(
                    Button::new("reconnect")
                        .small()
                        .primary()
                        .label("Reconnect")
                        .disabled(is_blocked)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(ReconnectRequested))),
                )
        });
        let forwarding_refused = self.forwarding_refused.then(|| {
            let dismiss =
                Button::new("dismiss-forwarding-refused").on_click(cx.listener(|tab, _, _, cx| {
                    tab.forwarding_refused = false;
                    cx.notify();
                }));
            let message = "The host does not allow agent forwarding.";
            notice("forwarding-refused", message, dismiss)
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(bar)
            .children(ended)
            .children(forwarding_refused)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(self.terminal.clone())
                    .child(self.key_requests.clone()),
            )
    }
}

/// Reads what the login needs from the Vault. Fails with the state of a session
/// for which that is not possible.
fn read_login(
    hosts: &Entity<Hosts>,
    login: &vault::Login,
    cx: &mut Context<SessionPane>,
) -> Task<Result<Login, SessionState>> {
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
                let text = text.await.map_err(|_| SessionState::WithoutKey)?;
                let key = parse_private_key(text.as_str(), None);
                Some(Arc::new(key.map_err(|_| SessionState::WithoutKey)?))
            }
            None => None,
        };
        let password = match password {
            Some(text) => {
                let text = text.await.map_err(|_| SessionState::UnreadablePassword)?;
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

/// Notifies the observers of the tab at every full minute after `since`, until
/// the tab is gone.
fn announce_minutes(
    since: Instant,
) -> impl AsyncFnOnce(WeakEntity<SessionPane>, &mut AsyncApp) + 'static {
    async move |tab, cx| {
        loop {
            let executor = cx.background_executor();
            let elapsed = executor.now().duration_since(since).as_secs();
            executor.timer(Duration::from_secs(60 - elapsed % 60)).await;
            if tab.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        }
    }
}

/// Passes the events of a session on to its tab until one of them is gone.
async fn follow(
    mut events: SessionEvents,
    feed_time: FeedTime,
    tab: WeakEntity<SessionPane>,
    cx: &mut AsyncWindowContext,
) -> gpui_kit::Result<()> {
    while let Some(event) = events.next().await {
        let SessionEvent::Output(output) = event else {
            tab.update_in(cx, |tab, window, cx| {
                tab.handle_session_event(event, window, cx);
            })?;
            continue;
        };
        let mut pieces = output.chunks(FEED_SIZE).peekable();
        while pieces.peek().is_some() {
            let mut busy = feed_time.0.lock().await;
            if *busy >= FEED_BUDGET {
                // In real time like the output. In the time of GPUI, a test that skips
                // minutes would stop every 4 ms for as long as the Host writes.
                let pause = RUNTIME.spawn(async { sleep(FEED_PAUSE).await });
                pause.await.expect("a pause cannot fail");
                *busy = Duration::ZERO;
            }
            let started = Instant::now();
            // Several pieces, because every update has a cost of its own.
            tab.update(cx, |tab, cx| {
                tab.terminal.update(cx, |terminal, cx| {
                    for piece in pieces.by_ref().take(FEED_STEP) {
                        terminal.feed(piece, cx);
                        if *busy + started.elapsed() >= FEED_BUDGET {
                            break;
                        }
                    }
                });
            })?;
            *busy += started.elapsed();
        }
    }
    Ok(())
}

fn window_size(size: TerminalSize) -> WindowSize {
    WindowSize {
        columns: size.columns,
        rows: size.rows,
        pixel_width: size.pixel_width,
        pixel_height: size.pixel_height,
    }
}
