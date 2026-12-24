//! Asks for what is still open before a Snippet goes to a terminal or to Hosts.

use std::{collections::BTreeMap, mem, time::Instant};

use cryterm_terminal::UserInput;
use cryterm_ui::{ProductionMark, tokens};
use cryterm_vault::Snippet;
use gpui_kit::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, KeyUpEvent, Pixels, Render, Role, SharedString, Subscription, TestSupportExt,
    Window,
    component::{
        input::{Enter, Input, InputState},
        kbd::Kbd,
        scroll::ScrollableElement,
    },
    div,
    prelude::*,
    px,
};

use crate::{
    AreaContext, Command, Run, Sessions, TerminalPane,
    command_text::{FirstShown, whole_command},
    fill,
    form_dialog::{DialogForm, open_form},
    hosts_choice::HostsChoice,
    key_requests::is_new,
    panel_form::labelled,
    risk_bar::{ConfirmRisky, KEY_CONTEXT},
    sessions::SnippetObstacle,
    snippets_panel::hint,
    variables,
    vault_form::named_problem,
};

/// Why a Snippet can only be run.
pub(crate) const RUNS_AT_ONCE: &str =
    "The shell would run these lines right away. Use Run instead.";

/// Why a terminal with an open question takes no Snippet.
pub(crate) const ANSWER_FIRST: &str = "Answer the question above the terminals first.";

const PREVIEW_MAX_HEIGHT: Pixels = px(120.);
/// What the rest of the dialog and the space around it need of the window.
const AROUND_FORM: Pixels = px(220.);

/// What the user wants to do with a Snippet.
#[derive(Clone)]
pub(crate) enum SnippetUse {
    Insert(TerminalPane),
    Run(TerminalPane),
    RunOnHosts,
}

/// Does it. Asks only if something is still open, which includes the Hosts and whether
/// it is meant for a production Host.
/// `enter_is_down` if the user has pressed Enter for this and not released it yet: its
/// repetition must neither agree to the dialog nor run what was inserted.
pub(crate) fn use_snippet(
    snippet: &Snippet,
    how: SnippetUse,
    enter_is_down: bool,
    context: &AreaContext,
    window: &mut Window,
    cx: &mut App,
) {
    let has_variables = !variables(&snippet.command).is_empty();
    if let SnippetUse::Insert(terminal) | SnippetUse::Run(terminal) = &how
        && !has_variables
        && !terminal.is_production(cx)
    {
        let input = how.input(snippet.command.clone());
        return enter(terminal, input, enter_is_down, window, cx);
    }
    open(snippet, how, None, enter_is_down, context, window, cx);
}

/// Inserts it as the Command Palette has asked for. If the terminal would run its lines
/// right away, the user can agree to that.
pub(crate) fn insert_or_offer_to_run(
    snippet: &Snippet,
    terminal: TerminalPane,
    context: &AreaContext,
    window: &mut Window,
    cx: &mut App,
) {
    let can_insert = terminal.terminal(cx).read(cx).can_insert(&snippet.command);
    // The palette acts as soon as Enter goes down.
    let enter_is_down = window.last_input_was_keyboard();
    match can_insert {
        true => {
            let how = SnippetUse::Insert(terminal);
            use_snippet(snippet, how, enter_is_down, context, window, cx);
        }
        false => {
            let reason = Some("The shell would run these lines right away.");
            open(
                snippet,
                SnippetUse::Run(terminal),
                reason,
                enter_is_down,
                context,
                window,
                cx,
            );
        }
    }
}

fn open(
    snippet: &Snippet,
    how: SnippetUse,
    reason: Option<&'static str>,
    enter_is_down: bool,
    context: &AreaContext,
    window: &mut Window,
    cx: &mut App,
) {
    let name = &snippet.name;
    let (title, main) = match &how {
        SnippetUse::Insert(_) => (format!("Insert “{name}”"), "Insert"),
        SnippetUse::Run(_) => (format!("Run “{name}”"), "Run"),
        SnippetUse::RunOnHosts => (format!("Run “{name}” on hosts"), "Run"),
    };
    let form = cx.new(|cx| {
        SnippetDialog::new(
            snippet,
            how,
            reason,
            enter_is_down,
            context.clone(),
            window,
            cx,
        )
    });
    let sessions = context.sessions.clone();
    open_form(title, (main, "Cancel"), form.clone(), sessions, window, cx);
    form.update(cx, |form, cx| form.focus(window, cx));
}

/// Hands it to the terminal, which gets the keyboard.
fn enter(
    terminal: &TerminalPane,
    input: UserInput,
    enter_is_down: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let terminal = terminal.terminal(cx);
    terminal.update(cx, |terminal, cx| terminal.enter(input, cx));
    // A dialog that closes gives the keyboard back to where it was.
    window.defer(cx, move |window, cx| {
        terminal.focus_handle(cx).focus(window, cx);
        if enter_is_down {
            terminal.update(cx, |terminal, _| terminal.ignore_enter_until_released());
        }
    });
}

impl SnippetUse {
    fn input(&self, text: String) -> UserInput {
        match self {
            Self::Insert(_) => UserInput::Insert(text),
            Self::Run(_) | Self::RunOnHosts => UserInput::Run(text),
        }
    }

    /// Why the terminal does not take the text now.
    fn obstacle(&self, text: &str, sessions: &Sessions, cx: &App) -> Option<&'static str> {
        let (Self::Insert(pane) | Self::Run(pane)) = self else {
            return None;
        };
        if let Some(obstacle) = sessions.snippet_obstacle(pane, cx) {
            return Some(match (obstacle, pane) {
                (SnippetObstacle::OpenQuestion, _) => ANSWER_FIRST,
                (_, TerminalPane::Session(_)) => "The session is not connected.",
                (_, TerminalPane::LocalShell(_)) => "The shell has ended.",
            });
        }
        let terminal = pane.terminal(cx);
        let terminal = terminal.read(cx);
        let is_insertion = matches!(self, Self::Insert(_));
        (is_insertion && !terminal.can_insert(text)).then_some(RUNS_AT_ONCE)
    }
}

/// Fills in the Variables of a Snippet and chooses the Hosts for it. If one of them is
/// marked as production, Enter alone does nothing. The Vault may change meanwhile: what
/// the user reads here counts.
pub(crate) struct SnippetDialog {
    context: AreaContext,
    command: String,
    how: SnippetUse,
    /// Why there is a dialog, unless the user has asked for just this.
    reason: Option<&'static str>,
    enter_is_down: bool,
    /// Has the keyboard if there is no field.
    focus_handle: FocusHandle,
    /// One for each Variable, in the order in which they appear.
    values: Vec<(SharedString, Entity<InputState>)>,
    /// Only to run it on Hosts.
    hosts: Option<Entity<HostsChoice>>,
    /// The Variable that still needs a value.
    missing: Option<SharedString>,
    /// The names of the production Hosts that it would go to, and since when the user can
    /// read them here.
    production: (Vec<SharedString>, Instant),
    _host_changes: Subscription,
}

impl SnippetDialog {
    pub fn new(
        snippet: &Snippet,
        how: SnippetUse,
        reason: Option<&'static str>,
        enter_is_down: bool,
        context: AreaContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let values = variables(&snippet.command).into_iter().map(|name| {
            let value = snippet.defaults.get(name).cloned().unwrap_or_default();
            let field = cx.new(|cx| InputState::new(window, cx).default_value(value));
            // The preview follows.
            cx.observe(&field, |_, _, cx| cx.notify()).detach();
            (SharedString::from(name.to_owned()), field)
        });
        let values = values.collect();
        let hosts = matches!(how, SnippetUse::RunOnHosts).then(|| {
            let hosts = cx.new(|cx| HostsChoice::new(context.clone(), window, cx));
            // The main button says how many there are.
            cx.observe(&hosts, |dialog, _, cx| dialog.follow_hosts(cx))
                .detach();
            hosts
        });
        let mut dialog = Self {
            _host_changes: cx.observe(&context.hosts, |dialog, _, cx| dialog.follow_hosts(cx)),
            production: (Vec::new(), cx.background_executor().now()),
            context,
            command: snippet.command.clone(),
            how,
            reason,
            enter_is_down,
            focus_handle: cx.focus_handle(),
            values,
            hosts,
            missing: None,
        };
        dialog.follow_hosts(cx);
        dialog
    }

    fn follow_hosts(&mut self, cx: &mut Context<Self>) {
        let names: Vec<SharedString> = match (&self.how, &self.hosts) {
            (SnippetUse::Insert(terminal) | SnippetUse::Run(terminal), _) => {
                let title = terminal.is_production(cx).then(|| terminal.title(cx));
                title.into_iter().collect()
            }
            (SnippetUse::RunOnHosts, hosts) => {
                let hosts = hosts.iter().flat_map(|hosts| hosts.read(cx).production(cx));
                hosts.map(|host| host.name.clone().into()).collect()
            }
        };
        if names != self.production.0 {
            self.production = (names, cx.background_executor().now());
        }
        cx.notify();
    }

    fn needs_confirmation(&self) -> bool {
        !self.production.0.is_empty()
    }

    /// Gives the keyboard to the first field that is empty, or else to the first one.
    fn focus(&self, window: &mut Window, cx: &mut App) {
        let empty = self.values.iter().find(|(_, field)| is_blank(field, cx));
        let field = empty
            .or(self.values.first())
            .map(|(_, field)| field.focus_handle(cx));
        let hosts = || self.hosts.as_ref().map(|hosts| hosts.focus_handle(cx));
        let focus = field.or_else(hosts);
        let focus = focus.unwrap_or_else(|| self.focus_handle.clone());
        focus.focus(window, cx);
    }

    /// Only the first Enter confirms the dialog, not its repetition.
    fn press_enter(&mut self, cx: &mut Context<Self>) {
        if mem::replace(&mut self.enter_is_down, true) {
            cx.stop_propagation();
        }
    }

    /// The command with all values that there are.
    fn filled(&self, cx: &App) -> String {
        let values = self.values.iter().filter(|(_, field)| !is_blank(field, cx));
        let values =
            values.map(|(name, field)| (name.to_string(), field.read(cx).value().to_string()));
        fill(&self.command, &values.collect::<BTreeMap<_, _>>())
    }

    /// Does it, unless something is missing.
    fn go_on(&mut self, enter_is_down: bool, window: &mut Window, cx: &mut Context<Self>) {
        let blank = self.values.iter().find(|(_, field)| is_blank(field, cx));
        self.missing = blank.map(|(name, _)| name.clone());
        cx.notify();
        if let Some((_, field)) = blank {
            return field.focus_handle(cx).focus(window, cx);
        }
        let command = self.filled(cx);
        match &self.how {
            SnippetUse::Insert(terminal) | SnippetUse::Run(terminal) => {
                // The form says so all the time.
                let sessions = self.context.sessions.read(cx);
                if self.how.obstacle(&command, sessions, cx).is_some() {
                    return;
                }
                let (terminal, input) = (terminal.clone(), self.how.input(command));
                cx.emit(DismissEvent);
                enter(&terminal, input, enter_is_down, window, cx);
            }
            SnippetUse::RunOnHosts => {
                let hosts = self.hosts.as_ref();
                let hosts = hosts.map(|it| it.update(cx, |it, cx| it.choose(window, cx)));
                let hosts = hosts.unwrap_or_default();
                if hosts.is_empty() {
                    return;
                }
                cx.emit(DismissEvent);
                let sessions = self.context.sessions.clone();
                // Only once this dialog is closed, because there may be questions.
                window.defer(cx, move |window, cx| {
                    // The first Area shows the Monitors of the Sessions.
                    window.dispatch_action(Box::new(Run(Command::ShowArea(0))), cx);
                    sessions.update(cx, |sessions, cx| {
                        sessions.run_on(hosts, command, window, cx);
                    });
                });
            }
        }
    }

    /// What stands in the terminal where the Snippet goes, if that has to be confirmed.
    /// It can hold a command that would run together with the Snippet.
    fn line(&self, cx: &App) -> Option<String> {
        let (SnippetUse::Insert(terminal) | SnippetUse::Run(terminal)) = &self.how else {
            return None;
        };
        let line = terminal.terminal(cx).read(cx).command_line();
        line.filter(|line| self.needs_confirmation() && !line.trim().is_empty())
    }

    /// Tells which of the Hosts are marked as production and how to go on.
    fn confirmation(&self, window: &Window) -> Option<impl IntoElement + use<>> {
        if !self.needs_confirmation() {
            return None;
        }
        let text = format!(
            "This goes to {}. Enter alone does nothing.",
            self.production.0.join(", ")
        );
        let keys = Kbd::binding_for_action(&ConfirmRisky, Some(KEY_CONTEXT), window);
        let row = div()
            .id("production-hosts")
            .test_support()
            .role(Role::Status)
            .aria_label(format!("Production. {text}"))
            .flex()
            .items_center()
            .gap(tokens::SPACE_S)
            .child(ProductionMark::new("production"))
            .child(div().flex_1().min_w_0().child(text))
            .children(keys);
        Some(row)
    }
}

fn is_blank(field: &Entity<InputState>, cx: &App) -> bool {
    field.read(cx).value().trim().is_empty()
}

impl DialogForm for SnippetDialog {
    const WIDTH: Option<Pixels> = Some(px(560.));

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.needs_confirmation() {
            self.go_on(self.enter_is_down, window, cx);
        }
    }

    fn press_main(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.needs_confirmation() || !is_new(self.production.1, cx) {
            self.go_on(self.enter_is_down, window, cx);
        }
    }

    fn main_button(&self, cx: &App) -> Option<SharedString> {
        let count = self.hosts.as_ref()?.read(cx).count();
        match count {
            0 => None,
            1 => Some("Run on 1 host".into()),
            _ => Some(format!("Run on {count} hosts").into()),
        }
    }
}

impl EventEmitter<DismissEvent> for SnippetDialog {}

impl Render for SnippetDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let values = self.values.iter().map(|(name, field)| {
            let input = Input::new(field)
                .id(SharedString::from(format!("value-{name}")))
                .aria_label(name.clone());
            let is_missing = self.missing.as_ref() == Some(name) && is_blank(field, cx);
            let problem = is_missing
                .then(|| named_problem("value-problem", format!("Give “{name}” a value.")));
            labelled(name.clone(), input).children(problem)
        });
        let values: Vec<_> = values.collect();
        let filled = self.filled(cx);
        let obstacle = self
            .how
            .obstacle(&filled, self.context.sessions.read(cx), cx);
        let line = self.line(cx).map(|line| {
            let line = whole_command(
                "snippet-line",
                "line",
                &line,
                PREVIEW_MAX_HEIGHT,
                // Output can stand before what the user has begun.
                FirstShown::End,
                window,
                cx,
            );
            labelled("Goes into this line", line)
        });
        let preview = whole_command(
            "snippet-preview",
            "preview",
            &filled,
            PREVIEW_MAX_HEIGHT,
            FirstShown::Start,
            window,
            cx,
        );
        let form = div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .text_size(tokens::FONT_SIZE_M)
            .children(self.reason.map(|text| hint("snippet-reason", text)))
            .children(values)
            .children(line)
            .child(labelled("Preview", preview))
            .children(obstacle.map(|text| named_problem("snippet-obstacle", text)))
            .children(self.hosts.clone())
            .children(self.confirmation(window));
        div()
            .track_focus(&self.focus_handle)
            .when(self.needs_confirmation(), |form| {
                form.key_context(KEY_CONTEXT).on_action(cx.listener(
                    |dialog, _: &ConfirmRisky, window, cx| {
                        if !dialog.enter_is_down {
                            dialog.go_on(true, window, cx);
                        }
                    },
                ))
            })
            // In a field, Enter is this action, and no key event comes.
            .capture_action(cx.listener(|dialog, _: &Enter, _, cx| dialog.press_enter(cx)))
            .capture_key_down(cx.listener(|dialog, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "enter" {
                    dialog.press_enter(cx);
                }
            }))
            .capture_key_up(cx.listener(|dialog, event: &KeyUpEvent, _, _| {
                if event.keystroke.key == "enter" {
                    dialog.enter_is_down = false;
                }
            }))
            .max_h(window.viewport_size().height - AROUND_FORM)
            // The scrollbar covers nothing, and no focus ring is cut off.
            .mx(-tokens::SPACE_S)
            .px(tokens::SPACE_S)
            .py(tokens::SPACE_XS)
            .child(form)
            .overflow_y_scrollbar()
    }
}
