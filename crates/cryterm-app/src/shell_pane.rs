use std::{ffi::OsString, mem, rc::Rc};

use cryterm_terminal::{TerminalView, TerminalViewEvent, UserInput};
use cryterm_ui::tokens;
use gpui_kit::{
    App, AsyncWindowContext, Context, Entity, Focusable, Global, IntoElement, Render, Role,
    SharedString, Subscription, Task, TestSupportExt, WeakEntity, Window,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
    },
    div,
    prelude::*,
};

use crate::{
    Hosts,
    background::Unfinished,
    local_shell::{self, ShellEnd, ShellEvent, ShellEvents, ShellHandle, ShellOptions},
    output::FeedTime,
    runtime::RUNTIME,
};

/// Every shell that may still run. The app quits after its window and with it the tabs
/// are gone.
#[derive(Default)]
struct OpenShells(Vec<Rc<ShellHandle>>);

impl Global for OpenShells {}

/// Ends all local shells. Quitting waits until they are gone, for which GPUI itself
/// would not give them enough time.
pub(crate) fn end_all(cx: &mut App) {
    for shell in mem::take(&mut cx.default_global::<OpenShells>().0) {
        shell.close();
        let ended = shell.ended();
        let unfinished = Unfinished::new(cx);
        RUNTIME.spawn(async move {
            ended.await;
            drop(unfinished);
        });
    }
}

#[derive(Clone)]
pub(crate) enum ShellState {
    Starting,
    Running,
    Ended(ShellEnd),
}

/// A terminal with a Local Shell.
pub struct ShellPane {
    /// Stays the same, whatever the program calls itself.
    title: SharedString,
    /// See [`ShellOptions::program`].
    program: Option<Vec<OsString>>,
    hosts: Entity<Hosts>,
    state: ShellState,
    /// Whether the Vault is locked, so that nobody can type.
    locked: bool,
    /// The title that the program in the shell has set.
    program_title: Option<String>,
    terminal: Entity<TerminalView>,
    shell: Option<Rc<ShellHandle>>,
    shell_events: Task<()>,
    _subscriptions: [Subscription; 2],
}

impl ShellPane {
    /// Starts the shell at once.
    pub(crate) fn new(
        title: SharedString,
        program: Option<Vec<OsString>>,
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
        let vault_changes = cx.observe(&hosts, |pane, _, cx| {
            pane.follow_terminal_settings(cx);
            cx.notify();
        });
        cx.on_release(|pane, _| pane.close()).detach();
        let mut pane = Self {
            title,
            program,
            hosts,
            state: ShellState::Starting,
            locked: false,
            program_title: None,
            terminal,
            shell: None,
            shell_events: Task::ready(()),
            _subscriptions: [terminal_events, vault_changes],
        };
        pane.follow_terminal_settings(cx);
        pane.start(window, cx);
        pane
    }

    /// While the Vault is locked, the terminal stays as it is.
    fn follow_terminal_settings(&self, cx: &mut Context<Self>) {
        if let Some(settings) = self.hosts.read(cx).terminal_settings(None, cx) {
            self.terminal
                .update(cx, |terminal, cx| terminal.set_settings(settings, cx));
        }
    }

    /// The name of the terminal, by which several can be told apart.
    pub fn title(&self) -> SharedString {
        self.title.clone()
    }

    /// What the program in the shell calls itself.
    pub(crate) fn heading(&self) -> String {
        let title = self.program_title.clone();
        title.unwrap_or_else(|| self.title.to_string())
    }

    pub(crate) fn state_label(&self) -> &'static str {
        match self.state {
            ShellState::Starting => "Starting…",
            ShellState::Running => "Running",
            ShellState::Ended(_) => "Ended",
        }
    }

    pub fn is_running(&self) -> bool {
        matches!(self.state, ShellState::Running)
    }

    pub(crate) fn has_ended(&self) -> bool {
        matches!(self.state, ShellState::Ended(_))
    }

    pub fn terminal(&self) -> &Entity<TerminalView> {
        &self.terminal
    }

    /// Ends the shell and what runs in it. The terminal stays.
    pub(crate) fn close(&self) {
        if let Some(shell) = &self.shell {
            shell.close();
        }
    }

    /// Hides the terminal while the Vault is locked. The shell goes on.
    pub(crate) fn lock(&mut self, cx: &mut Context<Self>) {
        self.locked = true;
        self.terminal
            .update(cx, |terminal, cx| terminal.set_input_enabled(false, cx));
    }

    pub(crate) fn unlock(&mut self, cx: &mut Context<Self>) {
        self.locked = false;
        let enabled = self.is_running();
        self.terminal
            .update(cx, |terminal, cx| terminal.set_input_enabled(enabled, cx));
    }

    /// Starts a shell in the size that the terminal has reported last.
    fn start(&mut self, window: &Window, cx: &mut Context<Self>) {
        let terminal = self.terminal.read(cx);
        let options = ShellOptions {
            program: self.program.clone(),
            size: terminal.reported_size(),
            erase: terminal.settings().backspace.byte(),
        };
        let (shell, events) = local_shell::open(options, RUNTIME.handle());
        let shell = Rc::new(shell);
        let open_shells = &mut cx.default_global::<OpenShells>().0;
        open_shells.retain(|shell| !shell.is_ended());
        open_shells.push(Rc::clone(&shell));
        self.shell = Some(shell);
        self.state = ShellState::Starting;
        let feed_time = FeedTime::shared(cx);
        self.shell_events = cx.spawn_in(window, async move |pane, cx| {
            // Fails when the terminal is gone.
            let _ = follow(events, feed_time, pane, cx).await;
        });
        cx.notify();
    }

    /// The output of the new shell goes on below the old one.
    fn start_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.start(window, cx);
        // The button that was pressed is gone now.
        self.terminal.focus_handle(cx).focus(window, cx);
    }

    fn handle_started(&mut self, cx: &mut Context<Self>) {
        self.state = ShellState::Running;
        self.program_title = None;
        self.terminal.update(cx, |terminal, cx| {
            // A former shell may have left modes behind.
            terminal.restart(cx);
            terminal.set_input_enabled(!self.locked, cx);
        });
        cx.notify();
    }

    fn handle_ended(&mut self, end: ShellEnd, cx: &mut Context<Self>) {
        self.state = ShellState::Ended(end);
        self.terminal
            .update(cx, |terminal, cx| terminal.set_input_enabled(false, cx));
        cx.notify();
    }

    /// Sends an input to the shell, in the way that the program there expects it.
    pub(crate) fn send(&self, input: &UserInput, cx: &App) {
        if let Some(shell) = &self.shell
            && let Some(bytes) = self.terminal.read(cx).bytes_for(input, cx)
        {
            shell.send(bytes);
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
        // Everything else goes nowhere once the shell is over.
        let Some(shell) = &self.shell else {
            return;
        };
        match event {
            TerminalViewEvent::Scrolled(bytes) => shell.send(bytes.clone()),
            TerminalViewEvent::Reply(bytes) => shell.reply(bytes.clone()),
            TerminalViewEvent::Resized(size) => shell.resize(*size),
            // Whoever owns the terminal decides where an input goes.
            TerminalViewEvent::Input(_) | TerminalViewEvent::TitleChanged(_) => {}
        }
    }
}

/// Passes the events of a shell on to its terminal until one of them is gone.
async fn follow(
    mut events: ShellEvents,
    feed_time: FeedTime,
    pane: WeakEntity<ShellPane>,
    cx: &mut AsyncWindowContext,
) -> gpui_kit::Result<()> {
    let terminal = pane.read_with(cx, |pane, _| pane.terminal.downgrade())?;
    while let Some(event) = events.next().await {
        match event {
            ShellEvent::Started => pane.update(cx, |pane, cx| pane.handle_started(cx))?,
            ShellEvent::Output(output) => feed_time.show(&output, &terminal, cx).await?,
            ShellEvent::Ended(end) => pane.update(cx, |pane, cx| pane.handle_ended(end, cx))?,
        }
    }
    Ok(())
}

/// Tells the user why there is no shell any more.
fn explain(end: &ShellEnd) -> String {
    match end {
        ShellEnd::NotStarted(reason) => format!("The shell could not be started. {reason}"),
        ShellEnd::ClosedByUser => "The shell has ended.".to_owned(),
        ShellEnd::Exited(status) => match (status.signal(), status.exit_code()) {
            (Some(signal), _) => format!("The shell was ended by the system ({signal})."),
            (None, 0) => "The shell has ended.".to_owned(),
            (None, code) => format!("The shell has ended with status {code}."),
        },
    }
}

impl Render for ShellPane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ended = match &self.state {
            ShellState::Ended(end) => Some(explain(end)),
            ShellState::Starting | ShellState::Running => None,
        };
        let ended = ended.map(|message| {
            div()
                .id("shell-notice")
                .test_support()
                .role(Role::Alert)
                .aria_label(message.clone())
                .flex()
                .items_center()
                .gap(tokens::SPACE_S)
                .px(tokens::SPACE_S)
                .py(tokens::SPACE_XS)
                .border_b_1()
                .border_color(tokens::BORDER)
                .child(div().flex_1().min_w_0().child(message))
                .child(
                    Button::new("start-again")
                        .small()
                        .primary()
                        .label("Start again")
                        .on_click(cx.listener(|pane, _, window, cx| pane.start_again(window, cx))),
                )
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(ended)
            .child(div().flex_1().min_h_0().child(self.terminal.clone()))
    }
}
