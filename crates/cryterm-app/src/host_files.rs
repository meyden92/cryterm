use std::{
    collections::HashMap,
    mem,
    rc::{Rc, Weak},
};

use cryterm_files::Files;
use cryterm_ssh::{
    EndReason, FilesEnd, FilesEvent, FilesEvents, FilesHandle, FilesOptions, Hop, RemoteFiles,
    RemotePath, SessionTimings,
};
use cryterm_vault::{EntryValue, Host, HostId};
use gpui_kit::{
    App, AsyncWindowContext, Context, Entity, EventEmitter, Subscription, Task, WeakEntity, Window,
    prelude::*,
};
use tokio::sync::mpsc;

use crate::{
    Command, Hosts, Sessions, Start,
    disputed_way::{WayWords, ask_about},
    login_way::{HostQuestion, LoginWay, NoStart},
    open_connections::remember,
    runtime::{self, RUNTIME},
};

/// The connections for the files of Hosts, one for each Host, which everything that needs
/// it shares. Never connects by itself.
pub struct HostFiles {
    hosts: Entity<Hosts>,
    sessions: Entity<Sessions>,
    /// Of all new connections.
    timings: SessionTimings,
    may_ask: bool,
    connections: HashMap<HostId, Connection>,
    held: HashMap<HostId, Weak<Held>>,
    released: mpsc::UnboundedSender<HostId>,
    _releases: Task<()>,
}

/// How far the connection to a Host is.
#[derive(Clone, PartialEq)]
pub enum FilesState {
    /// Nobody has asked for it.
    Closed,
    Connecting,
    /// The Host asks the user something.
    AwaitingAnswer,
    Connected,
    Ended {
        reason: String,
        /// Leads to the known keys of the Host if they are the reason.
        host_keys: Option<Command>,
    },
}

/// Keeps the connection to a Host open, once somebody has made it. It closes when the last
/// one is dropped.
#[derive(Clone)]
pub struct Hold(#[expect(dead_code, reason = "is there to be dropped")] Rc<Held>);

struct Held {
    host: HostId,
    released: mpsc::UnboundedSender<HostId>,
}

impl Drop for Held {
    fn drop(&mut self) {
        // Fails when the window is gone, and with it all connections.
        let _ = self.released.send(self.host);
    }
}

/// What somebody does next who needs connections.
pub(crate) enum NextStep {
    /// They are there.
    Begin,
    Wait,
    /// Nobody has tried yet.
    Connect,
    /// The user has decided against it.
    Declined,
    Stop {
        reason: String,
    },
}

/// All connections are over, because the Vault is gone in which the Hosts were.
pub(crate) struct ClosedAll;

impl EventEmitter<ClosedAll> for HostFiles {}

struct Connection {
    /// As it was when the connection began. The Vault may have changed it since.
    host: Host,
    login_way: Entity<LoginWay>,
    state: FilesState,
    /// `None` until the private key and the password are there.
    handle: Option<FilesHandle>,
    home: Option<RemotePath>,
    /// For all who only look around, so that they do not need one each. `None` until it
    /// is open.
    channel: Option<RemoteFiles>,
    /// Gets the private key and the password first.
    events: Task<()>,
    _login_way: [Subscription; 2],
}

impl HostFiles {
    pub fn new(hosts: Entity<Hosts>, sessions: Entity<Sessions>, cx: &mut Context<Self>) -> Self {
        let (released, mut releases) = mpsc::unbounded_channel();
        cx.on_release(|files, _| {
            for connection in files.connections.values() {
                connection.close();
            }
        })
        .detach();
        Self {
            hosts,
            sessions,
            timings: SessionTimings::default(),
            may_ask: false,
            connections: HashMap::new(),
            held: HashMap::new(),
            released,
            _releases: cx.spawn(async move |files, cx| {
                while let Some(host) = releases.recv().await {
                    let let_go = files.update(cx, |files, cx| files.let_go(host, cx));
                    if let_go.is_err() {
                        break;
                    }
                }
            }),
        }
    }

    /// Changes the time limits of all new connections.
    pub fn set_timings(&mut self, timings: SessionTimings) {
        self.timings = timings;
    }

    /// Does nothing while the Host is connected or about to be. If two devices disagree on
    /// how to connect, the user has to decide first. Whoever needs the connection holds
    /// it before.
    pub fn connect(&mut self, host: &Host, window: &mut Window, cx: &mut Context<Self>) {
        self.begin(host.clone(), None, window, cx);
    }

    /// `accepted` are the values that the user has chosen, if they were asked already.
    fn begin(
        &mut self,
        host: Host,
        accepted: Option<&[EntryValue]>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_begin(host.id) {
            return;
        }
        if let Some(way) = self.hosts.read(cx).disputed_way(host.id, accepted, cx) {
            let files = cx.entity();
            let on_decided = move |accepted: Rc<[_]>, window: &mut Window, cx: &mut App| {
                files.update(cx, |files, cx| {
                    files.begin(host.clone(), Some(&accepted), window, cx);
                });
            };
            let (hosts, sessions) = (self.hosts.clone(), self.sessions.clone());
            let words = WayWords::to_connect();
            return ask_about(way, words, hosts, on_decided, sessions, window, cx);
        }
        let id = host.id;
        let host = self.hosts.read(cx).current(&host, cx).clone();
        let connection = self.open_connection(host, window, cx);
        self.connections.insert(id, connection);
        cx.notify();
    }

    fn can_begin(&self, host: HostId) -> bool {
        matches!(
            self.state(host),
            FilesState::Closed | FilesState::Ended { .. }
        )
    }

    fn open_connection(
        &self,
        host: Host,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Connection {
        let id = host.id;
        let login_way = cx.new(|cx| {
            let purpose = "The connection is for “Files”.".into();
            LoginWay::new(self.hosts.clone(), Some(purpose), cx)
        });
        let subscriptions = [
            cx.observe(&login_way, move |files, login_way, cx| {
                let connection = files.connections.get_mut(&id);
                if let Some(connection) = connection
                    && connection.state == FilesState::AwaitingAnswer
                    && !login_way.read(cx).is_waiting()
                {
                    connection.state = FilesState::Connecting;
                }
                cx.notify();
            }),
            cx.subscribe(&login_way, move |files, _, reason: &NoStart, cx| {
                files.did_not_start(id, *reason, cx);
            }),
        ];
        let hosts = self.hosts.read(cx);
        let is_in_trash = hosts.is_known(id, cx) && hosts.get(id, cx).is_none();
        let obstacle = match is_in_trash {
            true => Some(format!("{} is in the trash.", host.name)),
            false => hosts
                .obstacle(&host, cx)
                .map(|obstacle| obstacle.to_string()),
        };
        let (state, events) = match obstacle {
            Some(obstacle) => (ended(obstacle), Task::ready(())),
            None => {
                let hops = login_way.update(cx, |way, cx| {
                    way.set_may_ask(self.may_ask, window, cx);
                    way.begin(host.clone(), Start::ByHand, cx)
                });
                let events = cx.spawn_in(window, async move |files, cx| {
                    let hops = match hops.await {
                        Ok(hops) => hops,
                        Err(reason) => {
                            // Fails when the window is gone.
                            let _ =
                                files.update(cx, |files, cx| files.did_not_start(id, reason, cx));
                            return;
                        }
                    };
                    if let Ok(Some(events)) = files.update(cx, |files, cx| files.open(id, hops, cx))
                    {
                        // The same.
                        let _ = follow(id, events, files, cx).await;
                    }
                });
                (FilesState::Connecting, events)
            }
        };
        Connection {
            host,
            login_way,
            state,
            handle: None,
            home: None,
            channel: None,
            events,
            _login_way: subscriptions,
        }
    }

    fn open(
        &mut self,
        host: HostId,
        mut hops: Vec<Hop>,
        cx: &mut Context<Self>,
    ) -> Option<FilesEvents> {
        let connection = self.connections.get_mut(&host)?;
        // It may have changed in the queue.
        connection.host = connection.login_way.read(cx).way().last()?.host.clone();
        let options = FilesOptions {
            target: hops.pop()?,
            jump_hosts: hops,
            timings: self.timings,
        };
        let (handle, events) = cryterm_ssh::open_files(options, RUNTIME.handle());
        remember(Rc::new(handle.clone()), cx);
        connection.handle = Some(handle);
        Some(events)
    }

    fn handle_event(
        &mut self,
        host: HostId,
        event: FilesEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(connection) = self.connections.get_mut(&host) else {
            return;
        };
        let (stop, question) = match event {
            FilesEvent::HostKey { stop, prompt } => (stop, HostQuestion::HostKey(prompt)),
            FilesEvent::LoginQuestion { stop, prompt } => (stop, HostQuestion::Login(prompt)),
            FilesEvent::Connected { home } => {
                connection.login_way.update(cx, LoginWay::connected);
                connection.home = Some(home);
                connection.state = FilesState::Connected;
                return self.renew(host, cx);
            }
            FilesEvent::Ended(end) => return self.ended(host, end, window, cx),
        };
        connection.state = FilesState::AwaitingAnswer;
        let login_way = connection.login_way.clone();
        login_way.update(cx, |way, cx| way.ask(stop, question, window, cx));
        cx.notify();
    }

    fn ended(&mut self, host: HostId, end: FilesEnd, window: &mut Window, cx: &mut Context<Self>) {
        let Some(connection) = self.connections.get_mut(&host) else {
            return;
        };
        // The login has given the reason itself.
        if matches!(connection.state, FilesState::Ended { .. }) {
            return;
        }
        let name = &connection.host.name;
        connection.state = connection.login_way.update(cx, |way, cx| match end {
            FilesEnd::NotOffered => {
                // It has accepted the login.
                way.connected(cx);
                ended(format!(
                    "{name} does not offer SFTP, so its files cannot be shown."
                ))
            }
            FilesEnd::Connection { stop, reason } => {
                way.ended(stop, reason, window, cx);
                FilesState::Ended {
                    reason: way.explain(reason, false),
                    host_keys: (reason == EndReason::HostKeyChanged)
                        .then(|| way.known_host_keys_command()),
                }
            }
        });
        cx.notify();
    }

    fn did_not_start(&mut self, host: HostId, reason: NoStart, cx: &mut Context<Self>) {
        let Some(connection) = self.connections.get_mut(&host) else {
            return;
        };
        let way = connection.login_way.read(cx);
        let is_about_known_keys =
            matches!(reason, NoStart::UnreadableHostKey | NoStart::HostKeyChanged);
        connection.state = FilesState::Ended {
            reason: way.explain_no_start(reason, false),
            host_keys: is_about_known_keys.then(|| way.known_host_keys_command()),
        };
        cx.notify();
    }

    pub fn state(&self, host: HostId) -> FilesState {
        let connection = self.connections.get(&host);
        connection.map_or(FilesState::Closed, |connection| connection.state.clone())
    }

    /// Whether some connection goes on only after an answer of the user.
    pub fn needs_user(&self) -> bool {
        let mut connections = self.connections.values();
        connections.any(|connection| connection.state == FilesState::AwaitingAnswer)
    }

    /// For somebody who needs these Hosts. `has_connected` tells whether it has asked for
    /// the connections since it has begun to wait.
    pub(crate) fn next_step(
        &self,
        mut hosts: impl Iterator<Item = HostId>,
        has_connected: &mut bool,
        cx: &App,
    ) -> NextStep {
        let mut missing = hosts.by_ref().map(|host| self.state(host));
        let Some(state) = missing.find(|state| *state != FilesState::Connected) else {
            return NextStep::Begin;
        };
        // Nobody can log in before the Vault opens.
        if !self.hosts.read(cx).is_open(cx) {
            *has_connected = false;
            return NextStep::Wait;
        }
        let had_connected = mem::replace(has_connected, true);
        match state {
            FilesState::Connecting | FilesState::AwaitingAnswer => NextStep::Wait,
            _ if !had_connected => NextStep::Connect,
            FilesState::Ended { reason, .. } => NextStep::Stop { reason },
            _ => NextStep::Declined,
        }
    }

    /// For channels of one's own. Fails to open some once the connection is over.
    pub fn handle(&self, host: HostId) -> Option<FilesHandle> {
        self.connected(host)?.handle.clone()
    }

    /// The folder in which the login begins.
    pub fn home(&self, host: HostId) -> Option<&RemotePath> {
        self.connected(host)?.home.as_ref()
    }

    /// The files over the channel that all share who only look around.
    pub fn files(&self, host: HostId) -> Option<Files> {
        let channel = self.connected(host)?.channel.clone()?;
        Some(Files::Host(channel))
    }

    fn connected(&self, host: HostId) -> Option<&Connection> {
        let connection = self.connections.get(&host)?;
        (connection.state == FilesState::Connected).then_some(connection)
    }

    /// Opens the shared channel again, for whoever has seen that it is broken.
    pub(crate) fn renew(&mut self, host: HostId, cx: &mut Context<Self>) {
        let Some(connection) = self.connections.get_mut(&host) else {
            return;
        };
        let Some(handle) = connection.handle.clone() else {
            return;
        };
        connection.channel = None;
        cx.notify();
        let channel = runtime::spawn(async move { handle.channel().await });
        cx.spawn(async move |files, cx| {
            // Otherwise the connection is over, which it tells itself.
            if let Ok(channel) = channel.await {
                // Fails when the window is gone.
                let _ = files.update(cx, |files, cx| {
                    if let Some(connection) = files.connections.get_mut(&host) {
                        connection.channel = Some(channel);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub fn hold(&mut self, host: HostId) -> Hold {
        let held = self.held.get(&host).and_then(Weak::upgrade);
        Hold(held.unwrap_or_else(|| {
            let held = Rc::new(Held {
                host,
                released: self.released.clone(),
            });
            self.held.insert(host, Rc::downgrade(&held));
            held
        }))
    }

    /// Closes the connection unless somebody holds it again by now.
    fn let_go(&mut self, host: HostId, cx: &mut Context<Self>) {
        let held = self.held.get(&host);
        if held.is_some_and(|held| held.strong_count() > 0) {
            return;
        }
        self.held.remove(&host);
        if let Some(connection) = self.connections.remove(&host) {
            connection.close();
            cx.notify();
        }
    }

    /// Whether a question may open its dialog. Otherwise it waits.
    pub fn set_may_ask(&mut self, may_ask: bool, window: &mut Window, cx: &mut Context<Self>) {
        if mem::replace(&mut self.may_ask, may_ask) == may_ask {
            return;
        }
        for connection in self.connections.values() {
            connection
                .login_way
                .update(cx, |way, cx| way.set_may_ask(may_ask, window, cx));
        }
    }

    /// Whether a question could open its dialog now if no other one is open.
    pub(crate) fn has_waiting_question(&self, cx: &App) -> bool {
        let mut connections = self.connections.values();
        self.may_ask
            && connections.any(|connection| {
                let way = connection.login_way.read(cx);
                way.is_waiting() && !way.is_asking()
            })
    }

    /// Lets the questions go ahead that have waited for a dialog. See
    /// [`LoginWay::review`].
    pub(crate) fn review_questions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for connection in self.connections.values() {
            connection
                .login_way
                .update(cx, |way, cx| way.review(window, cx));
        }
    }

    /// Leaves only what is connected.
    pub(crate) fn lock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_may_ask(false, window, cx);
        for connection in self.connections.values_mut() {
            if !matches!(
                connection.state,
                FilesState::Connecting | FilesState::AwaitingAnswer
            ) {
                continue;
            }
            connection.close();
            connection.events = Task::ready(());
            let state = connection.login_way.update(cx, |way, cx| {
                // Only now, so that this is its reason.
                way.refuse(window, cx);
                ended(way.explain(EndReason::ClosedByUser, false))
            });
            connection.state = state;
        }
        cx.notify();
    }

    /// Ends all connections without asking, whoever holds them.
    pub(crate) fn close_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for connection in mem::take(&mut self.connections).into_values() {
            connection.close();
            connection
                .login_way
                .update(cx, |way, cx| way.refuse(window, cx));
        }
        cx.emit(ClosedAll);
        cx.notify();
    }
}

impl Connection {
    fn close(&self) {
        if let Some(handle) = &self.handle {
            handle.close();
        }
    }
}

fn ended(reason: String) -> FilesState {
    FilesState::Ended {
        reason,
        host_keys: None,
    }
}

/// Passes the events of a connection on until one of them is gone.
async fn follow(
    host: HostId,
    mut events: FilesEvents,
    files: WeakEntity<HostFiles>,
    cx: &mut AsyncWindowContext,
) -> gpui_kit::Result<()> {
    while let Some(event) = events.next().await {
        files.update_in(cx, |files, window, cx| {
            files.handle_event(host, event, window, cx);
        })?;
    }
    Ok(())
}
