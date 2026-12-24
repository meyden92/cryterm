use std::{
    mem,
    rc::Rc,
    time::{Duration, Instant},
};

use cryterm_ssh::{
    EndReason, Hop, SessionEvent, SessionEvents, SessionHandle, SessionOptions, SessionTimings,
    Stop, WindowSize,
};
use cryterm_terminal::{Monitor, TerminalSize, TerminalView, TerminalViewEvent, UserInput};
use cryterm_ui::tokens;
use cryterm_vault::{self as vault, Host, VaultError};
use gpui_kit::{
    App, AsyncApp, AsyncWindowContext, Context, Entity, EventEmitter, Focusable, Global,
    IntoElement, Render, Role, SharedString, Subscription, Task, TestSupportExt, WeakEntity,
    Window,
    component::{
        Disableable, Sizable,
        button::{Button, ButtonVariants},
    },
    div,
    prelude::*,
};

use crate::{
    Command, Hosts, Run, Start,
    app_window::notice,
    key_requests::KeyRequests,
    login_way::{HostQuestion, LoginWay, NoStart},
    output::FeedTime,
    route::ARROW,
    runtime::RUNTIME,
    vault_state::explain,
};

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

/// The user wants to connect again. Whoever owns the terminal does that with
/// [`SessionPane::reconnect`].
pub(crate) struct ReconnectRequested;

/// What a terminal has only while its session is connected.
struct Running {
    since: Instant,
    monitor: Entity<Monitor>,
    /// Announces every minute.
    _minutes: Task<()>,
}

/// The command that runs in the terminal as soon as it is connected.
enum SnippetToRun {
    /// There was none, or it has run.
    None,
    Waits(String),
    /// The first attempt has ended without a connection, and no other one runs it.
    HasNotRun,
}

/// A terminal that is connected to a Host.
pub struct SessionPane {
    /// As it was when the session began. The Vault may have changed it since.
    host: Host,
    login_way: Entity<LoginWay>,
    /// Stays the same, whatever the program on the Host calls itself.
    title: SharedString,
    hosts: Entity<Hosts>,
    /// Whether the Host was not in the Vault when the terminal was opened.
    is_unsaved: bool,
    timings: SessionTimings,
    state: SessionState,
    /// Whether the Vault is locked, so that nobody can type.
    locked: bool,
    /// The title that the program on the Host has set.
    program_title: Option<String>,
    terminal: Entity<TerminalView>,
    /// `None` until the private key and the password are there.
    session: Option<Rc<SessionHandle>>,
    /// What the Host may do with the keys that are forwarded to it.
    key_requests: Entity<KeyRequests>,
    /// Whether the Host has refused to forward an agent, until the user has seen it.
    forwarding_refused: bool,
    /// Set as long as the session is connected.
    running: Option<Running>,
    snippet: SnippetToRun,
    /// Gets the private key and the password first.
    session_events: Task<()>,
    _subscriptions: [Subscription; 5],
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
        let login_way = cx.new(|cx| LoginWay::new(hosts.clone(), None, cx));
        let answers = cx.observe(&login_way, |pane, login_way, cx| {
            if pane.state.needs_answer() && !login_way.read(cx).is_waiting() {
                pane.state = SessionState::Connecting;
            }
            cx.notify();
        });
        let ends = cx.subscribe(&login_way, |pane, _, reason: &NoStart, cx| {
            pane.set_ended((*reason).into());
            cx.notify();
        });
        let vault_changes = cx.observe_in(&hosts, window, |pane, _, window, cx| {
            pane.follow_terminal_settings(cx);
            pane.key_requests
                .update(cx, |requests, cx| requests.review(window, cx));
            // The mark of a production Host may come or go.
            cx.notify();
        });
        let key_requests = cx.new(|cx| {
            let terminal = terminal.focus_handle(cx);
            KeyRequests::new(hosts.clone(), terminal, cx)
        });
        let request_changes = cx.observe(&key_requests, |_, _, cx| cx.notify());
        let terminal_events = cx.subscribe(&terminal, Self::handle_terminal_event);
        cx.on_release(|pane, _| pane.disconnect()).detach();
        let mut pane = Self {
            is_unsaved: !hosts.read(cx).is_known(host.id, cx),
            host,
            login_way,
            title,
            hosts,
            timings,
            state: SessionState::Connecting,
            locked: false,
            program_title: None,
            terminal,
            session: None,
            key_requests,
            forwarding_refused: false,
            running: None,
            snippet: SnippetToRun::None,
            session_events: Task::ready(()),
            _subscriptions: [
                terminal_events,
                answers,
                ends,
                vault_changes,
                request_changes,
            ],
        };
        pane.follow_terminal_settings(cx);
        pane.connect(window, cx);
        pane
    }

    /// Runs this command once if the first attempt to connect succeeds.
    pub(crate) fn running_first(mut self, command: Option<String>) -> Self {
        if let Some(command) = command {
            self.snippet = SnippetToRun::Waits(command);
        }
        self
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
        let way = self.login_way.read(cx).way();
        let target = way.last().map(|target| &target.login);
        target.or_else(|| self.hosts.read(cx).login(&self.host, cx))
    }

    /// The Jump Hosts of the session, or else those that it would have now. `None` for
    /// a direct connection.
    pub(crate) fn through(&self, cx: &App) -> Option<String> {
        let Some((_, jump_hosts)) = self.login_way.read(cx).way().split_last() else {
            return self.hosts.read(cx).through(&self.host, cx);
        };
        let names: Vec<_> = jump_hosts
            .iter()
            .map(|jump| jump.host.name.as_str())
            .collect();
        (!names.is_empty()).then(|| names.join(ARROW))
    }

    /// Whether the user counts the Host as one now, whatever it was at the beginning.
    pub(crate) fn is_production(&self, cx: &App) -> bool {
        self.hosts.read(cx).is_production(self.host.id, cx)
    }

    /// The name of the terminal, by which the Sessions of a Host can be told apart.
    pub fn title(&self) -> SharedString {
        self.title.clone()
    }

    pub fn state(&self) -> SessionState {
        self.state
    }

    /// What the program on the Host calls itself, or else who has logged in where.
    pub(crate) fn heading(&self, cx: &App) -> String {
        let title = self.program_title.clone();
        title.unwrap_or_else(|| format!("{}@{}", self.user(cx), self.host.address))
    }

    pub(crate) fn is_connecting(&self) -> bool {
        self.state == SessionState::Connecting || self.state.needs_answer()
    }

    /// Whether a dialog above the window asks what this session has to know.
    pub(crate) fn is_asking(&self, cx: &App) -> bool {
        self.login_way.read(cx).is_asking()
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

    /// When the session was connected, unless it is over. The terminal notifies its
    /// observers whenever another minute has passed since then.
    pub fn connected_since(&self) -> Option<Instant> {
        self.running.as_ref().map(|running| running.since)
    }

    /// The small live picture of the terminal while the session is connected.
    pub fn monitor(&self) -> Option<&Entity<Monitor>> {
        self.running.as_ref().map(|running| &running.monitor)
    }

    /// Ends the session. The terminal stays.
    pub fn disconnect(&self) {
        if let Some(session) = &self.session {
            session.close();
        }
    }

    fn set_ended(&mut self, state: SessionState) {
        self.state = state;
        self.forget_snippet();
    }

    /// It must not run any more unless it has already.
    fn forget_snippet(&mut self) {
        if let SnippetToRun::Waits(_) = self.snippet {
            self.snippet = SnippetToRun::HasNotRun;
        }
    }

    /// Ends the session, also if it still waits for the private key or the password.
    pub(crate) fn cancel(&mut self, cx: &mut Context<Self>) {
        // The session may be connected before it hears of this.
        self.forget_snippet();
        if self.session.is_none() && self.state == SessionState::Connecting {
            self.session_events = Task::ready(());
            self.set_ended(SessionState::Ended(EndReason::ClosedByUser));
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
        self.login_way
            .update(cx, |way, cx| way.set_may_ask(shown, window, cx));
    }

    /// See [`LoginWay::review`].
    pub(crate) fn review_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.login_way.update(cx, |way, cx| way.review(window, cx));
    }

    /// Hides the terminal while the Vault is locked. A connected session goes on, but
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
        self.login_way.update(cx, |way, cx| way.refuse(window, cx));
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
        self.snippet = SnippetToRun::None;
        self.connect(window, cx);
        // The button that was pressed is gone now. Later the keyboard may be in
        // use elsewhere.
        self.terminal.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// Gets the private keys and the passwords, and then opens a session with the Host.
    fn connect(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.session = None;
        self.forwarding_refused = false;
        let hops = self.login_way.update(cx, |way, cx| {
            way.begin(self.host.clone(), Start::ByHand, cx)
        });
        if self.login_way.read(cx).way().is_empty() {
            self.set_ended(SessionState::WithoutKey);
            return;
        }
        self.state = SessionState::Connecting;
        self.session_events = cx.spawn_in(window, async move |pane, cx| {
            let hops = match hops.await {
                Ok(hops) => hops,
                Err(reason) => {
                    // Fails when the terminal is gone.
                    let _ = pane.update(cx, |pane, cx| {
                        pane.set_ended(reason.into());
                        cx.notify();
                    });
                    return;
                }
            };
            if let Ok(Some((events, feed_time))) = pane.update(cx, |pane, cx| pane.open(hops, cx)) {
                // Fails when the terminal is gone.
                let _ = follow(events, feed_time, pane, cx).await;
            }
        });
    }

    /// Opens the session in the size that the terminal has reported last.
    fn open(
        &mut self,
        mut hops: Vec<Hop>,
        cx: &mut Context<Self>,
    ) -> Option<(SessionEvents, FeedTime)> {
        let target = hops.pop()?;
        // It may have changed in the queue.
        self.host = self.login_way.read(cx).way().last()?.host.clone();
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
        Some((events, FeedTime::shared(cx)))
    }

    fn handle_session_event(
        &mut self,
        event: SessionEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SessionEvent::HostKey { stop, prompt } => {
                self.state = SessionState::AwaitingHostKey;
                self.ask(stop, HostQuestion::HostKey(prompt), window, cx);
            }
            SessionEvent::LoginQuestion { stop, prompt } => {
                self.state = SessionState::AwaitingLogin;
                self.ask(stop, HostQuestion::Login(prompt), window, cx);
            }
            SessionEvent::ForwardingRefused => self.forwarding_refused = true,
            // May come before `Connected`.
            SessionEvent::SignatureRequest(prompt) => {
                self.key_requests
                    .update(cx, |requests, cx| requests.handle(prompt, window, cx));
            }
            SessionEvent::Connected => {
                self.state = SessionState::Connected;
                self.login_way.update(cx, LoginWay::connected);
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
                if let SnippetToRun::Waits(command) =
                    mem::replace(&mut self.snippet, SnippetToRun::None)
                {
                    self.terminal.update(cx, |terminal, cx| {
                        terminal.enter(UserInput::Run(command), cx);
                    });
                }
            }
            SessionEvent::Output(_) => unreachable!("goes to the terminal"),
            // The terminal has given the reason for the end itself.
            SessionEvent::Ended { .. } if self.has_ended() => {}
            SessionEvent::Ended { stop, reason } => {
                self.login_way
                    .update(cx, |way, cx| way.ended(stop, reason, window, cx));
                self.forwarding_refused = false;
                self.key_requests
                    .update(cx, |requests, cx| requests.refuse_all(window, cx));
                self.set_ended(SessionState::Ended(reason));
                self.running = None;
                self.terminal
                    .update(cx, |terminal, cx| terminal.set_input_enabled(false, cx));
            }
        }
        cx.notify();
    }

    fn ask(
        &mut self,
        stop: Stop,
        question: HostQuestion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.login_way
            .update(cx, |way, cx| way.ask(stop, question, window, cx));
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
}

impl From<NoStart> for SessionState {
    fn from(reason: NoStart) -> Self {
        match reason {
            NoStart::WithoutKey => Self::WithoutKey,
            NoStart::UnreadablePassword => Self::UnreadablePassword,
            NoStart::UnreadableHostKey => Self::UnreadableHostKey,
            NoStart::UnsavedHostKey(error) => Self::UnsavedHostKey(error),
            NoStart::HostKeyChanged => Self::Ended(EndReason::HostKeyChanged),
        }
    }
}

impl EventEmitter<ReconnectRequested> for SessionPane {}

impl Render for SessionPane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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

        let obstacle = self.hosts.read(cx).obstacle(&self.host, cx);
        let is_blocked = obstacle.is_some();
        let login_way = self.login_way.read(cx);
        let jump_host = login_way.jump_host();
        let host = jump_host.map_or("this host", |host| &host.name);
        let end = match self.state {
            SessionState::Ended(reason) => Some(login_way.explain(reason, true)),
            SessionState::UnreadablePassword => Some(format!(
                "The password of {host} cannot be read from the vault."
            )),
            SessionState::UnreadableHostKey if jump_host.is_some() => Some(format!(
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
                jump_host.map_or("the host", |host| &host.name),
                explain(error)
            )),
            _ => None,
        };
        let is_about_known_keys = matches!(
            self.state,
            SessionState::Ended(EndReason::HostKeyChanged) | SessionState::UnreadableHostKey
        );
        let show_host_keys = is_about_known_keys.then(|| {
            let host = jump_host.unwrap_or(&self.host);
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
            let has_not_run = matches!(self.snippet, SnippetToRun::HasNotRun);
            let has_not_run = has_not_run.then(|| {
                let text = "The snippet has not run.";
                div()
                    .id("snippet-not-run")
                    .test_support()
                    .role(Role::Label)
                    .aria_label(text)
                    .child(text)
            });
            row()
                .id("session-notice")
                .test_support()
                .role(Role::Alert)
                .aria_label(message.clone())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(message)
                        .children(has_not_run),
                )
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
            let dismiss = Button::new("dismiss-forwarding-refused").on_click(cx.listener(
                |pane, _, _, cx| {
                    pane.forwarding_refused = false;
                    cx.notify();
                },
            ));
            let message = "The host does not allow agent forwarding.";
            notice("forwarding-refused", message, dismiss)
        });
        div()
            .size_full()
            .flex()
            .flex_col()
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

/// Notifies the observers of the terminal at every full minute after `since`, until
/// it is gone.
fn announce_minutes(
    since: Instant,
) -> impl AsyncFnOnce(WeakEntity<SessionPane>, &mut AsyncApp) + 'static {
    async move |pane, cx| {
        loop {
            let executor = cx.background_executor();
            let elapsed = executor.now().duration_since(since).as_secs();
            executor.timer(Duration::from_secs(60 - elapsed % 60)).await;
            if pane.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        }
    }
}

/// Passes the events of a session on to its terminal until one of them is gone.
async fn follow(
    mut events: SessionEvents,
    feed_time: FeedTime,
    pane: WeakEntity<SessionPane>,
    cx: &mut AsyncWindowContext,
) -> gpui_kit::Result<()> {
    let terminal = pane.read_with(cx, |pane, _| pane.terminal.downgrade())?;
    while let Some(event) = events.next().await {
        let SessionEvent::Output(output) = event else {
            pane.update_in(cx, |pane, window, cx| {
                pane.handle_session_event(event, window, cx);
            })?;
            continue;
        };
        feed_time.show(&output, &terminal, cx).await?;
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
