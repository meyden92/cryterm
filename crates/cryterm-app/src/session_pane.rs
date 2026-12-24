use std::{
    mem,
    rc::Rc,
    time::{Duration, Instant},
};

use cryterm_ssh::{
    EndReason, Hop, LoginQuestion, SessionEvent, SessionEvents, SessionHandle, SessionOptions,
    SessionTimings, Stop, WindowSize,
};
use cryterm_sync::Backoff;
use cryterm_terminal::{Monitor, TerminalSize, TerminalView, TerminalViewEvent, UserInput};
use cryterm_ui::tokens;
use cryterm_vault::{self as vault, Host, HostId, OpenTarget, VaultError};
use gpui_kit::{
    App, AsyncApp, AsyncWindowContext, Context, Entity, EventEmitter, Focusable, Global,
    IntoElement, Render, Role, SharedString, Subscription, Task, TestSupportExt, WeakEntity,
    Window,
    component::{
        Disableable, Sizable, WindowExt,
        button::{Button, ButtonVariants},
    },
    div,
    prelude::*,
};
use zeroize::Zeroizing;

use crate::{
    Command, Hosts, Run, Start,
    app_window::notice,
    key_requests::KeyRequests,
    login_way::{HostQuestion, LoginWay, NoStart},
    output::FeedTime,
    risky_input::{Risk, Typed},
    route::{ARROW, Leg},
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
    /// The terminal was opened, but nothing has tried to connect.
    NotBegun,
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
    /// The connection was lost, and the session tries to connect again by itself.
    WaitingToReconnect,
    /// Over, because it could not connect again by itself. It asks nothing on its own,
    /// so that no dialog comes up while the user does something else.
    NeedsUser(Need),
}

/// What only the user can give when a session connects again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    /// Whether to trust the Host.
    HostKey,
    Password,
    /// What the Host asks for itself, such as a one-time code.
    Answer,
    /// Which of the values applies on which two devices disagree.
    Decision,
}

impl SessionState {
    /// Whether the session goes on only after an answer of the user.
    pub(crate) fn needs_answer(self) -> bool {
        matches!(self, Self::AwaitingHostKey | Self::AwaitingLogin)
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::NotBegun => "Not connected",
            Self::Connecting => "Connecting…",
            Self::AwaitingHostKey => "Waiting for your confirmation",
            Self::AwaitingLogin => "Waiting for your answer",
            Self::Connected => "Connected",
            Self::Ended(_)
            | Self::WithoutKey
            | Self::UnreadablePassword
            | Self::UnreadableHostKey
            | Self::UnsavedHostKey(_) => "Ended",
            Self::WaitingToReconnect => "Reconnecting…",
            Self::NeedsUser(_) => "Waiting for you",
        }
    }
}

/// How a session comes back that has lost its connection.
struct Return {
    /// Why it is not connected, as a sentence.
    reason: SharedString,
    /// When the next attempt begins. `None` during one, and while the Vault is locked.
    due: Option<Instant>,
    /// Whether the user has begun this attempt, and so can be asked.
    is_by_hand: bool,
}

/// The user wants to connect again. Whoever owns the terminal does that with
/// [`SessionPane::reconnect`].
pub(crate) struct ReconnectRequested;

const SNIPPET_HAS_NOT_RUN: &str = "The snippet has not run.";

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
    Waits(CommandToRun),
    /// The first attempt has ended without a connection, or the user has not confirmed it
    /// for a production Host. No other attempt runs it.
    HasNotRun,
}

#[derive(Clone)]
pub(crate) struct CommandToRun {
    pub text: String,
    /// Whether the user has confirmed it for a production Host.
    pub on_production: bool,
}

/// A terminal that is connected to a Host.
pub struct SessionPane {
    /// As it was when the session began. The Vault may have changed it since.
    host: Host,
    login_way: Entity<LoginWay>,
    /// Stays the same, whatever the program on the Host calls itself.
    title: SharedString,
    hosts: Entity<Hosts>,
    /// Whether the Host has not been in the Vault since the terminal was opened.
    is_unsaved: bool,
    /// How the Vault leads to the Host. `None` if it was never there.
    way: Option<Vec<Leg>>,
    timings: SessionTimings,
    state: SessionState,
    /// Whether the Vault is locked, so that nobody can type.
    locked: bool,
    /// The title that the program on the Host has set.
    program_title: Option<String>,
    terminal: Entity<TerminalView>,
    typed: Typed,
    /// `None` until the private key and the password are there.
    session: Option<Rc<SessionHandle>>,
    /// What the Host may do with the keys that are forwarded to it.
    key_requests: Entity<KeyRequests>,
    /// Whether the Host has refused to forward an agent, until the user has seen it.
    forwarding_refused: bool,
    /// Set as long as the session is connected.
    running: Option<Running>,
    /// Set from a lost connection on until the session is connected again or gives up.
    coming_back: Option<Return>,
    backoff: Backoff,
    snippet: SnippetToRun,
    /// Waits for the next attempt, or gets the private key and the password first.
    session_events: Task<()>,
    _subscriptions: [Subscription; 5],
}

impl SessionPane {
    /// Connects only with [`Self::connect`]. The command runs once if the first attempt
    /// succeeds.
    pub(crate) fn new(
        host: Host,
        title: SharedString,
        hosts: Entity<Hosts>,
        timings: SessionTimings,
        command: Option<CommandToRun>,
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
            pane.give_up((*reason).into());
            cx.notify();
        });
        let vault_changes = cx.observe_in(&hosts, window, |pane, _, window, cx| {
            pane.follow_host(cx);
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
        let pane = Self {
            is_unsaved: !hosts.read(cx).is_known(host.id, cx),
            way: hosts.read(cx).way_to(host.id, cx),
            host,
            login_way,
            title,
            hosts,
            timings,
            state: SessionState::NotBegun,
            locked: false,
            program_title: None,
            terminal,
            typed: Typed::new(),
            session: None,
            key_requests,
            forwarding_refused: false,
            running: None,
            coming_back: None,
            backoff: Backoff::new(),
            snippet: command.map_or(SnippetToRun::None, SnippetToRun::Waits),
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
        pane
    }

    /// Keeps to the Host in the Vault, also if joining a sync gives it another ID.
    fn follow_host(&mut self, cx: &App) {
        let hosts = self.hosts.read(cx);
        if let Some(host) = hosts.find(self.host.id, cx) {
            self.is_unsaved = false;
            self.host.is_production = host.is_production;
            self.way = hosts.way_to(host.id, cx);
        } else if let Some(way) = &self.way
            && let Some(host) = hosts.at_the_end_of(way, cx)
        {
            self.host = host.clone();
        }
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

    /// The Host as a Workspace names it. One that is not in the Vault keeps its own ID.
    pub(crate) fn saved_host(&self, cx: &App) -> HostId {
        let saved = self.hosts.read(cx).saved_as(&self.host, cx);
        saved.unwrap_or(self.host.id)
    }

    /// What a restart of the app needs to know to open the terminal again.
    pub(crate) fn open_target(&self) -> OpenTarget {
        match self.is_unsaved {
            true => OpenTarget::Unsaved(Box::new(self.host.clone())),
            false => OpenTarget::Host(self.host.id),
        }
    }

    /// Whether nothing connects to the Host before it is restored from the Trash.
    fn is_kept_back(&self, cx: &App) -> bool {
        let host = self.hosts.read(cx).find(self.host.id, cx);
        self.state == SessionState::NotBegun && host.is_some_and(|host| host.deleted_at.is_some())
    }

    /// Connects as if the user had begun it, if the Host is not in the Trash and there is
    /// a way to it. If two devices disagree on that, the user has to decide first, and
    /// this returns `false`.
    pub(crate) fn connect_if_possible(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let hosts = self.hosts.read(cx);
        if self.is_kept_back(cx) || hosts.obstacle(&self.host, cx).is_some() {
            return true;
        }
        if hosts.disputed_way(self.host.id, None, cx).is_some() {
            self.state = SessionState::NeedsUser(Need::Decision);
            return false;
        }
        self.connect(Start::ByHand, window, cx);
        true
    }

    /// Connects after a restart of the app, as after a lost connection: nothing asks the
    /// user, and it tries again by itself.
    pub(crate) fn go_on(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.is_kept_back(cx) {
            self.coming_back = Some(Return {
                reason: "The session ended with the app.".into(),
                due: None,
                is_by_hand: false,
            });
            self.connect_by_itself(window, cx);
        }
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

    /// Whether the user counts the Host as one now, whatever it was at the beginning. One
    /// that is gone from the Vault stays what it was.
    pub(crate) fn is_production(&self, cx: &App) -> bool {
        self.hosts.read(cx).current(&self.host, cx).is_production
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
        let needs_user = matches!(self.state, SessionState::NeedsUser(_));
        self.state.needs_answer() || needs_user || self.wants_key(cx)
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

    /// Whether the user can connect again, be it before the session does so itself.
    pub(crate) fn can_connect(&self, cx: &App) -> bool {
        let is_over = self.has_ended() || self.state == SessionState::WaitingToReconnect;
        is_over && !self.is_kept_back(cx)
    }

    pub(crate) fn has_ended(&self) -> bool {
        matches!(
            self.state,
            SessionState::NotBegun
                | SessionState::Ended(_)
                | SessionState::WithoutKey
                | SessionState::UnreadablePassword
                | SessionState::UnreadableHostKey
                | SessionState::UnsavedHostKey(_)
                | SessionState::NeedsUser(_)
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

    /// It must not run any more unless it has already.
    fn forget_snippet(&mut self) {
        if let SnippetToRun::Waits(_) = self.snippet {
            self.snippet = SnippetToRun::HasNotRun;
        }
    }

    /// Ends the session, also if it still waits for the private key, the password or the
    /// next attempt.
    pub(crate) fn cancel(&mut self, cx: &mut Context<Self>) {
        // The session may be connected before it hears of this.
        self.forget_snippet();
        let has_no_session = match self.state {
            SessionState::Connecting => self.session.is_none(),
            SessionState::WaitingToReconnect => true,
            _ => false,
        };
        self.coming_back = None;
        if has_no_session {
            self.session_events = Task::ready(());
            self.state = SessionState::Ended(EndReason::ClosedByUser);
        }
        self.disconnect();
        cx.notify();
    }

    /// Ends the connection without waiting for the Host.
    fn drop_connection(&mut self) {
        self.disconnect();
        self.session = None;
        self.session_events = Task::ready(());
    }

    /// Whether nobody watches the attempt.
    fn goes_by_itself(&self) -> bool {
        let coming_back = self.coming_back.as_ref();
        coming_back.is_some_and(|coming_back| !coming_back.is_by_hand)
    }

    /// The session is over and does not come back by itself.
    fn give_up(&mut self, state: SessionState) {
        self.coming_back = None;
        self.state = state;
        self.forget_snippet();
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
        self.typed.clear();
        // The system hands typed text to the terminal until the next frame.
        self.terminal
            .update(cx, |terminal, cx| terminal.set_input_enabled(false, cx));
        match self.state {
            SessionState::Connecting | SessionState::WaitingToReconnect
                if let Some(coming_back) = &mut self.coming_back =>
            {
                coming_back.due = None;
                self.drop_connection();
                self.state = SessionState::WaitingToReconnect;
            }
            SessionState::Connecting
            | SessionState::WaitingToReconnect
            | SessionState::AwaitingHostKey
            | SessionState::AwaitingLogin => self.cancel(cx),
            SessionState::NotBegun
            | SessionState::Connected
            | SessionState::Ended(_)
            | SessionState::WithoutKey
            | SessionState::UnreadablePassword
            | SessionState::UnreadableHostKey
            | SessionState::UnsavedHostKey(_)
            | SessionState::NeedsUser(_) => {}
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

    pub(crate) fn unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.locked = false;
        self.pause_forwarding(false);
        let enabled = self.state == SessionState::Connected;
        self.terminal
            .update(cx, |terminal, cx| terminal.set_input_enabled(enabled, cx));
        if self.state == SessionState::WaitingToReconnect {
            self.connect_by_itself(window, cx);
        }
    }

    /// The output of the new session goes on below the old one.
    pub(crate) fn reconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.host = self.hosts.read(cx).current(&self.host, cx).clone();
        // If it fails, the attempts go on.
        if let Some(coming_back) = &mut self.coming_back {
            coming_back.due = None;
            coming_back.is_by_hand = true;
        }
        self.snippet = SnippetToRun::None;
        self.connect(Start::ByHand, window, cx);
        // The button that was pressed is gone now. Later the keyboard may be in
        // use elsewhere, as it is now if there is another question.
        if !window.has_active_dialog(cx) {
            self.terminal.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    /// The next attempt after a lost connection. The keyboard stays where it is, and
    /// nothing asks the user.
    fn connect_by_itself(&mut self, window: &Window, cx: &mut Context<Self>) {
        let hosts = self.hosts.read(cx);
        let is_disputed = hosts.disputed_way(self.host.id, None, cx).is_some();
        if is_disputed {
            self.give_up(SessionState::NeedsUser(Need::Decision));
        } else {
            self.host = hosts.current(&self.host, cx).clone();
            if let Some(coming_back) = &mut self.coming_back {
                coming_back.due = None;
                coming_back.is_by_hand = false;
            }
            self.connect(Start::Automatic, window, cx);
        }
        cx.notify();
    }

    /// Plans the next attempt. While the Vault is locked, that is when it opens.
    fn come_back(&mut self, reason: SharedString, window: &Window, cx: &mut Context<Self>) {
        self.state = SessionState::WaitingToReconnect;
        let now = cx.background_executor().now();
        let due = (!self.locked).then(|| now + self.backoff.next_wait());
        self.coming_back = Some(Return {
            reason,
            due,
            is_by_hand: false,
        });
        let Some(due) = due else {
            return;
        };
        self.session_events = cx.spawn_in(window, async move |pane, cx| {
            loop {
                let executor = cx.background_executor();
                let left = due.saturating_duration_since(executor.now());
                if left.is_zero() {
                    break;
                }
                // The notice counts down in whole seconds.
                let next = Duration::from_secs(whole_seconds(left) - 1);
                executor.timer(left - next).await;
                // Fails when the terminal is gone.
                if pane.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
            let _ = pane.update_in(cx, |pane, window, cx| pane.connect_by_itself(window, cx));
        });
    }

    /// Gets the private keys and the passwords, and then opens a session with the Host.
    pub(crate) fn connect(&mut self, start: Start, window: &Window, cx: &mut Context<Self>) {
        self.session = None;
        self.typed.clear();
        self.forwarding_refused = false;
        let hops = self
            .login_way
            .update(cx, |way, cx| way.begin(self.host.clone(), start, cx));
        if self.login_way.read(cx).way().is_empty() {
            return self.give_up(SessionState::WithoutKey);
        }
        self.state = SessionState::Connecting;
        self.session_events = cx.spawn_in(window, async move |pane, cx| {
            let hops = match hops.await {
                Ok(hops) => hops,
                Err(reason) => {
                    // Fails when the terminal is gone.
                    let _ = pane.update(cx, |pane, cx| {
                        pane.give_up(reason.into());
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
            SessionEvent::HostKey { stop, .. } if self.goes_by_itself() => {
                self.leave_to_user(stop, Need::HostKey, window, cx);
            }
            SessionEvent::LoginQuestion { stop, prompt } if self.goes_by_itself() => {
                let need = match prompt.question() {
                    LoginQuestion::Password(_) => Need::Password,
                    LoginQuestion::FromHost { .. } => Need::Answer,
                };
                self.leave_to_user(stop, need, window, cx);
            }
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
                self.coming_back = None;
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
                    // While the Vault is locked, nobody knows whether the Host is marked.
                    let is_marked_since = self.is_production(cx) && !command.on_production;
                    if self.locked || is_marked_since {
                        self.snippet = SnippetToRun::HasNotRun;
                    } else {
                        self.terminal.update(cx, |terminal, cx| {
                            terminal.enter(UserInput::Run(command.text), cx);
                        });
                    }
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
                self.terminal
                    .update(cx, |terminal, cx| terminal.set_input_enabled(false, cx));
                let running = self.running.take();
                if let Some(Running { since, .. }) = &running {
                    let now = cx.background_executor().now();
                    self.backoff.connected_for(now.duration_since(*since));
                }
                let comes_back = match reason {
                    EndReason::ConnectionLost => running.is_some() || self.coming_back.is_some(),
                    EndReason::Unreachable
                    | EndReason::TimedOut
                    | EndReason::UnreachableFromJumpHost => self.coming_back.is_some(),
                    _ => false,
                };
                if comes_back {
                    let reason = self.login_way.read(cx).explain(reason, true);
                    self.come_back(reason.into(), window, cx);
                } else {
                    self.give_up(SessionState::Ended(reason));
                }
            }
        }
        cx.notify();
    }

    /// Gives up, because a Host asks for something during an attempt that the user has not
    /// begun. An unfinished login would not stay open for long.
    fn leave_to_user(
        &mut self,
        stop: Stop,
        need: Need,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.login_way
            .update(cx, |way, cx| way.leave_unanswered(stop, window, cx));
        self.drop_connection();
        self.give_up(SessionState::NeedsUser(need));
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

    /// Why the user has to confirm an input before [`Self::send`]. Only a production Host
    /// has risks, and a full screen program has no commands.
    pub(crate) fn risk_of(&self, input: &UserInput, cx: &App) -> Option<Risk> {
        if !self.is_production(cx) {
            return None;
        }
        let terminal = self.terminal.read(cx);
        let line = Zeroizing::new(terminal.command_line()?);
        let bytes = Zeroizing::new(terminal.bytes_for(input, cx)?);
        let own = self.hosts.read(cx).risky_patterns(cx);
        self.typed.risk_of(input, &bytes, &line, own)
    }

    /// Sends an input to the Host, in the way that the program there expects it.
    pub(crate) fn send(&mut self, input: &UserInput, cx: &App) {
        if let Some(session) = &self.session
            && let Some(bytes) = self.terminal.read(cx).bytes_for(input, cx)
        {
            if self.is_production(cx) {
                self.typed.follow(input, &bytes);
            }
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
        let has_not_run = matches!(self.snippet, SnippetToRun::HasNotRun);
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
        let is_kept_back = self.is_kept_back(cx);
        let is_blocked = obstacle.is_some() || is_kept_back;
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
            SessionState::NeedsUser(need) => {
                let name = &jump_host.unwrap_or(&self.host).name;
                Some(match need {
                    Need::HostKey => format!("The host key of {name} is not confirmed."),
                    Need::Password => format!("{name} asks for a password."),
                    Need::Answer => format!("{name} asks for a code."),
                    Need::Decision => {
                        format!("Your devices disagree on how to connect to {name}.")
                    }
                })
            }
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
            (SessionState::NotBegun, ..) if is_kept_back => {
                Some("This host is in the trash.".to_owned())
            }
            (SessionState::NotBegun, _, Some(obstacle)) => Some(obstacle.to_string()),
            (SessionState::NotBegun, _, None) => Some("This host is not connected.".to_owned()),
            (_, Some(end), None) => Some(end),
            (_, Some(end), Some(obstacle)) => Some(format!("{end} {obstacle}")),
            (SessionState::WithoutKey, None, Some(obstacle)) => Some(obstacle.to_string()),
            (SessionState::WithoutKey, None, None) => {
                Some(format!("The key of {host} cannot be read from the vault."))
            }
            _ => None,
        }
        .map(|message| {
            let connect = match self.state {
                SessionState::NeedsUser(_) => "Connect",
                _ => "Reconnect",
            };
            let has_not_run = has_not_run.then(|| {
                let text = SNIPPET_HAS_NOT_RUN;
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
                        .label(connect)
                        .disabled(is_blocked)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(ReconnectRequested))),
                )
        });
        let coming_back = self.coming_back.as_ref().map(|Return { reason, due, .. }| {
            let now = cx.background_executor().now();
            let next = match due {
                Some(due) => {
                    let seconds = whole_seconds(due.saturating_duration_since(now));
                    format!("Trying again in {seconds} s.")
                }
                None => "Trying again…".to_owned(),
            };
            row()
                .id("session-notice")
                .test_support()
                .role(Role::Alert)
                // Without the time, or screen readers would read it out every second.
                .aria_label(format!("{reason} CryTerm tries again by itself."))
                .child(div().flex_1().min_w_0().child(format!("{reason} {next}")))
                .when(due.is_some(), |row| {
                    row.child(
                        Button::new("reconnect")
                            .small()
                            .label("Connect now")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(ReconnectRequested))),
                    )
                })
                .child(
                    Button::new("stop-reconnecting")
                        .small()
                        .label("Stop")
                        .on_click(cx.listener(|pane, _, _, cx| pane.cancel(cx))),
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
        // The notice about an end says so itself.
        let has_not_run = has_not_run && self.state == SessionState::Connected;
        let has_not_run = has_not_run.then(|| {
            let dismiss =
                Button::new("dismiss-snippet-not-run").on_click(cx.listener(|pane, _, _, cx| {
                    pane.snippet = SnippetToRun::None;
                    cx.notify();
                }));
            notice("snippet-not-run", SNIPPET_HAS_NOT_RUN, dismiss)
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(ended)
            .children(coming_back)
            .children(forwarding_refused)
            .children(has_not_run)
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

/// As a clock that counts down shows it: the last second counts to its end.
fn whole_seconds(time: Duration) -> u64 {
    time.as_millis().div_ceil(1000) as u64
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
