use std::rc::Rc;

use cryterm_ssh::SessionTimings;
use cryterm_vault::{Conflict, EntryValue, Host, HostId};
use gpui_kit::{
    App, AppContext, Context, Entity, EntityId, SharedString, Window, component::button::Button,
};

use crate::{
    Hosts, SessionState, SessionTab,
    disputed_way::DisputedWay,
    hosts::NoAccess,
    question::{Alternative, ask_with_alternative},
    session_tab::ReconnectRequested,
};

/// The Session that the user wants to begin.
#[derive(Clone)]
enum Beginning {
    InNewTab(Box<Host>),
    InTab(EntityId),
}

/// Owns the tabs of all Sessions, their order and which of them is shown.
pub struct Sessions {
    hosts: Entity<Hosts>,
    /// Of all new Sessions.
    timings: SessionTimings,
    tabs: Vec<Entity<SessionTab>>,
    /// The tab that is shown, or `None` for the Vault.
    active: Option<EntityId>,
    /// Every tab, in the order in which they were last shown.
    history: Vec<EntityId>,
}

impl Sessions {
    /// Takes the logins from the Hosts and notes every new connection there.
    pub fn new(hosts: Entity<Hosts>) -> Self {
        Self {
            hosts,
            timings: SessionTimings::default(),
            tabs: Vec::new(),
            active: None,
            history: Vec::new(),
        }
    }

    /// For tests, which need shorter ones.
    pub fn set_timings(&mut self, timings: SessionTimings) {
        self.timings = timings;
    }

    /// Why a Session with the Host cannot be started, unless there is one already.
    pub(crate) fn obstacle(&self, host: &Host, cx: &App) -> Option<NoAccess> {
        if self.has_session(host.id, cx) {
            return None;
        }
        self.hosts.read(cx).access(host, cx).err()
    }

    /// Shows the tab of the Host. If its Session has ended, it connects again.
    /// Among several, the one last shown counts, preferably with a Session that
    /// goes on. Without any, starts a Session in a new tab.
    pub fn connect(&mut self, host: &Host, window: &mut Window, cx: &mut Context<Self>) {
        let going_on = self
            .recent(host.id, cx)
            .find(|tab| !tab.read(cx).has_ended());
        let open = going_on
            .or_else(|| self.recent(host.id, cx).next())
            .cloned();
        let Some(tab) = open else {
            return self.open_another(host, window, cx);
        };
        let id = tab.entity_id();
        self.show(Some(id), window, cx);
        self.begin(Beginning::InTab(id), None, window, cx);
    }

    /// Starts a Session in a new tab, even if the Host has one already.
    pub fn open_another(&mut self, host: &Host, window: &mut Window, cx: &mut Context<Self>) {
        self.begin(
            Beginning::InNewTab(Box::new(host.clone())),
            None,
            window,
            cx,
        );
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
            Beginning::InNewTab(host) => host.id,
            Beginning::InTab(id) => match self.tab(*id).map(|tab| tab.read(cx)) {
                Some(tab) if tab.has_ended() => tab.host().id,
                _ => return,
            },
        };
        if let Some(way) = self.hosts.read(cx).disputed_way(host, accepted, cx) {
            return self.ask_about(way, beginning, window, cx);
        }
        match beginning {
            Beginning::InNewTab(host) => self.open_tab(&host, window, cx),
            Beginning::InTab(id) => {
                if let Some(tab) = self.tab(id) {
                    tab.update(cx, |tab, cx| tab.reconnect(window, cx));
                }
            }
        }
    }

    fn ask_about(
        &self,
        way: DisputedWay,
        beginning: Beginning,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sessions = cx.entity();
        let current: Rc<[_]> = way.current.clone().into();
        let alternative = way.others.clone().map(|others| {
            let (sessions, beginning) = (sessions.clone(), beginning.clone());
            let current = current.clone();
            Alternative {
                button: || Button::new("use-others").label("Use this and connect"),
                on_click: Rc::new(move |window, cx| {
                    let (others, beginning) = (others.clone(), beginning.clone());
                    sessions.update(cx, |sessions, cx| {
                        sessions.use_others(others, &current, beginning, window, cx);
                    });
                }),
            }
        });
        let question = way.question();
        let on_yes = {
            let sessions = sessions.clone();
            move |window: &mut Window, cx: &mut App| {
                let beginning = beginning.clone();
                sessions.update(cx, |sessions, cx| {
                    sessions.begin(beginning, Some(&current), window, cx);
                });
            }
        };
        ask_with_alternative(question, alternative, on_yes, sessions, window, cx);
    }

    /// Begins once the values are in the Vault. If they cannot be written, the window
    /// tells. `current` are all values that the user has read as those that apply.
    fn use_others(
        &self,
        others: Vec<Conflict>,
        current: &[EntryValue],
        beginning: Beginning,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let hosts = self.hosts.clone();
        let values = others.iter().map(|conflict| &conflict.other);
        let decided = current.iter();
        let decided = decided.filter(|it| values.clone().all(|other| !other.is_same_detail(it)));
        let values: Vec<_> = values.clone().chain(decided).cloned().collect();
        let written = hosts.update(cx, |hosts, cx| hosts.use_others(others, cx));
        cx.spawn_in(window, async move |sessions, cx| {
            if written.await.is_err() {
                return;
            }
            // Fails when the window is gone.
            let _ = sessions.update_in(cx, |sessions, window, cx| {
                // The Vault may have locked since.
                if hosts.read(cx).is_open(cx) {
                    sessions.begin(beginning, Some(&values), window, cx);
                }
            });
        })
        .detach();
    }

    fn open_tab(&mut self, host: &Host, window: &mut Window, cx: &mut Context<Self>) {
        let hosts = self.hosts.clone();
        let host = hosts.read(cx).current(host, cx).clone();
        let title = self.free_title(&host, cx);
        let timings = self.timings;
        let tab = cx.new(|cx| SessionTab::new(host, title, hosts, timings, window, cx));
        let id = tab.entity_id();
        cx.subscribe_in(
            &tab,
            window,
            move |sessions, _, _: &ReconnectRequested, window, cx| {
                sessions.begin(Beginning::InTab(id), None, window, cx);
            },
        )
        .detach();
        self.tabs.push(tab);
        self.show(Some(id), window, cx);
    }

    /// The name of the Host, with the smallest number that none of its tabs has.
    fn free_title(&self, host: &Host, cx: &App) -> SharedString {
        let tabs = self.tabs.iter().map(|tab| tab.read(cx));
        let taken = tabs.filter(|tab| tab.host().id == host.id);
        let taken: Vec<_> = taken.map(SessionTab::title).collect();
        let mut title = SharedString::from(&host.name);
        let mut number = 1;
        while taken.contains(&title) {
            number += 1;
            title = format!("{} {number}", host.name).into();
        }
        title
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

    /// Ends a Session without asking and removes its tab. If that was shown, its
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

    /// Leaves only connected Sessions, and no terminal that takes input. The tabs
    /// stay, and so does which one is shown.
    pub(crate) fn lock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for tab in &self.tabs {
            tab.update(cx, |tab, cx| tab.lock(window, cx));
        }
    }

    /// Undoes [`Self::lock`] or [`Self::hide`] and gives the shown terminal the keyboard.
    pub(crate) fn unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for tab in &self.tabs {
            tab.update(cx, |tab, cx| tab.unlock(cx));
        }
        if let Some(shown) = self.active() {
            shown.update(cx, |shown, cx| shown.set_shown(true, window, cx));
        }
    }

    /// Lets the question of the shown tab go ahead that has waited for a dialog. Whoever closes one calls this.
    pub(crate) fn review_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(shown) = self.active() {
            shown.update(cx, |shown, cx| shown.review_question(window, cx));
        }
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

    pub fn active(&self) -> Option<&Entity<SessionTab>> {
        self.active.and_then(|id| self.tab(id))
    }

    pub fn tabs(&self) -> &[Entity<SessionTab>] {
        &self.tabs
    }

    /// The tabs whose Session is connected.
    pub fn live(&self, cx: &App) -> impl Iterator<Item = &Entity<SessionTab>> {
        self.tabs
            .iter()
            .filter(|tab| tab.read(cx).state() == SessionState::Connected)
    }

    /// Whether any Session with the Host goes on.
    pub(crate) fn has_session(&self, host: HostId, cx: &App) -> bool {
        let mut tabs = self.tabs.iter().map(|tab| tab.read(cx));
        tabs.any(|tab| tab.host().id == host && !tab.has_ended())
    }

    /// The tab with a connected Session to the Host. Among several, the one last
    /// shown counts.
    pub fn live_session(&self, host: HostId, cx: &App) -> Option<&Entity<SessionTab>> {
        self.recent(host, cx)
            .find(|tab| tab.read(cx).state() == SessionState::Connected)
    }

    /// The tabs of the Host, beginning with the one last shown.
    fn recent(&self, host: HostId, cx: &App) -> impl Iterator<Item = &Entity<SessionTab>> {
        let tabs = self.history.iter().rev().filter_map(|id| self.tab(*id));
        tabs.filter(move |tab| tab.read(cx).host().id == host)
    }

    fn tab(&self, id: EntityId) -> Option<&Entity<SessionTab>> {
        self.tabs.iter().find(|tab| tab.entity_id() == id)
    }
}
