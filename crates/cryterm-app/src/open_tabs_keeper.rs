use std::{
    collections::{HashMap, HashSet},
    mem,
    sync::{Arc, Mutex},
    time::Duration,
};

use cryterm_terminal::TerminalView;
use cryterm_vault::{OpenTab, OpenTabs, OpenTerminal, OpenTerminalId, Vault, VaultError};
use gpui_kit::{
    App, AsyncApp, Context, Entity, EntityId, Global, Subscription, Task, WeakEntity, Window,
};
use zeroize::Zeroizing;

use crate::{Sessions, TerminalPane, VaultEvent, VaultState, vault_state::LastWork};

/// How long after the last change the open tabs are saved.
const TABS_DELAY: Duration = Duration::from_secs(1);

/// How often the terminals are saved that show something new, and whatever could not be
/// saved before.
const HISTORY_INTERVAL: Duration = Duration::from_secs(30);

type History = Zeroizing<Vec<u8>>;

/// What was open when the app ended.
struct Former {
    tabs: OpenTabs,
    histories: HashMap<OpenTerminalId, History>,
}

/// The tabs come back after the first unlocking since the app has started, and never again.
enum Restoring {
    /// The Vault has not opened yet.
    Waiting,
    Reading(#[expect(dead_code, reason = "dropping it ends the reading")] Task<()>),
    Read(Option<Former>),
    Done,
}

struct Kept {
    id: OpenTerminalId,
    /// The [length of the output](TerminalView::output_length) that is saved. `None` if
    /// nobody knows what is in the file.
    saved: Option<u64>,
}

/// What has not been written yet.
struct Unsaved {
    /// Only if they have changed.
    tabs: Option<OpenTabs>,
    histories: Vec<(OpenTerminalId, History)>,
}

/// How writing goes, which happens in the background and also after the keeper is gone.
#[derive(Clone, Default)]
struct Outcome(Arc<Mutex<Failure>>);

#[derive(Default)]
struct Failure {
    /// Whether something has to be written once more.
    is_new: bool,
    /// Whether the log tells about it already.
    is_logged: bool,
}

/// Saves which tabs are open and what is written in their terminals, and brings that back
/// after the app has started again.
pub(crate) struct OpenTabsKeeper {
    vault: Entity<VaultState>,
    sessions: Entity<Sessions>,
    restoring: Restoring,
    terminals: HashMap<EntityId, Kept>,
    /// As they are now.
    open: OpenTabs,
    /// As they are in the file. `None` if nobody knows.
    saved: Option<OpenTabs>,
    outcome: Outcome,
    /// Saves the tabs a moment after the last change.
    saving_tabs: Task<()>,
    tab_changes: Vec<Subscription>,
    _saving_histories: Task<()>,
    _subscriptions: [Subscription; 2],
}

/// The app quits without closing its window first if the system asks it to.
struct Keeper(WeakEntity<OpenTabsKeeper>);

impl Global for Keeper {}

/// Saves everything once more. Has to come before the sessions end.
pub(crate) fn save_before_quitting(cx: &mut App) {
    let keeper = cx.try_global::<Keeper>().map(|keeper| keeper.0.clone());
    if let Some(keeper) = keeper.and_then(|keeper| keeper.upgrade()) {
        keeper.update(cx, |keeper, cx| keeper.save_all(cx));
    }
}

impl OpenTabsKeeper {
    pub fn new(
        vault: Entity<VaultState>,
        sessions: Entity<Sessions>,
        cx: &mut Context<Self>,
    ) -> Self {
        let keeper = cx.weak_entity();
        cx.set_global(Keeper(keeper.clone()));
        // The window is gone, but the queue of the Vault still writes.
        cx.on_release(|keeper, cx| keeper.save_all(cx)).detach();
        vault.update(cx, |vault, _| {
            vault.set_before_lock(move |cx| {
                let work = keeper.update(cx, |keeper, cx| keeper.last_work(cx));
                // Fails when the keeper is gone.
                work.unwrap_or_else(|_| Box::new(|_| {}))
            });
        });
        let _subscriptions = [
            cx.subscribe(&vault, |keeper, _, event, cx| {
                keeper.follow_vault(event, cx)
            }),
            cx.observe(&sessions, |keeper, sessions, cx| {
                let tabs = sessions.read(cx).tabs().to_vec();
                let tabs = tabs.iter();
                let changes = tabs.map(|tab| cx.observe(tab, |keeper, _, cx| keeper.follow(cx)));
                keeper.tab_changes = changes.collect();
                keeper.follow(cx);
            }),
        ];
        Self {
            vault,
            sessions,
            restoring: Restoring::Waiting,
            terminals: HashMap::new(),
            open: no_tabs(),
            saved: None,
            outcome: Outcome::default(),
            saving_tabs: Task::ready(()),
            tab_changes: Vec::new(),
            _saving_histories: cx.spawn(save_regularly),
            _subscriptions,
        }
    }

    /// Whether [`Self::restore`] can be called. Notifies the observers when that is so.
    pub fn has_read(&self) -> bool {
        matches!(self.restoring, Restoring::Read(_) | Restoring::Done)
    }

    fn follow_vault(&mut self, event: &VaultEvent, cx: &mut Context<Self>) {
        match (event, &self.restoring) {
            (VaultEvent::Opened, Restoring::Waiting) => {
                let reading = self
                    .vault
                    .update(cx, |vault, cx| vault.work_beside(read, cx));
                self.restoring = Restoring::Reading(cx.spawn(async move |keeper, cx| {
                    let former = reading.await.ok().flatten();
                    // Fails when the window is gone.
                    let _ = keeper.update(cx, |keeper, cx| {
                        keeper.restoring = Restoring::Read(former);
                        cx.notify();
                    });
                }));
            }
            (VaultEvent::Locked, Restoring::Reading(_) | Restoring::Read(_)) => {
                self.restoring = Restoring::Waiting;
            }
            _ => {}
        }
    }

    /// Opens the tabs from the last time, unless that has already happened. Everything is
    /// saved from then on.
    pub fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Restoring::Read(former) = &mut self.restoring else {
            return;
        };
        let former = former.take();
        self.restoring = Restoring::Done;
        if let Some(Former { tabs, histories }) = former {
            let show_history = |id, terminal: &mut TerminalView, cx: &mut Context<TerminalView>| {
                if let Some(history) = histories.get(&id) {
                    terminal.show_history(history, cx);
                }
            };
            let restored = self.sessions.update(cx, |sessions, cx| {
                sessions.restore(tabs, show_history, window, cx)
            });
            let restored = restored
                .into_iter()
                .map(|(terminal, id)| (terminal, Kept { id, saved: Some(0) }));
            self.terminals = restored.collect();
        }
        self.follow(cx);
        // A crash may have left more behind than belongs to them.
        self.save_tabs(cx).detach();
    }

    /// Notes which tabs are open now, and saves that soon if it has changed.
    fn follow(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.restoring, Restoring::Done) {
            return;
        }
        let open = self.look(cx);
        if open == self.open {
            return;
        }
        self.open = open;
        let left: HashSet<_> = self
            .sessions
            .read(cx)
            .terminals(cx)
            .map(|it| it.id())
            .collect();
        let before = self.terminals.len();
        self.terminals.retain(|terminal, _| left.contains(terminal));
        // Nothing stays of a terminal that is closed.
        if self.terminals.len() < before {
            return self.save_tabs(cx).detach();
        }
        self.saving_tabs = cx.spawn(async move |keeper, cx| {
            cx.background_executor().timer(TABS_DELAY).await;
            // Fails when the window is gone.
            let _ = keeper.update(cx, |keeper, cx| keeper.save_tabs(cx).detach());
        });
    }

    fn look(&mut self, cx: &App) -> OpenTabs {
        let terminals = &mut self.terminals;
        let mut id_of = |terminal: &TerminalPane| {
            let kept = terminals.entry(terminal.id()).or_insert_with(|| Kept {
                id: OpenTerminalId::random(),
                saved: Some(0),
            });
            kept.id
        };
        let sessions = self.sessions.read(cx);
        let tabs = sessions.tabs().iter().map(|tab| {
            let tab = tab.read(cx);
            OpenTab {
                layout: tab.layout().clone().map(|terminal| OpenTerminal {
                    id: id_of(&terminal),
                    target: terminal.open_target(cx),
                    goes_on: !terminal.has_ended(cx),
                }),
                view: tab.view(),
                active: id_of(tab.active()),
                saved_as: tab.saved_as(),
            }
        });
        let shown = sessions.active();
        OpenTabs {
            tabs: tabs.collect(),
            shown: shown.and_then(|shown| sessions.tabs().iter().position(|tab| tab == shown)),
        }
    }

    /// What has changed, without any histories. It counts as saved from now on.
    fn take_unsaved(&mut self) -> Unsaved {
        if self.outcome.take_failure() {
            self.saved = None;
            for kept in self.terminals.values_mut() {
                kept.saved = None;
            }
        }
        let has_changed = self.saved.as_ref() != Some(&self.open);
        if has_changed {
            self.saved = Some(self.open.clone());
        }
        Unsaved {
            tabs: has_changed.then(|| self.open.clone()),
            histories: Vec::new(),
        }
    }

    /// The history of the terminal if there is something new in it. It counts as saved from
    /// now on.
    fn take_history(
        &mut self,
        terminal: &TerminalPane,
        cx: &mut App,
    ) -> Option<(OpenTerminalId, History)> {
        let kept = self.terminals.get_mut(&terminal.id())?;
        let terminal = terminal.terminal(cx);
        let length = Some(terminal.read(cx).output_length());
        if mem::replace(&mut kept.saved, length) == length {
            return None;
        }
        let history = terminal.update(cx, |terminal, _| terminal.history());
        Some((kept.id, Zeroizing::new(history)))
    }

    /// Everything that is not saved yet.
    fn last_work(&mut self, cx: &mut App) -> LastWork {
        if !matches!(self.restoring, Restoring::Done) {
            return Box::new(|_| {});
        }
        self.open = self.look(cx);
        let mut unsaved = self.take_unsaved();
        let terminals: Vec<_> = self.sessions.read(cx).terminals(cx).cloned().collect();
        for terminal in terminals {
            unsaved.histories.extend(self.take_history(&terminal, cx));
        }
        let outcome = self.outcome.clone();
        Box::new(move |vault| outcome.note(unsaved.write(vault)))
    }

    fn save_all(&mut self, cx: &mut App) {
        if self.vault.read(cx).contents().is_some() {
            let work = self.last_work(cx);
            self.vault
                .update(cx, |vault, cx| vault.work_beside(work, cx).detach());
        }
    }

    /// Before they are restored, the file still has those from the last time.
    fn save_tabs(&mut self, cx: &mut Context<Self>) -> Task<Result<(), VaultError>> {
        self.saving_tabs = Task::ready(());
        if !matches!(self.restoring, Restoring::Done) || self.vault.read(cx).contents().is_none() {
            return Task::ready(Ok(()));
        }
        let unsaved = self.take_unsaved();
        self.write(unsaved, cx)
    }

    fn write(&self, unsaved: Unsaved, cx: &mut Context<Self>) -> Task<Result<(), VaultError>> {
        let outcome = self.outcome.clone();
        let write = move |vault: &Vault| outcome.note(unsaved.write(vault));
        self.vault
            .update(cx, |vault, cx| vault.work_beside(write, cx))
    }

    /// Saves this terminal, if the Vault is open.
    fn save_history(
        &mut self,
        terminal: &TerminalPane,
        cx: &mut Context<Self>,
    ) -> Option<Task<Result<(), VaultError>>> {
        self.vault.read(cx).contents()?;
        let histories = vec![self.take_history(terminal, cx)?];
        let unsaved = Unsaved {
            tabs: None,
            histories,
        };
        Some(self.write(unsaved, cx))
    }
}

impl Unsaved {
    fn write(self, vault: &Vault) -> Result<(), VaultError> {
        let histories = self.histories.iter();
        let histories = histories.map(|(id, history)| vault.write_terminal_history(*id, history));
        // One that is too large for the disk does not keep the others from being saved.
        let histories = histories.fold(Ok(()), Result::and);
        let Some(tabs) = self.tabs else {
            return histories;
        };
        let terminals = tabs.tabs.iter().flat_map(|tab| tab.layout.terminals());
        let terminals: Vec<_> = terminals.map(|terminal| terminal.id).collect();
        histories
            .and(vault.write_open_tabs(&tabs))
            .and(vault.keep_terminal_histories(&terminals))
    }
}

impl Outcome {
    /// Logs only the first of several failures, because the next attempt comes soon.
    fn note(&self, result: Result<(), VaultError>) {
        let Err(error) = result else {
            return;
        };
        let mut failure = self.0.lock().unwrap();
        failure.is_new = true;
        if !mem::replace(&mut failure.is_logged, true) {
            tracing::error!("the open tabs are not saved: {error}");
        }
    }

    /// Whether something has failed since the last time.
    fn take_failure(&self) -> bool {
        mem::take(&mut self.0.lock().unwrap().is_new)
    }

    /// Everything was tried again.
    fn end_round(&self) {
        let mut failure = self.0.lock().unwrap();
        failure.is_logged &= failure.is_new;
    }
}

fn no_tabs() -> OpenTabs {
    OpenTabs {
        tabs: Vec::new(),
        shown: None,
    }
}

/// Whatever cannot be read is missing, and nothing else.
fn read(vault: &Vault) -> Option<Former> {
    let log = |error| tracing::error!("a file of the open tabs cannot be read: {error}");
    let tabs = vault.read_open_tabs().map_err(log).ok()??;
    let terminals = tabs.tabs.iter().flat_map(|tab| tab.layout.terminals());
    let histories = terminals.filter_map(|terminal| {
        let history = vault.read_terminal_history(terminal.id).map_err(log);
        Some((terminal.id, history.ok()??))
    });
    Some(Former {
        histories: histories.collect(),
        tabs,
    })
}

/// Saves one terminal after the other, so that the user interface gets its turn between them.
async fn save_regularly(keeper: WeakEntity<OpenTabsKeeper>, cx: &mut AsyncApp) {
    loop {
        cx.background_executor().timer(HISTORY_INTERVAL).await;
        // The window is gone if this fails.
        let Ok(saving) = keeper.update(cx, OpenTabsKeeper::save_tabs) else {
            return;
        };
        // It fails only when the Vault has locked, which saves everything itself.
        let _ = saving.await;
        let terminals = keeper.update(cx, |keeper, cx| {
            let sessions = keeper.sessions.read(cx);
            sessions.terminals(cx).cloned().collect::<Vec<_>>()
        });
        for terminal in terminals.unwrap_or_default() {
            let saving = keeper.update(cx, |keeper, cx| keeper.save_history(&terminal, cx));
            if let Ok(Some(saving)) = saving {
                let _ = saving.await;
            }
        }
        let _ = keeper.update(cx, |keeper, _| keeper.outcome.end_round());
    }
}
