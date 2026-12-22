use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::LazyLock,
    time::{Duration, Instant},
};

use cryterm_ssh::{
    EndReason, HostKey, HostKeyPrompt, SessionEvent, SessionEvents, SessionHandle, SessionOptions,
    WindowSize,
};
use cryterm_terminal::{TerminalSize, TerminalView, TerminalViewEvent};
use cryterm_ui::{DetailList, tokens};
use gpui_kit::{
    App, AsyncApp, AsyncWindowContext, Context, Entity, Focusable, Global, IntoElement, Render,
    Role, Subscription, Task, TestSupportExt, WeakEntity, Window,
    component::{
        ActiveTheme, Sizable, WindowExt,
        button::{Button, ButtonVariants},
        dialog::{DialogFooter, DialogId},
    },
    div,
    prelude::*,
    px,
};
use tokio::runtime::{self, Runtime};

use crate::{Host, LaunchTarget};

/// Output is shown in pieces this small, between which the time is checked. A
/// few bytes can ask the terminal to do a lot of work.
const FEED_SIZE: usize = 256;

/// How long to show output at a stretch before the rest of the user interface
/// gets its turn, and for how long.
const FEED_BUDGET: Duration = Duration::from_millis(4);
const FEED_PAUSE: Duration = Duration::from_millis(4);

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
/// and port.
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

/// A terminal that is connected to a Host.
pub struct SessionTab {
    host: Host,
    state: SessionState,
    /// Whether the window shows this tab. Another one may have the keyboard.
    shown: bool,
    /// The title that the program on the Host has set.
    title: Option<String>,
    terminal: Entity<TerminalView>,
    /// Whether the terminal processes output. The input it sends meanwhile are
    /// replies to the program, because the user acts at other times.
    feeding: bool,
    session: Rc<RefCell<SessionHandle>>,
    /// The open question about the host key, with its dialog.
    question: Option<(HostKeyPrompt, DialogId)>,
    /// Since when the session is connected, with the task that announces every
    /// minute of it.
    running: Option<(Instant, Task<()>)>,
    _session_events: Task<()>,
    _terminal_events: Subscription,
}

impl SessionTab {
    /// Connects to the Host at once.
    pub fn new(host: Host, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let terminal = cx.new(|cx| {
            let mut terminal = TerminalView::new(window, cx);
            terminal.set_input_enabled(false, cx);
            terminal
        });
        let terminal_events = cx.subscribe(&terminal, Self::handle_terminal_event);
        let (session, session_events) = connect(&host.target, &terminal, window, cx);
        let session = Rc::new(RefCell::new(session));
        cx.on_release(|tab, _| tab.session.borrow().close())
            .detach();
        // The app quits after the window and with it the tab are gone, and waits
        // for this only for a fraction of a second.
        let at_quit = Rc::clone(&session);
        App::on_app_quit(cx, move |_| {
            let session = at_quit.borrow();
            session.close();
            session.ended()
        })
        .detach();
        Self {
            host,
            state: SessionState::Connecting,
            shown: false,
            title: None,
            terminal,
            feeding: false,
            session,
            question: None,
            running: None,
            _session_events: session_events,
            _terminal_events: terminal_events,
        }
    }

    pub fn host(&self) -> &Host {
        &self.host
    }

    pub fn state(&self) -> SessionState {
        self.state
    }

    /// When the session was connected, unless it is over. The tab notifies its
    /// observers whenever another minute has passed since then.
    pub fn connected_since(&self) -> Option<Instant> {
        self.running.as_ref().map(|(since, _)| *since)
    }

    /// Ends the session. The tab stays.
    pub fn disconnect(&self) {
        self.session.borrow().close();
    }

    pub fn terminal(&self) -> &Entity<TerminalView> {
        &self.terminal
    }

    /// Tells the tab whether the window shows it. When it does, the terminal gets
    /// the keyboard.
    pub(crate) fn set_shown(&mut self, shown: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.shown = shown;
        if shown {
            self.terminal.focus_handle(cx).focus(window, cx);
        }
    }

    /// The output of the new session goes on below the old one.
    fn reconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (session, session_events) = connect(&self.host.target, &self.terminal, window, cx);
        self.session.replace(session);
        self._session_events = session_events;
        self.state = SessionState::Connecting;
        cx.notify();
    }

    fn handle_session_event(
        &mut self,
        event: SessionEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SessionEvent::HostKey(prompt) => self.ask(prompt, window, cx),
            SessionEvent::Connected => {
                self.state = SessionState::Connected;
                let since = cx.background_executor().now();
                self.running = Some((since, cx.spawn(announce_minutes(since))));
                self.title = None;
                self.terminal.update(cx, |terminal, cx| {
                    // A former session may have left modes behind.
                    terminal.restart(cx);
                    terminal.set_input_enabled(true, cx);
                });
                if self.shown {
                    self.terminal.focus_handle(cx).focus(window, cx);
                }
            }
            SessionEvent::Output(_) => unreachable!("goes to the terminal"),
            SessionEvent::Ended(reason) => {
                if let Some((_, dialog)) = self.question.take() {
                    window.close_dialog_by_id(dialog, cx);
                }
                self.state = SessionState::Ended(reason);
                self.running = None;
                self.terminal
                    .update(cx, |terminal, cx| terminal.set_input_enabled(false, cx));
            }
        }
        cx.notify();
    }

    /// Asks the user whether to trust the Host. Only `Trust and connect` means
    /// yes.
    fn ask(&mut self, prompt: HostKeyPrompt, window: &mut Window, cx: &mut Context<Self>) {
        self.state = SessionState::AwaitingHostKey;
        let host_key = prompt.host_key();
        let address = self.host.target.host.clone();
        let port = self.host.target.port.to_string();
        let key_type = host_key.key_type().to_owned();
        let fingerprint = host_key.fingerprint();
        let tab = cx.weak_entity();
        let dialog = window.open_alert_dialog(cx, move |alert, _, _| {
            let answer = |trust| {
                let tab = tab.clone();
                move |window: &mut Window, cx: &mut App| {
                    // The tab may be gone by now, and its session with it.
                    tab.update(cx, |tab, cx| tab.answer(trust, window, cx)).ok();
                }
            };
            let (reject, cancel, accept) = (answer(false), answer(false), answer(true));
            let confirm = answer(false);
            alert
                .title("Trust this host?")
                .description(
                    "CryTerm does not know this host yet. Compare the fingerprint with the one \
                     you got from its administrator.",
                )
                .w(px(660.))
                .child(
                    DetailList::new("host-key")
                        .row("Address", address.clone())
                        .row("Port", port.clone())
                        .row("Key type", key_type.clone())
                        .row("Fingerprint", fingerprint.clone())
                        .terminal_font(),
                )
                // Enter without a focused button and Escape. The answer closes the
                // dialog.
                .on_ok(move |_, window, cx| {
                    confirm(window, cx);
                    false
                })
                .on_cancel(move |_, window, cx| {
                    reject(window, cx);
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
        });
        self.question = Some((prompt, dialog));
    }

    fn answer(&mut self, trust: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((prompt, dialog)) = self.question.take() else {
            return;
        };
        window.close_dialog_by_id(dialog, cx);
        self.state = SessionState::Connecting;
        cx.notify();
        if trust {
            let address = (self.host.target.host.clone(), self.host.target.port);
            let host_key = prompt.host_key().clone();
            cx.default_global::<TrustedHosts>()
                .0
                .insert(address, host_key);
            prompt.accept();
        } else {
            prompt.reject();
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
                self.session.borrow().reply(bytes.clone());
            }
            TerminalViewEvent::Input(bytes) => self.session.borrow().send(bytes.clone()),
            TerminalViewEvent::Resized(size) => {
                self.session.borrow().resize(window_size(*size));
            }
            TerminalViewEvent::TitleChanged(title) => {
                self.title.clone_from(title);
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
            .title
            .clone()
            .unwrap_or_else(|| format!("{}@{}", self.host.target.user, self.host.target.host));
        let connecting = matches!(
            self.state,
            SessionState::Connecting | SessionState::AwaitingHostKey
        );
        let border = cx.theme().border;
        let row = || {
            div()
                .flex()
                .items_center()
                .gap(tokens::SPACE_S)
                .px(tokens::SPACE_S)
                .py(tokens::SPACE_XS)
                .border_b_1()
                .border_color(border)
        };

        let bar = row()
            .child(div().flex_1().min_w_0().truncate().child(title))
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.state.label()),
            )
            .when(connecting, |bar| {
                bar.child(
                    Button::new("cancel-connecting")
                        .small()
                        .label("Cancel")
                        .on_click(cx.listener(|tab, _, _, _| tab.session.borrow().close())),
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

/// Opens a session with the target in the size the terminal has reported last.
fn connect(
    target: &LaunchTarget,
    terminal: &Entity<TerminalView>,
    window: &Window,
    cx: &mut Context<SessionTab>,
) -> (SessionHandle, Task<()>) {
    let address = (target.host.clone(), target.port);
    let options = SessionOptions {
        host: target.host.clone(),
        port: target.port,
        user: target.user.clone(),
        key: target.key.clone(),
        expected_host_key: cx.default_global::<TrustedHosts>().0.get(&address).cloned(),
        size: window_size(terminal.read(cx).reported_size()),
        timings: target.timings,
    };
    let (session, events) = cryterm_ssh::open(options, RUNTIME.handle());
    let events = cx.spawn_in(window, async move |tab, cx| {
        // Fails when the tab is gone.
        let _ = follow(events, tab, cx).await;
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
    tab: WeakEntity<SessionTab>,
    cx: &mut AsyncWindowContext,
) -> gpui_kit::Result<()> {
    let mut busy = Duration::ZERO;
    while let Some(event) = events.next().await {
        let SessionEvent::Output(output) = event else {
            tab.update_in(cx, |tab, window, cx| {
                tab.handle_session_event(event, window, cx);
            })?;
            continue;
        };
        for piece in output.chunks(FEED_SIZE) {
            if busy >= FEED_BUDGET {
                cx.background_executor().timer(FEED_PAUSE).await;
                busy = Duration::ZERO;
            }
            let started = Instant::now();
            tab.update(cx, |tab, cx| {
                tab.feeding = true;
                tab.terminal
                    .update(cx, |terminal, cx| terminal.feed(piece, cx));
            })?;
            // By now the tab has got the events of the terminal.
            tab.update(cx, |tab, _| tab.feeding = false)?;
            busy += started.elapsed();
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
