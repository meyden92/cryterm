use std::{
    collections::{HashMap, VecDeque},
    ffi::OsString,
    rc::Rc,
};

use cryterm_ssh::SessionTimings;
use cryterm_terminal::TerminalView;
use cryterm_vault::{
    EntryValue, Host, HostId, Layout, OpenTabs, OpenTarget, OpenTerminalId, SavedTerminal, Side,
    WorkspaceId,
};
use gpui_kit::{
    App, AppContext, Context, Entity, EntityId, SharedString, Window, component::WindowExt,
};

use crate::{
    Hosts, PaneTarget, SessionPane, SessionState, ShellPane, Start, TerminalPane, WorkspaceTab,
    Workspaces,
    disputed_way::{Goal, WayWords, ask_about},
    question::{self, Ending, Question},
    route::Obstacle,
    session_pane::{CommandToRun, ReconnectRequested},
    workspace_tab::TabDropped,
};

/// Where a new terminal goes.
#[derive(Clone, Copy)]
enum Place {
    NewTab,
    /// The same without showing the tab.
    HiddenTab,
    /// On this side of a terminal, or into a new tab if that is gone.
    Beside(EntityId, Side),
}

/// The Session that the user wants to begin.
#[derive(Clone)]
enum Beginning {
    New(Box<Host>, Place),
    /// In a new tab that is not shown. Runs this command once it is connected.
    Run(Box<Host>, CommandToRun),
    /// In a terminal that has had one.
    Again(EntityId),
}

pub(crate) enum SnippetObstacle {
    NotRunning,
    /// Nothing gets past the question about a risky input.
    OpenQuestion,
}

/// Owns all tabs with their terminals, their order and which of them is shown.
pub struct Sessions {
    hosts: Entity<Hosts>,
    workspaces: Entity<Workspaces>,
    /// Of all new Sessions.
    timings: SessionTimings,
    /// The program of all new Local Shells with its arguments. Without one, the shell
    /// that the user has chosen in the system.
    local_shell: Option<Vec<OsString>>,
    tabs: Vec<Entity<WorkspaceTab>>,
    /// The tab that is shown, or `None` for the Vault.
    active: Option<EntityId>,
    /// Every tab, in the order in which they were last shown.
    history: Vec<EntityId>,
    /// The terminals of a Workspace for which the user still has to be asked about the
    /// way to the Host. Only one dialog is open at a time.
    undecided: VecDeque<EntityId>,
}

impl Sessions {
    /// Takes the logins from the Hosts and notes every new connection there.
    pub fn new(hosts: Entity<Hosts>, workspaces: Entity<Workspaces>) -> Self {
        Self {
            hosts,
            workspaces,
            timings: SessionTimings::default(),
            local_shell: None,
            tabs: Vec::new(),
            active: None,
            history: Vec::new(),
            undecided: VecDeque::new(),
        }
    }

    /// For tests, which need shorter ones.
    pub fn set_timings(&mut self, timings: SessionTimings) {
        self.timings = timings;
    }

    /// For tests, which need one that is the same everywhere.
    pub fn set_local_shell(&mut self, program: Vec<OsString>) {
        self.local_shell = Some(program);
    }

    /// Why a Session with the Host cannot be started, unless there is one already.
    pub(crate) fn obstacle(&self, host: &Host, cx: &App) -> Option<Obstacle> {
        if self.has_session(host.id, cx) {
            return None;
        }
        self.hosts.read(cx).obstacle(host, cx)
    }

    /// Shows the terminal of the Host. If its Session has ended, it connects again.
    /// Among several, the one last shown counts, preferably with a Session that
    /// goes on. Without any, starts a Session in a new tab.
    pub fn connect(&mut self, host: &Host, window: &mut Window, cx: &mut Context<Self>) {
        let mut open = self.recent(host.id, cx);
        let going_on = open.iter().position(|pane| !pane.read(cx).has_ended());
        if open.is_empty() {
            return self.open_another(host, window, cx);
        }
        let id = open.swap_remove(going_on.unwrap_or(0)).entity_id();
        self.show_terminal(id, window, cx);
        self.begin(Beginning::Again(id), None, window, cx);
    }

    /// Starts a Session in a new tab, even if the Host has one already.
    pub fn open_another(&mut self, host: &Host, window: &mut Window, cx: &mut Context<Self>) {
        self.open(PaneTarget::Host(Box::new(host.clone())), window, cx);
    }

    /// Runs the command once on each of the Hosts, in a new tab that is not shown. Also
    /// if a Host has a Session already. The user has confirmed it for those of them that
    /// are marked as production.
    pub(crate) fn run_on(
        &mut self,
        hosts: Vec<Host>,
        command: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for host in hosts {
            let command = CommandToRun {
                text: command.clone(),
                on_production: host.is_production,
            };
            let beginning = Beginning::Run(Box::new(host), command);
            self.begin(beginning, None, window, cx);
        }
    }

    /// Starts a Local Shell in a new tab.
    pub fn open_shell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open(PaneTarget::LocalShell, window, cx);
    }

    /// Starts this in a new tab.
    pub fn open(&mut self, target: PaneTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.open_at(Place::NewTab, target, window, cx);
    }

    /// Starts this on that side of the active terminal, if it has room for it.
    pub fn split(
        &mut self,
        side: Side,
        target: PaneTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.active().map(|tab| tab.read(cx)) else {
            return;
        };
        if tab.can_split(side) {
            let beside = tab.active().id();
            self.open_at(Place::Beside(beside, side), target, window, cx);
        }
    }

    fn ask_undecided(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while !window.has_active_dialog(cx)
            && let Some(pane) = self.undecided.pop_front()
        {
            self.begin(Beginning::Again(pane), None, window, cx);
        }
    }

    fn open_at(
        &mut self,
        place: Place,
        target: PaneTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            PaneTarget::Host(host) => self.begin(Beginning::New(host, place), None, window, cx),
            PaneTarget::LocalShell => {
                let shell = self.new_shell(&[], window, cx);
                self.add(shell, place, window, cx);
            }
        }
    }

    /// Shows the tab of the Workspace, or opens one with everything in it.
    pub fn open_workspace(&mut self, id: WorkspaceId, window: &mut Window, cx: &mut Context<Self>) {
        let mut tabs = self.tabs.iter();
        if let Some(tab) = tabs.find(|tab| tab.read(cx).saved_as() == Some(id)) {
            return self.show(Some(tab.entity_id()), window, cx);
        }
        let Some(workspace) = self.workspaces.read(cx).get(id, cx).cloned() else {
            return;
        };
        let mut opened = Vec::new();
        let layout = workspace.layout.map(|terminal| {
            let terminal = match terminal {
                SavedTerminal::LocalShell => self.new_shell(&opened, window, cx),
                SavedTerminal::Host(host) => {
                    let host = self.hosts.read(cx).find(host, cx).cloned();
                    let host = host.expect("a workspace has only hosts that are in the vault");
                    TerminalPane::Session(self.new_session(host, &opened, None, window, cx))
                }
            };
            opened.push(terminal.clone());
            terminal
        });
        let tab = self.add_tab(layout, window, cx);
        tab.update(cx, |tab, cx| {
            tab.set_view(workspace.view, cx);
            tab.set_saved_as(id, cx);
        });
        self.show(Some(tab.entity_id()), window, cx);
        let sessions = opened.iter().filter_map(TerminalPane::session);
        let undecided = sessions
            .filter(|pane| !pane.update(cx, |pane, cx| pane.connect_if_possible(window, cx)))
            .map(Entity::entity_id);
        self.undecided.extend(undecided);
        self.ask_undecided(window, cx);
    }

    /// Opens what was open when the app ended, without Hosts that are not in the Vault any
    /// more. `show_history` fills every terminal before something runs in it. Returns which
    /// one each of them was.
    pub(crate) fn restore(
        &mut self,
        open: OpenTabs,
        show_history: impl Fn(OpenTerminalId, &mut TerminalView, &mut Context<TerminalView>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> HashMap<EntityId, OpenTerminalId> {
        let mut opened = HashMap::new();
        let mut going_on = Vec::new();
        let mut shown = None;
        for (index, saved) in open.tabs.into_iter().enumerate() {
            let is_gone = |target: &OpenTarget| match target {
                OpenTarget::Host(host) => !self.hosts.read(cx).is_known(*host, cx),
                OpenTarget::Unsaved(_) | OpenTarget::LocalShell => false,
            };
            let Some(layout) = saved.layout.without(|it| is_gone(&it.target)) else {
                continue;
            };
            let mut in_tab = Vec::new();
            let layout = layout.map(|saved| {
                let terminal = match saved.target {
                    OpenTarget::LocalShell => self.new_shell(&in_tab, window, cx),
                    OpenTarget::Unsaved(host) => {
                        TerminalPane::Session(self.new_session(*host, &in_tab, None, window, cx))
                    }
                    OpenTarget::Host(id) => {
                        let host = self.hosts.read(cx).find(id, cx).cloned();
                        let host = host.expect("the others are left out");
                        TerminalPane::Session(self.new_session(host, &in_tab, None, window, cx))
                    }
                };
                terminal
                    .terminal(cx)
                    .update(cx, |terminal, cx| show_history(saved.id, terminal, cx));
                opened.insert(terminal.id(), saved.id);
                in_tab.push(terminal.clone());
                if saved.goes_on {
                    going_on.extend(terminal.session().cloned());
                }
                terminal
            });
            let mut ids = in_tab.iter().map(TerminalPane::id);
            let active = ids.find(|id| opened[id] == saved.active);
            let tab = self.add_tab(layout, window, cx);
            tab.update(cx, |tab, cx| {
                tab.set_view(saved.view, cx);
                if let Some(workspace) = saved.saved_as {
                    tab.set_saved_as(workspace, cx);
                }
                if let Some(active) = active {
                    tab.activate(active, window, cx);
                }
            });
            if open.shown == Some(index) {
                shown = Some(tab.entity_id());
            }
        }
        self.show(shown, window, cx);
        for session in going_on {
            session.update(cx, |session, cx| session.go_on(window, cx));
        }
        opened
    }

    /// Begins the Session unless it goes on already. If two devices disagree on how
    /// to connect, the user has to decide first. `accepted` are the values that they
    /// have chosen, if they were asked already.
    fn begin(
        &mut self,
        beginning: Beginning,
        accepted: Option<&[EntryValue]>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host = match &beginning {
            Beginning::New(host, _) | Beginning::Run(host, _) => host.id,
            Beginning::Again(id) => match self.session(*id, cx).map(|pane| pane.read(cx)) {
                Some(pane) if pane.can_connect(cx) => pane.host().id,
                _ => return,
            },
        };
        if let Some(way) = self
            .hosts
            .read(cx)
            .disputed_way(Goal::Host(host), accepted, cx)
        {
            let words = WayWords {
                title: "Connect with the current values?",
                use_current: "Connect with current",
                use_others: "Use this and connect",
            };
            let sessions = cx.entity();
            let on_decided = {
                let sessions = sessions.clone();
                move |accepted: Rc<[_]>, window: &mut Window, cx: &mut App| {
                    let beginning = beginning.clone();
                    sessions.update(cx, |sessions, cx| {
                        sessions.begin(beginning, Some(&accepted), window, cx);
                    });
                }
            };
            let hosts = self.hosts.clone();
            return ask_about(way, words, hosts, on_decided, sessions, window, cx);
        }
        match beginning {
            Beginning::New(host, place) => self.connect_new(&host, place, None, window, cx),
            Beginning::Run(host, command) => {
                self.connect_new(&host, Place::HiddenTab, Some(command), window, cx);
            }
            Beginning::Again(id) => {
                // The user may have been asked about one that is not the active one.
                if let Some(tab) = self.tab_with(id, cx).cloned() {
                    tab.update(cx, |tab, cx| tab.activate(id, window, cx));
                }
                if let Some(pane) = self.session(id, cx).cloned() {
                    pane.update(cx, |pane, cx| pane.reconnect(window, cx));
                }
            }
        }
    }

    fn connect_new(
        &mut self,
        host: &Host,
        place: Place,
        command: Option<CommandToRun>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host = self.hosts.read(cx).current(host, cx).clone();
        let pane = self.new_session(host, &[], command, window, cx);
        pane.update(cx, |pane, cx| pane.connect(Start::ByHand, window, cx));
        self.add(TerminalPane::Session(pane), place, window, cx);
    }

    /// `others` are terminals that have no tab yet, but count for the title.
    fn new_shell(
        &self,
        others: &[TerminalPane],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> TerminalPane {
        let shells = self.terminals(cx).chain(others);
        let shells = shells.filter_map(TerminalPane::shell);
        let taken = shells.map(|shell| shell.read(cx).title()).collect();
        let title = free_title("Local shell", taken);
        let (program, hosts) = (self.local_shell.clone(), self.hosts.clone());
        TerminalPane::LocalShell(cx.new(|cx| ShellPane::new(title, program, hosts, window, cx)))
    }

    /// The same for a Session with this Host, which is not connected yet.
    fn new_session(
        &self,
        host: Host,
        others: &[TerminalPane],
        command: Option<CommandToRun>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SessionPane> {
        let panes = self.terminals(cx).chain(others);
        let panes = panes.filter_map(TerminalPane::session);
        let panes = panes.map(|pane| pane.read(cx));
        let taken = panes.filter(|pane| pane.host().id == host.id);
        let title = free_title(&host.name, taken.map(SessionPane::title).collect());
        let (hosts, timings) = (self.hosts.clone(), self.timings);
        let pane = cx.new(|cx| SessionPane::new(host, title, hosts, timings, command, window, cx));
        let pane_id = pane.entity_id();
        cx.subscribe_in(
            &pane,
            window,
            move |sessions, _, _: &ReconnectRequested, window, cx| {
                sessions.begin(Beginning::Again(pane_id), None, window, cx);
            },
        )
        .detach();
        pane
    }

    fn add_tab(
        &mut self,
        layout: Layout<TerminalPane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<WorkspaceTab> {
        let workspaces = self.workspaces.clone();
        let tab = cx.new(|cx| WorkspaceTab::new(layout, workspaces, window, cx));
        cx.subscribe_in(&tab, window, Self::join_tabs).detach();
        self.tabs.push(tab.clone());
        // It has not been shown yet.
        self.history.insert(0, tab.entity_id());
        tab
    }

    /// Gives a place to a terminal that has no tab yet, and shows it unless the place is
    /// hidden.
    fn add(
        &mut self,
        terminal: TerminalPane,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = terminal.id();
        let beside = match place {
            Place::NewTab | Place::HiddenTab => None,
            Place::Beside(beside, side) => self
                .tab_with(beside, cx)
                .cloned()
                .map(|tab| (tab, beside, side)),
        };
        match beside {
            Some((tab, beside, side)) => tab.update(cx, |tab, cx| {
                tab.insert(Layout::Terminal(terminal), beside, side, window, cx);
            }),
            None => {
                self.add_tab(Layout::Terminal(terminal), window, cx);
            }
        }
        match place {
            Place::HiddenTab => cx.notify(),
            Place::NewTab | Place::Beside(..) => self.show_terminal(id, window, cx),
        }
    }

    /// Moves all terminals of the dropped tab into the one it was dropped on.
    fn join_tabs(
        &mut self,
        onto: &Entity<WorkspaceTab>,
        dropped: &TabDropped,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let TabDropped { tab, beside, side } = dropped;
        let Some(index) = self.tabs.iter().position(|other| other == tab) else {
            return;
        };
        // It may be gone since the user let go.
        if onto.read(cx).terminal(*beside).is_none() {
            return;
        }
        self.tabs.remove(index);
        self.history.retain(|other| *other != tab.entity_id());
        let layout = tab.read(cx).layout().clone();
        let active = tab.read(cx).active().id();
        onto.update(cx, |onto, cx| {
            onto.insert(layout, *beside, *side, window, cx);
        });
        self.show_terminal(active, window, cx);
    }

    /// Gives a terminal a tab of its own, unless it has one.
    pub fn move_to_new_tab(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(terminal) = self.take_out(id, window, cx) {
            self.add(terminal, Place::NewTab, window, cx);
        }
    }

    /// Ends what runs in a terminal without asking and removes it. With the last one,
    /// the tab goes.
    pub fn close_terminal(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        match self.take_out(id, window, cx) {
            Some(terminal) => terminal.cancel(cx),
            None => {
                if let Some(tab) = self.tab_with(id, cx).map(Entity::entity_id) {
                    self.close(tab, window, cx);
                }
            }
        }
    }

    /// Removes a terminal from its tab, unless it is the only one there.
    fn take_out(
        &mut self,
        id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<TerminalPane> {
        let tab = self.tab_with(id, cx)?.clone();
        let terminal = tab.update(cx, |tab, cx| tab.remove(id, window, cx))?;
        terminal.set_shown(false, window, cx);
        if self.active == Some(tab.entity_id()) {
            // The keyboard was in the terminal that is gone.
            tab.update(cx, |tab, cx| tab.focus(window, cx));
            // Its question may have had the dialog.
            self.review_questions(window, cx);
        }
        Some(terminal)
    }

    /// Shows a tab, or the Vault for `None`. A tab that is gone changes nothing.
    pub fn show(&mut self, tab: Option<EntityId>, window: &mut Window, cx: &mut Context<Self>) {
        if tab.is_some_and(|id| self.tab(id).is_none()) {
            return;
        }
        if let Some(former) = self.active() {
            former.update(cx, |former, cx| former.set_shown(false, window, cx));
        }
        self.active = tab;
        if let Some(id) = tab {
            self.history.retain(|other| *other != id);
            self.history.push(id);
        }
        if let Some(shown) = self.active() {
            shown.update(cx, |shown, cx| shown.set_shown(true, window, cx));
        }
        cx.notify();
    }

    /// Shows the tab with this terminal and gives it the keyboard. One that is gone
    /// changes nothing.
    pub fn show_terminal(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tab_with(id, cx).cloned() else {
            return;
        };
        tab.update(cx, |tab, cx| tab.activate(id, window, cx));
        self.show(Some(tab.entity_id()), window, cx);
    }

    /// Closes the tab as [`Self::close`] does, but asks before that if something goes on
    /// in several of its terminals.
    pub fn ask_to_close(&mut self, tab: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let live: Vec<_> = self.tab(tab).into_iter().collect();
        let live = live.iter().flat_map(|tab| tab.read(cx).terminals());
        let live: Vec<_> = live.filter(|terminal| terminal.is_live(cx)).collect();
        let shells = live.iter().filter(|it| it.shell().is_some()).count();
        let running = [
            Ending::sessions(live.len() - shells),
            Ending::local_shells(shells),
        ];
        let names: Vec<_> = live.iter().map(|terminal| terminal.title(cx)).collect();
        let question = question::to_end(&running).filter(|_| names.len() > 1);
        let Some((title, answer)) = question else {
            return self.close(tab, window, cx);
        };
        let question = Question {
            title: title.into(),
            description: format!("This ends {}.", names.join(", ")).into(),
            details: None,
            yes: move || question::answer(answer),
        };
        let sessions = cx.entity();
        let on_yes = {
            let sessions = sessions.clone();
            move |window: &mut Window, cx: &mut App| {
                sessions.update(cx, |sessions, cx| sessions.close(tab, window, cx));
            }
        };
        question::ask(question, on_yes, sessions, window, cx);
    }

    /// Ends what runs in a tab without asking and removes it. If that was shown, its
    /// right neighbour is next, or else the left one, or else the Vault.
    pub fn close(&mut self, tab: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|other| other.entity_id() == tab) else {
            return;
        };
        let next = if self.active == Some(tab) {
            let right = self.tabs.get(index + 1);
            let neighbour = right.or_else(|| self.tabs.get(index.checked_sub(1)?));
            neighbour.map(Entity::entity_id)
        } else {
            self.active
        };
        self.show(next, window, cx);
        self.history.retain(|other| *other != tab);
        let tab = self.tabs.remove(index);
        tab.update(cx, |tab, cx| tab.cancel(cx));
    }

    /// Ends all Sessions without asking and removes their tabs.
    pub(crate) fn close_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show(None, window, cx);
        self.history.clear();
        for tab in self.tabs.drain(..) {
            tab.update(cx, |tab, cx| tab.cancel(cx));
        }
    }

    /// Takes the shown tab from the screen until [`Self::unlock`]. All Sessions go
    /// on.
    pub(crate) fn hide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(shown) = self.active() {
            shown.update(cx, |shown, cx| shown.set_shown(false, window, cx));
        }
    }

    /// Leaves only connected Sessions and Local Shells, and no terminal that takes input. The tabs
    /// stay, and so does which one is shown.
    pub(crate) fn lock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.undecided.clear();
        for tab in &self.tabs {
            tab.update(cx, |tab, cx| tab.lock(window, cx));
        }
    }

    /// Undoes [`Self::lock`] or [`Self::hide`] and gives the shown terminal the keyboard.
    pub(crate) fn unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for tab in &self.tabs {
            tab.update(cx, |tab, cx| tab.unlock(window, cx));
        }
        if let Some(shown) = self.active() {
            shown.update(cx, |shown, cx| shown.set_shown(true, window, cx));
        }
    }

    /// Lets the questions of the shown tab go ahead that have waited for a dialog.
    /// Whoever closes one calls this.
    pub(crate) fn review_questions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(shown) = self.active() {
            shown.update(cx, |shown, cx| shown.review(window, cx));
        }
        self.ask_undecided(window, cx);
    }

    /// Moves a tab. Both positions count the Vault as the first tab, which
    /// neither moves nor makes room.
    pub fn reorder(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from == 0 || from > self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(from - 1);
        self.tabs
            .insert(to.saturating_sub(1).min(self.tabs.len()), tab);
        cx.notify();
    }

    pub fn active(&self) -> Option<&Entity<WorkspaceTab>> {
        self.active.and_then(|id| self.tab(id))
    }

    pub fn tabs(&self) -> &[Entity<WorkspaceTab>] {
        &self.tabs
    }

    /// The terminal that has the keyboard, unless the Vault is shown.
    pub fn active_terminal<'a>(&'a self, cx: &'a App) -> Option<&'a TerminalPane> {
        self.active().map(|tab| tab.read(cx).active())
    }

    /// All terminals in the order of their tabs.
    pub fn terminals<'a>(&'a self, cx: &'a App) -> impl Iterator<Item = &'a TerminalPane> {
        self.tabs.iter().flat_map(|tab| tab.read(cx).terminals())
    }

    pub(crate) fn sessions<'a>(
        &'a self,
        cx: &'a App,
    ) -> impl Iterator<Item = &'a Entity<SessionPane>> {
        self.terminals(cx).filter_map(TerminalPane::session)
    }

    /// The Local Shells in the order of their tabs, also those that have ended.
    pub fn shells(&self, cx: &App) -> Vec<Entity<ShellPane>> {
        let shells = self.terminals(cx).filter_map(TerminalPane::shell);
        shells.cloned().collect()
    }

    /// The Sessions that are connected.
    pub fn live<'a>(&'a self, cx: &'a App) -> impl Iterator<Item = &'a Entity<SessionPane>> {
        self.sessions(cx)
            .filter(|pane| pane.read(cx).state() == SessionState::Connected)
    }

    /// Whether any Session with the Host goes on.
    pub(crate) fn has_session(&self, host: HostId, cx: &App) -> bool {
        let mut panes = self.sessions(cx).map(|pane| pane.read(cx));
        panes.any(|pane| pane.host().id == host && !pane.has_ended())
    }

    /// The connected Session with the Host. Among several, the one last shown counts.
    pub fn live_session(&self, host: HostId, cx: &App) -> Option<Entity<SessionPane>> {
        let mut recent = self.recent(host, cx).into_iter();
        recent.find(|pane| pane.read(cx).state() == SessionState::Connected)
    }

    /// The Sessions with the Host, beginning with the one last shown.
    fn recent(&self, host: HostId, cx: &App) -> Vec<Entity<SessionPane>> {
        let tabs = self.history.iter().rev().filter_map(|id| self.tab(*id));
        let panes = tabs.flat_map(|tab| tab.read(cx).terminals());
        let panes = panes.filter_map(TerminalPane::session);
        let panes = panes.filter(|pane| pane.read(cx).host().id == host);
        panes.cloned().collect()
    }

    fn session<'a>(&'a self, id: EntityId, cx: &'a App) -> Option<&'a Entity<SessionPane>> {
        self.sessions(cx).find(|pane| pane.entity_id() == id)
    }

    /// Why this terminal takes no Snippet now.
    pub(crate) fn snippet_obstacle(
        &self,
        terminal: &TerminalPane,
        cx: &App,
    ) -> Option<SnippetObstacle> {
        if !terminal.terminal(cx).read(cx).is_input_enabled() {
            return Some(SnippetObstacle::NotRunning);
        }
        let tab = self.tab_with(terminal.id(), cx)?;
        tab.read(cx)
            .holds_back()
            .then_some(SnippetObstacle::OpenQuestion)
    }

    fn tab_with(&self, terminal: EntityId, cx: &App) -> Option<&Entity<WorkspaceTab>> {
        let mut tabs = self.tabs.iter();
        tabs.find(|tab| tab.read(cx).terminal(terminal).is_some())
    }

    fn tab(&self, id: EntityId) -> Option<&Entity<WorkspaceTab>> {
        self.tabs.iter().find(|tab| tab.entity_id() == id)
    }
}

/// This name, with the smallest number that is not taken.
fn free_title(name: &str, taken: Vec<SharedString>) -> SharedString {
    let mut title = SharedString::from(name.to_owned());
    let mut number = 1;
    while taken.contains(&title) {
        number += 1;
        title = format!("{name} {number}").into();
    }
    title
}
