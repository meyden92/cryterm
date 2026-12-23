use std::{
    collections::HashMap,
    mem,
    rc::Rc,
    sync::LazyLock,
    time::{Duration, Instant},
};

use cryterm_ssh::{
    EndReason, HostKey, HostKeyPrompt, SessionEvent, SessionEvents, SessionHandle, SessionOptions,
    WindowSize,
};
use cryterm_terminal::{Monitor, TerminalSize, TerminalView, TerminalViewEvent};
use cryterm_ui::{DetailList, TruncatedText, tokens};
use gpui_kit::{
    App, AsyncApp, AsyncWindowContext, Context, Entity, Focusable, Global, IntoElement, Render,
    Role, SharedString, Subscription, Task, TestSupportExt, WeakEntity, Window,
    component::{
        Sizable, WindowExt,
        button::{Button, ButtonVariants},
        dialog::{DialogEntrance, DialogFooter, DialogId},
    },
    div,
    prelude::*,
    px,
};
use tokio::{
    runtime::{self, Runtime},
    sync::Mutex,
};

use crate::{Host, Hosts, LaunchTarget};

/// Output is shown in pieces this small, between which the time is checked. A
/// few bytes can ask the terminal to do a lot of work.
const FEED_SIZE: usize = 256;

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

/// The only Tokio runtime of the app. It is never shut down, because that would
/// wait for a name lookup that is still running.
static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
    runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("the system can start threads")
});

/// The host keys that the user has accepted since the app started, by address
/// and port. Only a click on `Trust and connect` adds one.
#[derive(Default)]
struct TrustedHosts(HashMap<(String, u16), HostKey>);

impl Global for TrustedHosts {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionState {
    Connecting,
    /// A dialog asks the user whether to trust the Host.
    AwaitingHostKey,
    Connected,
    Ended(EndReason),
}

impl SessionState {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Connecting => "Connecting…",
            Self::AwaitingHostKey => "Waiting for your confirmation",
            Self::Connected => "Connected",
            Self::Ended(_) => "Ended",
        }
    }
}

/// The open question whether to trust the Host.
struct Question {
    prompt: HostKeyPrompt,
    /// Open as long as the window shows the tab, unless another dialog was there
    /// first.
    dialog: Option<DialogId>,
}

/// What a tab has only while its session is connected.
struct Running {
    since: Instant,
    monitor: Entity<Monitor>,
    /// Announces every minute.
    _minutes: Task<()>,
}

/// A terminal that is connected to a Host.
pub struct SessionTab {
    host: Host,
    /// Stays the same, whatever the program on the Host calls itself.
    title: SharedString,
    hosts: Entity<Hosts>,
    state: SessionState,
    /// Whether the window shows this tab. Another one may have the keyboard.
    shown: bool,
    /// Whether the Vault is locked, so that nobody can type.
    locked: bool,
    /// The title that the program on the Host has set.
    program_title: Option<String>,
    terminal: Entity<TerminalView>,
    /// Whether the terminal processes output. The input it sends meanwhile are
    /// replies to the program, because the user acts at other times.
    feeding: bool,
    session: Rc<SessionHandle>,
    question: Option<Question>,
    /// Set as long as the session is connected.
    running: Option<Running>,
    _session_events: Task<()>,
    _subscriptions: [Subscription; 2],
}

impl SessionTab {
    /// Connects to the Host at once.
    pub fn new(
        host: Host,
        title: SharedString,
        hosts: Entity<Hosts>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let terminal = cx.new(|cx| {
            let mut terminal = TerminalView::new(window, cx);
            terminal.set_input_enabled(false, cx);
            terminal
        });
        let terminal_events = cx.subscribe(&terminal, Self::handle_terminal_event);
        let (session, session_events) = connect(&host, &hosts, &terminal, window, cx);
        cx.on_release(|tab, _| tab.disconnect()).detach();
        Self {
            host,
            title,
            hosts,
            state: SessionState::Connecting,
            shown: false,
            locked: false,
            program_title: None,
            terminal,
            feeding: false,
            session,
            question: None,
            running: None,
            _session_events: session_events,
            _subscriptions: [
                terminal_events,
                // Another tab may have settled the question of this one.
                cx.observe_global_in::<TrustedHosts>(window, Self::review_question),
            ],
        }
    }

    pub fn host(&self) -> &Host {
        &self.host
    }

    /// The name of the tab, by which the Sessions of a Host can be told apart.
    pub fn title(&self) -> SharedString {
        self.title.clone()
    }

    pub fn state(&self) -> SessionState {
        self.state
    }

    /// Whether a dialog above the window asks about the host key.
    pub(crate) fn is_asking(&self) -> bool {
        let question = self.question.as_ref();
        question.is_some_and(|question| question.dialog.is_some())
    }

    pub(crate) fn has_ended(&self) -> bool {
        matches!(self.state, SessionState::Ended(_))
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

    /// Ends the session, whatever it is doing. The tab stays.
    pub fn disconnect(&self) {
        self.session.close();
    }

    pub fn terminal(&self) -> &Entity<TerminalView> {
        &self.terminal
    }

    /// Tells the tab whether the window shows it. When it does, the terminal gets
    /// the keyboard, unless there is a question to ask.
    pub(crate) fn set_shown(&mut self, shown: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.shown = shown;
        if let Some(question) = &mut self.question
            && let Some(dialog) = question.dialog.take()
        {
            window.close_dialog_by_id(dialog, cx);
        }
        if shown {
            self.terminal.focus_handle(cx).focus(window, cx);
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
            SessionState::Connecting | SessionState::AwaitingHostKey => self.disconnect(),
            SessionState::Connected | SessionState::Ended(_) => {}
        }
    }

    pub(crate) fn unlock(&mut self, cx: &mut Context<Self>) {
        self.locked = false;
        let enabled = self.state == SessionState::Connected;
        self.terminal
            .update(cx, |terminal, cx| terminal.set_input_enabled(enabled, cx));
    }

    /// The output of the new session goes on below the old one.
    pub(crate) fn reconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (session, session_events) =
            connect(&self.host, &self.hosts, &self.terminal, window, cx);
        self.session = session;
        self._session_events = session_events;
        self.state = SessionState::Connecting;
        // The button that was pressed is gone now. Later the keyboard may be in
        // use elsewhere.
        self.terminal.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn handle_session_event(
        &mut self,
        event: SessionEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SessionEvent::HostKey(prompt) => {
                self.state = SessionState::AwaitingHostKey;
                self.question = Some(Question {
                    prompt,
                    dialog: None,
                });
                self.review_question(window, cx);
            }
            SessionEvent::Connected => {
                self.state = SessionState::Connected;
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
            SessionEvent::Ended(_) if self.has_ended() => {}
            SessionEvent::Ended(reason) => {
                self.take_prompt(window, cx);
                self.state = SessionState::Ended(reason);
                self.running = None;
                self.terminal
                    .update(cx, |terminal, cx| terminal.set_input_enabled(false, cx));
            }
        }
        cx.notify();
    }

    /// Settles the open question if the user has trusted a key of this address
    /// since the session began. Otherwise asks, but not while another tab is
    /// shown or while another dialog has the keyboard. Whoever closes that one
    /// calls this.
    pub(crate) fn review_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(question) = &mut self.question else {
            return;
        };
        let Some(trusted) = trusted_host_key(&self.host.target, cx) else {
            if self.shown && question.dialog.is_none() && !window.has_active_dialog(cx) {
                let dialog = ask(&self.host.target, question.prompt.host_key(), window, cx);
                question.dialog = Some(dialog);
            }
            return;
        };
        let Some(prompt) = self.take_prompt(window, cx) else {
            return;
        };
        if trusted == *prompt.host_key() {
            self.state = SessionState::Connecting;
            prompt.accept();
            cx.notify();
        } else {
            prompt.reject();
            self.handle_session_event(SessionEvent::Ended(EndReason::HostKeyChanged), window, cx);
        }
    }

    /// Ends the open question, whose prompt is still to be answered.
    fn take_prompt(&mut self, window: &mut Window, cx: &mut App) -> Option<HostKeyPrompt> {
        let Question { prompt, dialog } = self.question.take()?;
        if let Some(dialog) = dialog {
            window.close_dialog_by_id(dialog, cx);
        }
        Some(prompt)
    }

    /// The user trusts the key that the dialog has shown.
    fn trust(&mut self, host_key: HostKey, cx: &mut Context<Self>) {
        if self.question.is_some() {
            // Every tab that asks about this address observes this.
            cx.default_global::<TrustedHosts>()
                .0
                .insert(address(&self.host.target), host_key);
        }
    }

    fn reject(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(prompt) = self.take_prompt(window, cx) {
            self.state = SessionState::Connecting;
            prompt.reject();
            cx.notify();
        }
    }

    fn handle_terminal_event(
        &mut self,
        _: Entity<TerminalView>,
        event: &TerminalViewEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            // Both go nowhere once the session is over.
            TerminalViewEvent::Input(bytes) if self.feeding => {
                self.session.reply(bytes.clone());
            }
            TerminalViewEvent::Input(bytes) => self.session.send(bytes.clone()),
            TerminalViewEvent::Resized(size) => {
                self.session.resize(window_size(*size));
            }
            TerminalViewEvent::TitleChanged(title) => {
                self.program_title.clone_from(title);
                cx.notify();
            }
        }
    }

    /// Why the session has ended, in words for the user.
    fn explain(&self, reason: EndReason) -> String {
        let LaunchTarget {
            host, port, user, ..
        } = &self.host.target;
        match reason {
            EndReason::ClosedByUser => "You closed the session.".to_owned(),
            EndReason::ClosedByHost {
                exit_status: None | Some(0),
            } => "The host closed the session.".to_owned(),
            EndReason::ClosedByHost {
                exit_status: Some(status),
            } => format!("The host closed the session with exit status {status}."),
            EndReason::Unreachable => {
                format!("Cannot reach an SSH server at {host}, port {port}.")
            }
            EndReason::TimedOut => "The host did not answer in time.".to_owned(),
            EndReason::NegotiationFailed => {
                "Cannot agree on a secure connection with the host. It may only support outdated \
                 algorithms."
                    .to_owned()
            }
            EndReason::HostKeyRejected => {
                "You did not trust the host, so CryTerm did not log in.".to_owned()
            }
            EndReason::HostKeyChanged => "The host has another key than the one you trusted, so \
                 CryTerm did not log in. Someone may be intercepting the connection."
                .to_owned(),
            EndReason::AuthenticationRejected => {
                format!("The host rejected the login as {user} with this key.")
            }
            EndReason::ShellRefused => {
                "The host accepted the login, but did not open a shell.".to_owned()
            }
            EndReason::ConnectionLost => "The connection to the host was lost.".to_owned(),
        }
    }
}

impl Render for SessionTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self
            .program_title
            .clone()
            .unwrap_or_else(|| self.host.target.user_at_host());
        let connecting = matches!(
            self.state,
            SessionState::Connecting | SessionState::AwaitingHostKey
        );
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
                        .on_click(cx.listener(|tab, _, _, _| tab.disconnect())),
                )
            });
        let notice = match self.state {
            SessionState::Ended(reason) => Some(self.explain(reason)),
            _ => None,
        }
        .map(|message| {
            row()
                .id("session-notice")
                .test_support()
                .role(Role::Alert)
                .aria_label(message.clone())
                .child(div().flex_1().min_w_0().child(message))
                .child(
                    Button::new("reconnect")
                        .small()
                        .primary()
                        .label("Reconnect")
                        .on_click(cx.listener(|tab, _, window, cx| tab.reconnect(window, cx))),
                )
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(bar)
            .children(notice)
            .child(div().flex_1().min_h_0().child(self.terminal.clone()))
    }
}

fn address(target: &LaunchTarget) -> (String, u16) {
    (target.host.clone(), target.port)
}

/// The key that the user has accepted for this address.
fn trusted_host_key(target: &LaunchTarget, cx: &App) -> Option<HostKey> {
    let trusted = cx.try_global::<TrustedHosts>()?;
    trusted.0.get(&address(target)).cloned()
}

/// Opens the dialog that asks whether to trust the Host of a tab. Only `Trust and
/// connect` means yes.
fn ask(
    target: &LaunchTarget,
    host_key: &HostKey,
    window: &mut Window,
    cx: &mut Context<SessionTab>,
) -> DialogId {
    let address = target.host.clone();
    let port = target.port.to_string();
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
            move |cx: &mut App| {
                tab.update(cx, |tab, cx| tab.trust(host_key.clone(), cx))
                    .ok();
            }
        };
        alert
            .title("Trust this host?")
            .description(
                "CryTerm does not know this host yet. Compare the fingerprint with the one \
                 you got from its administrator.",
            )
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
                            .on_click(move |_, _, cx| accept(cx)),
                    ),
            )
    })
}

/// Opens a session with the Host in the size the terminal has reported last, and
/// notes that the Host is used.
fn connect(
    host: &Host,
    hosts: &Entity<Hosts>,
    terminal: &Entity<TerminalView>,
    window: &Window,
    cx: &mut Context<SessionTab>,
) -> (Rc<SessionHandle>, Task<()>) {
    hosts.update(cx, |hosts, cx| hosts.mark_used(host.id, cx));
    let target = &host.target;
    let options = SessionOptions {
        host: target.host.clone(),
        port: target.port,
        user: target.user.clone(),
        key: target.key.clone(),
        expected_host_key: trusted_host_key(target, cx),
        size: window_size(terminal.read(cx).reported_size()),
        timings: target.timings,
    };
    let (session, events) = cryterm_ssh::open(options, RUNTIME.handle());
    let session = Rc::new(session);
    let open_sessions = &mut cx.default_global::<OpenSessions>().0;
    open_sessions.retain(|session| !session.is_ended());
    open_sessions.push(Rc::clone(&session));
    let feed_time = cx.default_global::<FeedTime>().clone();
    let events = cx.spawn_in(window, async move |tab, cx| {
        // Fails when the tab is gone.
        let _ = follow(events, feed_time, tab, cx).await;
    });
    (session, events)
}

/// Notifies the observers of the tab at every full minute after `since`, until
/// the tab is gone.
fn announce_minutes(
    since: Instant,
) -> impl AsyncFnOnce(WeakEntity<SessionTab>, &mut AsyncApp) + 'static {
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
    tab: WeakEntity<SessionTab>,
    cx: &mut AsyncWindowContext,
) -> gpui_kit::Result<()> {
    while let Some(event) = events.next().await {
        let SessionEvent::Output(output) = event else {
            tab.update_in(cx, |tab, window, cx| {
                tab.handle_session_event(event, window, cx);
            })?;
            continue;
        };
        for piece in output.chunks(FEED_SIZE) {
            let mut busy = feed_time.0.lock().await;
            if *busy >= FEED_BUDGET {
                cx.background_executor().timer(FEED_PAUSE).await;
                *busy = Duration::ZERO;
            }
            let started = Instant::now();
            tab.update(cx, |tab, cx| {
                tab.feeding = true;
                tab.terminal
                    .update(cx, |terminal, cx| terminal.feed(piece, cx));
            })?;
            // By now the tab has got the events of the terminal.
            tab.update(cx, |tab, _| tab.feeding = false)?;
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
