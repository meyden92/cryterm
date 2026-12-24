use std::{collections::HashMap, rc::Rc, time::SystemTime};

use cryterm_ssh::{
    Activity, EndReason, ForwardEnd, ForwardEvent, ForwardEvents, ForwardHandle, ForwardOptions,
    Hop, SessionTimings, Stop, open_forward,
};
use cryterm_sync::Backoff;
use cryterm_vault::{
    Contents, Endpoint, EntryValue, ForwardRule, Host, PortForward, PortForwardId, Vault,
    VaultError,
};
use gpui_kit::{App, AppContext, Context, Entity, Subscription, Task, WeakEntity, Window};

use crate::{
    Hosts, Sessions, Start, VaultState,
    disputed_way::{Goal, WayWords, ask_about},
    forwarding_area::ForwardingArea,
    history_section::endpoint_text,
    login_way::{HostQuestion, LoginWay, NoStart},
    open_connections::{OpenConnection, remember},
    route::{ARROW, Obstacle},
    runtime::RUNTIME,
    started_forward::{ForwardState, Started, bind, may_come_back, meet, own_port, rule_to_open},
};

/// All Port Forwards in the open Vault, which leaves out those in the Trash, and what
/// those do that the user has started. The window tells if a change cannot be written.
pub struct PortForwards {
    hosts: Entity<Hosts>,
    sessions: Entity<Sessions>,
    vault: Entity<VaultState>,
    /// Of all new connections.
    timings: SessionTimings,
    started: HashMap<PortForwardId, Started>,
    /// Whether the user can see a question.
    may_ask: bool,
    area: Option<WeakEntity<ForwardingArea>>,
    _vault_changes: Subscription,
}

impl PortForwards {
    pub fn new(
        hosts: Entity<Hosts>,
        sessions: Entity<Sessions>,
        vault: Entity<VaultState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            _vault_changes: cx.observe_in(&vault, window, |forwards, _, window, cx| {
                forwards.stop_deleted(window, cx);
                cx.notify();
            }),
            hosts,
            sessions,
            vault,
            timings: SessionTimings::default(),
            started: HashMap::new(),
            may_ask: true,
            area: None,
        }
    }

    /// For tests, which need shorter ones.
    pub fn set_timings(&mut self, timings: SessionTimings) {
        self.timings = timings;
    }

    pub(crate) fn set_area(&mut self, area: WeakEntity<ForwardingArea>) {
        self.area = Some(area);
    }

    /// For whoever does not know the Area.
    pub(crate) fn area(&self) -> Option<Entity<ForwardingArea>> {
        self.area.as_ref()?.upgrade()
    }

    pub fn list<'a>(&self, cx: &'a App) -> impl Iterator<Item = &'a PortForward> + use<'a> {
        let contents = self.vault.read(cx).contents().into_iter();
        let forwards = contents.flat_map(|contents| &contents.port_forwards);
        forwards.filter(|forward| forward.deleted_at.is_none())
    }

    pub fn get<'a>(&self, id: PortForwardId, cx: &'a App) -> Option<&'a PortForward> {
        self.list(cx).find(|forward| forward.id == id)
    }

    pub(crate) fn add(
        &self,
        forward: PortForward,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.change(|contents| contents.port_forwards.push(forward), cx)
    }

    /// See [`Hosts::update`](crate::Hosts::update).
    pub(crate) fn update(
        &self,
        shown: PortForward,
        update: impl FnOnce(&mut PortForward) + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let update = move |vault: &mut Vault| {
            let mut edited = shown.clone();
            update(&mut edited);
            let mut forwards = vault.contents().port_forwards.iter();
            let current = forwards.find(|forward| forward.id == shown.id);
            // A name that only follows the rule gives way to one that somebody chose.
            if follows_rule(&shown)
                && follows_rule(&edited)
                && current.is_some_and(|current| !follows_rule(current))
            {
                edited.name.clone_from(&shown.name);
            }
            vault.change(|contents| contents.apply_edit(&shown, edited))
        };
        self.vault.update(cx, |vault, cx| vault.edit(update, cx))
    }

    /// Moves it to the Trash.
    pub fn delete(
        &self,
        id: PortForwardId,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let delete = move |contents: &mut Contents| {
            let mut forwards = contents.port_forwards.iter_mut();
            if let Some(forward) = forwards.find(|forward| forward.id == id) {
                forward.deleted_at = Some(SystemTime::now());
            }
        };
        self.change(delete, cx)
    }

    fn change(
        &self,
        change: impl FnOnce(&mut Contents) + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.vault.update(cx, |vault, cx| vault.change(change, cx))
    }
}

impl PortForwards {
    pub fn state(&self, id: PortForwardId) -> &ForwardState {
        let started = self.started.get(&id);
        started.map_or(&ForwardState::Stopped, |started| &started.state)
    }

    /// What has gone through it since the user has started it. `None` unless it is active.
    pub fn activity(&self, id: PortForwardId) -> Option<Activity> {
        let started = self.started.get(&id)?;
        started.state.is_active().then(|| started.activity())
    }

    /// How many are running or about to do so again.
    pub fn active(&self) -> usize {
        let started = self.started.values();
        started.filter(|started| started.state.is_active()).count()
    }

    /// How many that were running have ended by themselves, without the user having started
    /// or dismissed them since.
    pub fn stopped(&self) -> usize {
        let is_noted = |state: &ForwardState| {
            matches!(
                state,
                ForwardState::Ended {
                    was_running: true,
                    ..
                }
            )
        };
        let started = self.started.values();
        started.filter(|started| is_noted(&started.state)).count()
    }

    pub fn needs_user(&self) -> bool {
        self.stopped() > 0
    }

    /// Whether one of them waits for an answer of the user.
    pub(crate) fn needs_answer(&self) -> bool {
        let mut started = self.started.values();
        started.any(|started| started.state == ForwardState::AwaitingAnswer)
    }

    /// Names its Host for the user, also if that is not there.
    pub(crate) fn host_name(&self, forward: &PortForward, cx: &App) -> String {
        let hosts = self.hosts.read(cx);
        hosts.jump_host_name(forward.host, cx).unwrap_or_default()
    }

    /// Why it cannot be started.
    pub(crate) fn obstacle(&self, id: PortForwardId, cx: &App) -> Option<Obstacle> {
        let host = self.get(id, cx)?.host;
        self.hosts.read(cx).obstacle_to(host, cx)
    }

    /// Whether it goes on with another Host or rule than what is in the Vault by now.
    pub(crate) fn is_outdated(&self, id: PortForwardId, cx: &App) -> bool {
        let started = self.started.get(&id);
        let started = started.filter(|started| started.state.goes_on());
        started.zip(self.get(id, cx)).is_some_and(|(started, now)| {
            (started.forward.host, &started.forward.rule) != (now.host, &now.rule)
        })
    }

    /// The Host whose confirmed keys are the reason why it has ended.
    pub(crate) fn distrusted_host(&self, id: PortForwardId) -> Option<&Host> {
        let started = self.started.get(&id)?;
        let has_ended = matches!(started.state, ForwardState::Ended { .. });
        started.distrusted.as_ref().filter(|_| has_ended)
    }

    /// Starts it, or stops it if it goes on.
    pub(crate) fn toggle(
        &mut self,
        id: PortForwardId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.state(id).goes_on() {
            true => self.stop(id, window, cx),
            false => self.start(id, window, cx),
        }
    }

    /// Starts it unless it goes on already or there is an [`Obstacle`]. If two devices
    /// disagree on how it connects, the user has to decide first.
    pub fn start(&mut self, id: PortForwardId, window: &mut Window, cx: &mut Context<Self>) {
        self.begin(id, None, window, cx);
    }

    /// `accepted` are the values that the user has chosen, if they were asked already.
    fn begin(
        &mut self,
        id: PortForwardId,
        accepted: Option<&[EntryValue]>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state(id).goes_on() || self.obstacle(id, cx).is_some() {
            return;
        }
        let Some(forward) = self.get(id, cx).cloned() else {
            return;
        };
        let hosts = self.hosts.read(cx);
        if let Some(way) = hosts.disputed_way(Goal::PortForward(id), accepted, cx) {
            let words = WayWords {
                title: "Start with the current values?",
                use_current: "Start with current",
                use_others: "Use this and start",
            };
            let forwards = cx.weak_entity();
            let on_decided = move |accepted: Option<Rc<[_]>>, window: &mut Window, cx: &mut App| {
                let Some(accepted) = &accepted else {
                    return;
                };
                // Fails when the window is gone.
                let _ = forwards.update(cx, |forwards, cx| {
                    forwards.begin(id, Some(accepted), window, cx);
                });
            };
            let (hosts, sessions) = (self.hosts.clone(), self.sessions.clone());
            ask_about(way, words, hosts, on_decided, sessions, window, cx);
            return;
        }
        let former = self.started.remove(&id).and_then(|started| started.former);
        let mut started = self.connection(forward, Start::ByHand, former, window, cx);
        started.state = ForwardState::Connecting;
        self.started.insert(id, started);
        cx.notify();
    }

    /// Begins a connection, whose events go to the [`Started`] with this ID.
    fn connection(
        &self,
        forward: PortForward,
        start: Start,
        former: Option<Rc<ForwardHandle>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Started {
        let id = forward.id;
        let host = self.hosts.read(cx).get(forward.host, cx).cloned();
        let host = host.expect("there is no obstacle");
        let purpose = format!("It is for the port forward {}.", forward.name);
        let way = cx.new(|cx| LoginWay::new(self.hosts.clone(), Some(purpose.into()), cx));
        let hops = way.update(cx, |way, cx| {
            way.set_may_ask(self.may_ask && start == Start::ByHand, window, cx);
            way.begin(host, start, cx)
        });
        let answers = cx.observe(&way, move |forwards, way, cx| {
            if let Some(started) = forwards.started.get_mut(&id)
                && started.state == ForwardState::AwaitingAnswer
                && !way.read(cx).is_waiting()
            {
                started.state = ForwardState::Connecting;
                cx.notify();
            }
        });
        let ends = cx.subscribe_in(
            &way,
            window,
            move |forwards, _, reason: &NoStart, window, cx| {
                forwards.end_before_login(id, *reason, window, cx);
            },
        );
        let closing = former.as_ref().map(|former| former.ended());
        let work = cx.spawn_in(window, async move |forwards, cx| {
            if let Some(closing) = closing {
                closing.await;
            }
            let hops = hops.await;
            // It all fails when the window is gone.
            let events = forwards.update_in(cx, |forwards, window, cx| match hops {
                Ok(hops) => forwards.open(id, hops, cx),
                Err(reason) => {
                    forwards.end_before_login(id, reason, window, cx);
                    None
                }
            });
            let Ok(Some(mut events)) = events else {
                return;
            };
            while let Some(event) = events.next().await {
                let handled = forwards.update_in(cx, |forwards, window, cx| {
                    forwards.handle_event(id, event, window, cx);
                });
                if handled.is_err() {
                    return;
                }
            }
        });
        Started {
            forward,
            state: ForwardState::Stopped,
            way,
            handle: None,
            former,
            work,
            backoff: Backoff::new(),
            rests: false,
            distrusted: None,
            before: Activity::default(),
            _subscriptions: [answers, ends],
        }
    }

    fn open(
        &mut self,
        id: PortForwardId,
        mut hops: Vec<Hop>,
        cx: &mut Context<Self>,
    ) -> Option<ForwardEvents> {
        let started = self.started.get_mut(&id)?;
        let options = ForwardOptions {
            target: hops.pop()?,
            jump_hosts: hops,
            rule: rule_to_open(&started.forward.rule),
            timings: self.timings,
        };
        let (handle, events) = open_forward(options, RUNTIME.handle());
        let handle = Rc::new(handle);
        remember(OpenConnection::PortForward(Rc::clone(&handle)), cx);
        started.handle = Some(handle);
        Some(events)
    }

    fn handle_event(
        &mut self,
        id: PortForwardId,
        event: ForwardEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let started = self.started.get(&id);
        if started.is_none_or(|started| started.handle.is_none()) {
            // The event before has closed the connection, and this one follows from that.
            return;
        }
        match event {
            ForwardEvent::HostKey { stop, prompt } => {
                self.ask(id, stop, HostQuestion::HostKey(prompt), window, cx);
            }
            ForwardEvent::LoginQuestion { stop, prompt } => {
                self.ask(id, stop, HostQuestion::Login(prompt), window, cx);
            }
            ForwardEvent::Running => {
                let Some(started) = self.started.get_mut(&id) else {
                    return;
                };
                started.way.update(cx, LoginWay::connected);
                let since = cx.background_executor().now();
                started.state = ForwardState::Running { since };
            }
            ForwardEvent::Ended(end) => self.handle_end(id, end, window, cx),
        }
        cx.notify();
    }

    fn ask(
        &mut self,
        id: PortForwardId,
        stop: Stop,
        question: HostQuestion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(started) = self.started.get_mut(&id) else {
            return;
        };
        if let ForwardState::Reconnecting { .. } = started.state {
            // Nobody has asked for a dialog.
            let question = started.way.read(cx).describe(stop, &question);
            let reason = format!("{question} Start the port forward again to answer.");
            return self.end(id, reason, true, window, cx);
        }
        started.state = ForwardState::AwaitingAnswer;
        started
            .way
            .update(cx, |way, cx| way.ask(stop, question, window, cx));
    }

    fn end_before_login(
        &mut self,
        id: PortForwardId,
        reason: NoStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(started) = self.started.get_mut(&id) else {
            return;
        };
        let way = started.way.read(cx);
        let text = way.explain_no_start(reason, false);
        if let NoStart::HostKeyChanged | NoStart::UnreadableHostKey = reason {
            started.distrusted = way.host_in_question().cloned();
        }
        let was_running = matches!(started.state, ForwardState::Reconnecting { .. });
        self.end(id, text, was_running, window, cx);
    }

    fn handle_end(
        &mut self,
        id: PortForwardId,
        end: ForwardEnd,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let ForwardEnd::Connection { stop, reason } = end
            && let Some(started) = self.started.get_mut(&id)
        {
            started.way.update(cx, |way, cx| {
                way.ended(stop, reason, window, cx);
            });
        }
        let Some(started) = self.started.get(&id) else {
            return;
        };
        let bind = bind(&started.forward.rule);
        let reason = match end {
            // The user has cancelled the login.
            ForwardEnd::Stopped
            | ForwardEnd::Connection {
                reason: EndReason::ClosedByUser,
                ..
            } => return self.stop(id, window, cx),
            ForwardEnd::Connection { reason, .. } => started.way.read(cx).explain(reason, false),
            ForwardEnd::PortInUse => {
                let user = match self.other_with_port(id, bind, cx) {
                    Some(name) => format!("the port forward {name}"),
                    None => "another program".to_owned(),
                };
                format!(
                    "Port {} on this device is already in use by {user}.",
                    bind.port
                )
            }
            ForwardEnd::PortNotAllowed => format!(
                "The system does not allow CryTerm to open port {}. Ports below 1024 often need \
                 administrator rights.",
                bind.port
            ),
            ForwardEnd::AddressNotAvailable => {
                format!("This device has no address {}.", bind.address)
            }
            ForwardEnd::RefusedByHost => format!(
                "The host did not open port {}. It may be in use there, or the host does not \
                 allow it.",
                bind.port
            ),
        };
        let was_running = started.state.is_active();
        let now = self.get(id, cx).unwrap_or(&started.forward);
        let comes_back = was_running && now.reconnects && may_come_back(end);
        let started = self.started.get_mut(&id).expect("it was there");
        if let ForwardState::Running { since } = started.state {
            let time = cx.background_executor().now().duration_since(since);
            started.backoff.connected_for(time);
        }
        if !comes_back {
            if let ForwardEnd::Connection {
                reason: EndReason::HostKeyChanged,
                ..
            } = end
            {
                started.distrusted = started.way.read(cx).host_in_question().cloned();
            }
            return self.end(id, reason, was_running, window, cx);
        }
        let wait = started.backoff.next_wait();
        self.close(id, ForwardState::Reconnecting { reason }, window, cx);
        let started = self.started.get_mut(&id).expect("it was there");
        started.work = cx.spawn_in(window, async move |forwards, cx| {
            cx.background_executor().timer(wait).await;
            // Fails when the window is gone.
            let _ = forwards.update_in(cx, |forwards, window, cx| {
                forwards.reconnect(id, window, cx);
            });
        });
    }

    /// The name of another one that has the port on this device by now.
    fn other_with_port(&self, id: PortForwardId, bind: &Endpoint, cx: &App) -> Option<String> {
        let mut others = self.started.values().filter(|other| {
            other.forward.id != id
                && other.handle.is_some()
                && own_port(&other.forward.rule).is_some_and(|other| meet(other, bind))
        });
        let other = &others.next()?.forward;
        Some(self.get(other.id, cx).unwrap_or(other).name.clone())
    }

    /// Connects again as the Vault says by now.
    fn reconnect(&mut self, id: PortForwardId, window: &mut Window, cx: &mut Context<Self>) {
        let is_locked = !self.hosts.read(cx).is_open(cx);
        let Some(started) = self.started.get_mut(&id) else {
            return;
        };
        started.rests = is_locked;
        let ForwardState::Reconnecting { reason } = &started.state else {
            return;
        };
        let reason = reason.clone();
        if is_locked {
            return;
        }
        // Otherwise it was deleted and has stopped.
        let Some(forward) = self.get(id, cx).cloned() else {
            return;
        };
        if !forward.reconnects {
            return self.end(id, reason, true, window, cx);
        }
        if let Some(obstacle) = self.obstacle(id, cx) {
            return self.end(id, obstacle.to_string(), true, window, cx);
        }
        let hosts = self.hosts.read(cx);
        if hosts
            .disputed_way(Goal::PortForward(id), None, cx)
            .is_some()
        {
            let reason = "Two devices disagree on how it connects. Start the port forward again to \
                          decide.";
            return self.end(id, reason.to_owned(), true, window, cx);
        }
        let former = self.started.remove(&id).expect("it was there");
        let connection = self.connection(forward, Start::Automatic, former.former, window, cx);
        let started = Started {
            state: former.state,
            backoff: former.backoff,
            before: former.before,
            ..connection
        };
        self.started.insert(id, started);
        cx.notify();
    }

    /// Ends it with a reason that the user reads.
    fn end(
        &mut self,
        id: PortForwardId,
        reason: String,
        was_running: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close(
            id,
            ForwardState::Ended {
                reason,
                was_running,
            },
            window,
            cx,
        );
    }

    pub fn stop(&mut self, id: PortForwardId, window: &mut Window, cx: &mut Context<Self>) {
        self.close(id, ForwardState::Stopped, window, cx);
    }

    fn close(
        &mut self,
        id: PortForwardId,
        state: ForwardState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(started) = self.started.get_mut(&id) {
            started.close();
            started.state = state;
            // Only after the connection is told to end, so that this is its reason.
            started.way.update(cx, |way, cx| way.refuse(window, cx));
            cx.notify();
        }
    }

    /// The user has read why it ended.
    pub(crate) fn dismiss(&mut self, id: PortForwardId, cx: &mut Context<Self>) {
        if let Some(started) = self.started.get_mut(&id)
            && let ForwardState::Ended { .. } = started.state
        {
            started.state = ForwardState::Stopped;
            cx.notify();
        }
    }

    pub(crate) fn stop_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for id in self.ids_where(|_| true) {
            self.stop(id, window, cx);
        }
    }

    /// Another device may have deleted some of them, or a Backup does not have them.
    fn stop_deleted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.hosts.read(cx).is_open(cx) {
            for id in self.ids_where(|state| *state != ForwardState::Stopped) {
                if self.get(id, cx).is_none() {
                    self.stop(id, window, cx);
                }
            }
        }
    }

    /// After a Backup, a port may only lead where the Vault says.
    pub(crate) fn stop_outdated(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for id in self.ids_where(ForwardState::goes_on) {
            if self.is_outdated(id, cx) {
                self.stop(id, window, cx);
            }
        }
    }

    fn ids_where(&self, is_meant: impl Fn(&ForwardState) -> bool) -> Vec<PortForwardId> {
        let started = self.started.iter();
        let started = started.filter(|(_, started)| is_meant(&started.state));
        started.map(|(id, _)| *id).collect()
    }

    /// Asks nothing until [`Self::unlock`].
    pub(crate) fn hide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_may_ask(false, window, cx);
    }

    /// Leaves only those that are running. The others stop, or wait until
    /// [`Self::unlock`] if they were running before.
    pub(crate) fn lock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for id in self.ids_where(ForwardState::goes_on) {
            match self.state(id).clone() {
                ForwardState::Connecting | ForwardState::AwaitingAnswer => {
                    self.stop(id, window, cx);
                }
                state @ ForwardState::Reconnecting { .. } => {
                    self.close(id, state, window, cx);
                    if let Some(started) = self.started.get_mut(&id) {
                        started.rests = true;
                    }
                }
                _ => {}
            }
        }
        self.set_may_ask(false, window, cx);
    }

    /// Undoes [`Self::lock`] or [`Self::hide`].
    pub(crate) fn unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_may_ask(true, window, cx);
        for id in self.ids_where(ForwardState::is_active) {
            if self.started.get(&id).is_some_and(|started| started.rests) {
                self.reconnect(id, window, cx);
            }
        }
    }

    /// Nobody asks while it connects again by itself.
    fn set_may_ask(&mut self, may_ask: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.may_ask = may_ask;
        for started in self.started.values() {
            if let ForwardState::Connecting | ForwardState::AwaitingAnswer = started.state {
                started
                    .way
                    .update(cx, |way, cx| way.set_may_ask(may_ask, window, cx));
            }
        }
    }
}

/// The name of a Port Forward to which the user has given none.
pub(crate) fn name_after(rule: &ForwardRule) -> String {
    match rule {
        ForwardRule::Local { bind, destination } | ForwardRule::Remote { bind, destination } => {
            format!("{}{ARROW}{}", bind.port, endpoint_text(destination))
        }
        ForwardRule::Dynamic { bind } => format!("SOCKS5 on {}", bind.port),
    }
}

/// Whether the user has given it no name.
pub(crate) fn follows_rule(forward: &PortForward) -> bool {
    forward.name == name_after(&forward.rule)
}

pub(crate) fn kind(rule: &ForwardRule) -> &'static str {
    match rule {
        ForwardRule::Local { .. } => "Local",
        ForwardRule::Remote { .. } => "Remote",
        ForwardRule::Dynamic { .. } => "Dynamic",
    }
}

/// Where programs connect to. `host` is the name of the Host, on which that is for the
/// kind Remote.
pub(crate) fn listens_on(rule: &ForwardRule, host: &str) -> String {
    match rule {
        ForwardRule::Local { bind, .. } | ForwardRule::Dynamic { bind } => endpoint_text(bind),
        ForwardRule::Remote { bind, .. } => format!("{host}: {}", endpoint_text(bind)),
    }
}

pub(crate) fn destination(rule: &ForwardRule) -> String {
    match rule {
        ForwardRule::Local { destination, .. } | ForwardRule::Remote { destination, .. } => {
            endpoint_text(destination)
        }
        ForwardRule::Dynamic { .. } => "Any (SOCKS5)".to_owned(),
    }
}

/// Whether only programs on the same device get there.
pub(crate) fn is_loopback(address: &str) -> bool {
    let ip = address.parse().map(|ip: std::net::IpAddr| ip.is_loopback());
    ip.unwrap_or(address.eq_ignore_ascii_case("localhost"))
}
