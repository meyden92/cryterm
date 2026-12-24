use std::{mem, path::PathBuf, time::SystemTime};

use cryterm_sync::{ApprovalRequest, Stopped};
use cryterm_ui::{EmptyState, LiveDot, ProductionMark, TruncatedText, tokens};
use cryterm_vault::{
    Host, HostId, HostLogin, KeyId, Login, RecoveryCode, Side, VaultError, WorkspaceView,
};
use gpui_kit::{
    AnyElement, AnyView, App, BorrowAppContext, ClickEvent, Context, DismissEvent, DragMoveEvent,
    Entity, EntityId, Hsla, IntoElement, MouseDownEvent, Render, Role, ScrollHandle, SharedString,
    Subscription, Task, TestSupportExt, Window,
    assets::IconName,
    component::{
        ActiveTheme, Disableable, Icon, Sizable, TitleBar, WindowExt,
        button::{Button, ButtonVariants},
        dialog::{DialogEntrance, DialogFooter, DialogId},
        kbd::Kbd,
        sidebar::{Sidebar, SidebarCollapsible, SidebarItem, SidebarMenu, SidebarMenuItem},
        tab::{Tab, TabBar},
    },
    deferred, div,
    prelude::*,
    px,
};

use crate::{
    AREAS, AreaContext, AutoLocker, Command, Hosts, Identities, PaneTarget, PortForwards,
    QuickTarget, Run, SecretClipboard, Sessions, Snippets, SyncEvent, SyncState, TerminalPane,
    VaultEvent, VaultPhase, VaultState, WorkspaceTab, Workspaces,
    approval_dialog::{self, ApprovalDialog},
    background::{QUIT_LIMIT, SYNC_QUIT_LIMIT},
    backup_texts::why_not_saved,
    closed_dialogs::look_for_dialogs,
    command_palette::{self, QuickConnect},
    forwarding_area::ForwardingArea,
    hosts::blank_host,
    hosts_area::{HostsArea, NO_HOSTS, NO_HOSTS_HINT},
    keys_area::KeysArea,
    lock_screen::LockScreen,
    open_tabs_keeper::OpenTabsKeeper,
    question::{self, Ending},
    recovery_code_view::{Confirmed, RecoveryCodeView, SYNCED_CODE_HINT},
    save_workspace::save_workspace,
    secret_clipboard::ClipboardProblem,
    settings_area::{self, SettingsArea},
    setup::Setup,
    shortcuts,
    side_panel::{SidePanel, Subject},
    snippet_dialog::insert_or_offer_to_run,
    snippets_area::SnippetsArea,
    snippets_panel::SnippetsPanel,
    sync_indicator::SyncIndicator,
    tab_drag::{TabDrag, TabDragPreview},
    vault_state::{KeyProblem, explain},
};

/// Draws an element above the dialogs, of which at most two are open at a time.
/// The priorities of GPUI Kit rise by a thousand from dialog to dialog.
const ABOVE_DIALOGS: usize = 2500;

/// The question whether to close the window.
struct CloseQuestion {
    dialog: DialogId,
    /// Of every terminal and of the Areas whose form may be saved or whose import may be
    /// finished. While the question is open, no tab can be added.
    _changes: Vec<Subscription>,
}

/// What the window shows below its title bar. Everything else than the open app
/// takes its place instead of covering it, so that nothing of it can be seen,
/// read by assistive technologies or reached with the keyboard.
enum Screen {
    /// Until it is known whether there is a Vault.
    Starting,
    Setup(Entity<Setup>),
    Locked(Entity<LockScreen>),
    /// The one that belongs to a new Master Password, until the user has written
    /// it down.
    NewRecoveryCode {
        view: Entity<RecoveryCodeView>,
        _confirmed: Subscription,
    },
    Open,
}

/// The content of CryTerm's main window.
pub struct AppWindow {
    vault: Entity<VaultState>,
    auto_locker: Entity<AutoLocker>,
    screen: Screen,
    /// Which change of the Vault is lost, and why.
    unsaved: Option<String>,
    hosts: Entity<Hosts>,
    identities: Entity<Identities>,
    port_forwards: Entity<PortForwards>,
    snippets: Entity<Snippets>,
    workspaces: Entity<Workspaces>,
    sessions: Entity<Sessions>,
    open_tabs: Entity<OpenTabsKeeper>,
    sync: Entity<SyncState>,
    /// Why the last attempt to make a Backup has failed.
    failed_backup: Option<String>,
    /// Another device has removed this one, and the lock screen is about to tell that.
    was_removed: bool,
    /// Lets a new device have the Vault, or has ended that.
    approval: Option<Entity<ApprovalDialog>>,
    /// The Vault has locked while a new device was being approved.
    has_ended_approval: bool,
    /// The index of the shown Area in [`AREAS`].
    area: usize,
    /// The view of every Area in [`AREAS`], if it has one.
    area_views: Vec<Option<AnyView>>,
    tabs_scroll: ScrollHandle,
    /// The Command Palette while it is open.
    palette: Option<DialogId>,
    close_question: Option<CloseQuestion>,
    /// The user wants to quit while [`Self::has_to_wait`] or the sync. Ends the wait.
    closing: Option<Task<()>>,
    /// The user has just locked the open Vault with [`Command::Lock`].
    is_locked_by_hand: bool,
    /// The Vault was opened with a finger while the user was typing the Master
    /// Password. The rest of it must not reach a terminal.
    is_still_typing: bool,
    /// The tab that was last scrolled into view, because it was shown.
    revealed: Option<EntityId>,
    /// Whether a dragged tab goes behind the one below the pointer instead of before it.
    drops_after: bool,
    /// Whether the side panel is shown wherever there is one.
    side_panel_open: bool,
    /// Its other half beside every terminal. It also keeps which one is shown.
    snippets_panel: Entity<SnippetsPanel>,
    sync_indicator: Entity<SyncIndicator>,
    _subscriptions: [Subscription; 8],
}

impl AppWindow {
    /// Shows what is needed to open the Vault in `data_dir`, and after that the
    /// Hosts in it.
    pub fn new(data_dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let vault = cx.new(|cx| VaultState::new(data_dir, cx));
        let hosts = cx.new(|cx| Hosts::new(vault.clone(), cx));
        let identities = cx.new(|cx| Identities::new(vault.clone(), cx));
        let snippets = cx.new(|cx| Snippets::new(vault.clone(), cx));
        let workspaces = cx.new(|cx| Workspaces::new(vault.clone(), cx));
        let sessions = cx.new(|_| Sessions::new(hosts.clone(), workspaces.clone()));
        let open_tabs = cx.new(|cx| OpenTabsKeeper::new(vault.clone(), sessions.clone(), cx));
        let port_forwards = cx.new(|cx| {
            let (hosts, sessions) = (hosts.clone(), sessions.clone());
            PortForwards::new(hosts, sessions, vault.clone(), window, cx)
        });
        let sync = cx.new(|cx| SyncState::new(vault.clone(), cx));
        let sync_indicator = cx.new(|cx| SyncIndicator::new(sync.clone(), cx));
        let app_window = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            let app_window = app_window.clone();
            // Linux locks the window until this returns, and deferring would not
            // wait for that.
            window
                .spawn(cx, async move |cx| {
                    app_window.update_in(cx, |app_window, window, cx| {
                        app_window.request_close(window, cx);
                    })
                })
                .detach_and_log_err(cx);
            false
        });
        let context = AreaContext {
            hosts: hosts.clone(),
            identities: identities.clone(),
            port_forwards: port_forwards.clone(),
            snippets: snippets.clone(),
            workspaces: workspaces.clone(),
            sessions: sessions.clone(),
            vault: vault.clone(),
            sync: sync.clone(),
        };
        let area_views = AREAS
            .iter()
            .map(|area| area.view.map(|view| view(context.clone(), window, cx)));
        Self {
            area: 0,
            area_views: area_views.collect(),
            snippets_panel: cx.new(|cx| SnippetsPanel::new(context, window, cx)),
            tabs_scroll: ScrollHandle::new(),
            palette: None,
            close_question: None,
            closing: None,
            is_locked_by_hand: false,
            is_still_typing: false,
            revealed: None,
            drops_after: false,
            side_panel_open: true,
            _subscriptions: [
                cx.on_focus_lost(window, Self::restore_focus),
                cx.observe_in(&vault, window, |app_window, _, window, cx| {
                    app_window.follow_vault(window, cx);
                }),
                cx.subscribe_in(&vault, window, Self::handle_vault_event),
                cx.observe_in(&open_tabs, window, |app_window, _, window, cx| {
                    app_window.follow_vault(window, cx);
                }),
                cx.observe_global::<SecretClipboard>(|_, cx| cx.notify()),
                cx.observe(&sync_indicator, |_, _, cx| cx.notify()),
                cx.observe_in(&sync, window, |app_window, _, window, cx| {
                    app_window.finish_closing(window, cx);
                    cx.notify();
                }),
                cx.subscribe_in(&sync, window, |app_window, _, event, window, cx| {
                    if *event == SyncEvent::Stopped(Stopped::Removed { verified: true })
                        && app_window.vault.update(cx, VaultState::lock_out)
                    {
                        app_window.was_removed = true;
                        app_window.end_connections(window, cx);
                    }
                }),
            ],
            sync_indicator,
            hosts,
            identities,
            port_forwards,
            snippets,
            workspaces,
            sessions,
            open_tabs,
            sync,
            auto_locker: cx.new(|cx| AutoLocker::new(vault.clone(), cx)),
            vault,
            screen: Screen::Starting,
            unsaved: None,
            failed_backup: None,
            was_removed: false,
            approval: None,
            has_ended_approval: false,
        }
    }

    /// Ends all Sessions and Port Forwards without asking.
    fn end_connections(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.sessions
            .update(cx, |sessions, cx| sessions.close_all(window, cx));
        self.port_forwards
            .update(cx, |forwards, cx| forwards.stop_all(window, cx));
    }

    /// Changes to the screen that belongs to the state of the Vault.
    fn follow_vault(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        shortcuts::follow(&self.vault, cx);
        self.change_screen(window, cx);
        self.finish_closing(window, cx);
        if self.close_question.is_some() {
            self.review_close_question(window, cx);
        }
    }

    /// Closes the window if that was only waiting for what has just ended.
    fn finish_closing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_to_wait(cx)
            && !self.sync.read(cx).is_syncing()
            && self.closing.take().is_some()
        {
            self.close_or_ask(window, cx);
        }
    }

    /// Whether a new Recovery Code is about to come, or the outcome of a Backup, of the
    /// choice to keep the Vault open or of deleting the key in the credential store.
    fn has_to_wait(&self, cx: &App) -> bool {
        let vault = self.vault.read(cx);
        vault.is_setting_password()
            || vault.is_saving_backup()
            || vault.is_about_to_be_kept_open()
            || vault.is_deleting_key()
    }

    fn change_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let code = self.vault.update(cx, |vault, _| vault.take_code_to_show());
        if let Some(code) = code {
            return self.show_recovery_code(code, window, cx);
        }
        match (self.vault.read(cx).phase(), &self.screen) {
            (VaultPhase::Busy, _) => {}
            (VaultPhase::Missing, Screen::Setup(_)) => {}
            // At the start, or the Vault was deleted.
            (VaultPhase::Missing, _) => self.show_setup(window, cx),
            (VaultPhase::Locked(_), Screen::Locked(_)) => {}
            (VaultPhase::Locked(_), _) => self.show_lock_screen(window, cx),
            (VaultPhase::Open(_), Screen::Open) => {}
            // It goes on until the user has written the Recovery Code down, unless another
            // device has replaced that by now.
            (VaultPhase::Open(_), Screen::NewRecoveryCode { .. })
                if !self.vault.read(cx).is_usable() => {}
            // They come back before the user can do anything.
            (VaultPhase::Open(_), _) if !self.open_tabs.read(cx).has_read() => {}
            (VaultPhase::Open(_), _) => self.show_app(window, cx),
        }
    }

    fn show_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_dialogs_and_drags(window, cx);
        let (vault, sessions) = (self.vault.clone(), self.sessions.clone());
        let setup = cx.new(|cx| Setup::new(vault, sessions, window, cx));
        self.screen = Screen::Setup(setup);
        cx.notify();
    }

    fn show_recovery_code(
        &mut self,
        code: RecoveryCode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_dialogs_and_drags(window, cx);
        self.sessions
            .update(cx, |sessions, cx| sessions.hide(window, cx));
        self.port_forwards
            .update(cx, |forwards, cx| forwards.hide(window, cx));
        let hint = match self.vault.read(cx).sync_server() {
            Some(_) => SYNCED_CODE_HINT,
            None => {
                "It opens the vault if you forget the master password. CryTerm shows it only now. \
                 If you lose both, nobody can open the vault."
            }
        };
        let view = cx.new(|cx| RecoveryCodeView::new(code, hint, window, cx));
        view.update(cx, |view, cx| view.focus(window, cx));
        let confirmed =
            cx.subscribe_in(&view, window, |app_window, _, _: &Confirmed, window, cx| {
                app_window
                    .vault
                    .update(cx, VaultState::confirm_recovery_code);
                app_window.screen = Screen::Starting;
                app_window.follow_vault(window, cx);
            });
        self.screen = Screen::NewRecoveryCode {
            view,
            _confirmed: confirmed,
        };
        cx.notify();
    }

    /// Dialogs are drawn beside the content of the window. One with an animated
    /// exit would stay a moment longer, so none may have it.
    fn close_dialogs_and_drags(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        self.close_question = None;
        let approval = self.approval.take();
        self.has_ended_approval |= approval.is_some_and(|it| it.read(cx).is_under_way());
        window.close_all_dialogs(cx);
        // Hangs on the pointer above everything else, such as a tab with its name.
        cx.stop_active_drag(window);
    }

    fn show_lock_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_dialogs_and_drags(window, cx);
        self.sessions
            .update(cx, |sessions, cx| sessions.lock(window, cx));
        self.port_forwards
            .update(cx, |forwards, cx| forwards.lock(window, cx));
        let (vault, sessions) = (self.vault.clone(), self.sessions.clone());
        let by_hand = mem::take(&mut self.is_locked_by_hand);
        let was_removed = mem::take(&mut self.was_removed);
        let locker = self.auto_locker.clone();
        let lock_screen =
            cx.new(|cx| LockScreen::new(vault, sessions, locker, by_hand, was_removed, window, cx));
        lock_screen.update(cx, |screen, cx| {
            // After the dialogs, which give the keyboard back to where it was.
            screen.focus(window, cx);
            screen.ask_by_itself(window, cx);
        });
        self.screen = Screen::Locked(lock_screen);
        cx.notify();
    }

    fn show_app(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The key in the credential store may open the Vault underneath a question of the
        // lock screen. One about quitting would lose the keyboard to the terminal.
        self.close_dialogs_and_drags(window, cx);
        self.is_still_typing = match &self.screen {
            Screen::Locked(lock_screen) => lock_screen.read(cx).is_typing(cx),
            _ => false,
        };
        self.screen = Screen::Open;
        // Without a tab nothing has the keyboard, so that Tab begins from the
        // start.
        window.blur(cx);
        self.open_tabs
            .update(cx, |open_tabs, cx| open_tabs.restore(window, cx));
        self.sessions.update(cx, |sessions, cx| {
            sessions.unlock(window, cx);
        });
        self.port_forwards
            .update(cx, |forwards, cx| forwards.unlock(window, cx));
        if self.is_still_typing {
            window.blur(cx);
        }
        cx.notify();
    }

    fn handle_vault_event(
        &mut self,
        _: &Entity<VaultState>,
        event: &VaultEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.unsaved = match event {
            VaultEvent::ChangeFailed(error) => {
                let reason = match error {
                    VaultError::WrongSecret => "It belongs to a former master password.".to_owned(),
                    error => explain(*error),
                };
                Some(format!("The last change is not saved. {reason}"))
            }
            VaultEvent::PasswordNotChanged(error) => {
                let reason = match error {
                    VaultError::WrongSecret => "The current one was not right.".to_owned(),
                    error => explain(*error),
                };
                Some(format!("The master password has not changed. {reason}"))
            }
            VaultEvent::BackupFinished(result) => {
                self.failed_backup = result.err().map(why_not_saved);
                if self.failed_backup.is_some() && self.closing.take().is_some() {
                    // In a closed window, nobody could read it.
                    window.activate_window();
                }
                return cx.notify();
            }
            VaultEvent::KeyNotDeleted | VaultEvent::KeyNotStored => {
                if self.closing.take().is_some() {
                    // In a closed window, nobody could read the warning.
                    window.activate_window();
                }
                return;
            }
            VaultEvent::Replaced => {
                self.end_connections(window, cx);
                None
            }
            VaultEvent::RestoringStopped => return self.close_dialogs_and_drags(window, cx),
            VaultEvent::Restored => {
                return self.port_forwards.update(cx, |forwards, cx| {
                    forwards.stop_outdated(window, cx);
                });
            }
            VaultEvent::Changed => None,
            VaultEvent::Opened => return,
            VaultEvent::Locked => {
                return cx.update_global::<SecretClipboard, _>(|clipboard, cx| clipboard.clear(cx));
            }
        };
        cx.notify();
    }

    /// Gives the shown terminal the keyboard when the element that had it is
    /// gone, for example the button that cancels connecting. In the Vault nothing
    /// has it then, so that Tab begins from the start. Neither has a terminal that
    /// waits for a click because the user was still typing the Master Password.
    fn restore_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // GPUI Kit keeps the keyboard in an open dialog itself.
        if window.has_active_dialog(cx) {
            return;
        }
        let shown_tab = match &self.screen {
            Screen::Locked(lock_screen) => {
                return lock_screen.update(cx, |screen, cx| screen.focus(window, cx));
            }
            Screen::NewRecoveryCode { view, .. } => {
                return view.update(cx, |view, cx| view.focus(window, cx));
            }
            Screen::Starting | Screen::Setup(_) => None,
            Screen::Open if mem::take(&mut self.is_still_typing) => None,
            Screen::Open => self.sessions.read(cx).active(),
        };
        match shown_tab {
            Some(tab) => tab.clone().update(cx, |tab, cx| tab.focus(window, cx)),
            None => window.blur(cx),
        }
        // A change at this point is not drawn by itself.
        window.defer(cx, |window, _| window.refresh());
    }

    pub fn hosts(&self) -> &Entity<Hosts> {
        &self.hosts
    }

    pub(crate) fn snippets(&self) -> &Entity<Snippets> {
        &self.snippets
    }

    /// The active terminal if it takes a Snippet.
    pub(crate) fn terminal_for_snippet<'a>(&'a self, cx: &'a App) -> Option<&'a TerminalPane> {
        let sessions = self.sessions.read(cx);
        let terminal = sessions.active_terminal(cx);
        terminal.filter(|it| sessions.snippet_obstacle(it, cx).is_none())
    }

    pub fn port_forwards(&self) -> &Entity<PortForwards> {
        &self.port_forwards
    }

    pub fn sessions(&self) -> &Entity<Sessions> {
        &self.sessions
    }

    pub fn vault(&self) -> &Entity<VaultState> {
        &self.vault
    }

    pub fn auto_locker(&self) -> &Entity<AutoLocker> {
        &self.auto_locker
    }

    pub(crate) fn run(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        // Nothing may keep it from locking.
        if command == Command::Lock {
            self.is_locked_by_hand = self.vault.read(cx).contents().is_some();
            return self.vault.update(cx, |vault, cx| vault.lock(cx));
        }
        if !matches!(self.screen, Screen::Open) && command != Command::Quit {
            return;
        }
        // It is about the whole window, so it has to be answered first.
        if self.close_question.is_some() {
            return;
        }
        // What the command shows would get the keyboard behind an open form.
        let tab_asks = self
            .sessions
            .read(cx)
            .active()
            .is_some_and(|tab| tab.read(cx).is_asking(cx));
        let form_is_open = window.has_active_dialog(cx) && self.palette.is_none() && !tab_asks;
        if form_is_open && command != Command::Quit {
            return;
        }
        // Closing gives the keyboard back, which a command may pass on.
        let palette_was_open = self.close_palette(window, cx);
        match command {
            Command::OpenCommandPalette if palette_was_open => {}
            Command::OpenCommandPalette => {
                let offer = command_palette::Offer {
                    groups: vec![
                        command_palette::sessions(self.sessions.read(cx), cx),
                        command_palette::workspaces(self.workspaces.read(cx), cx),
                        command_palette::hosts(
                            self.hosts.read(cx),
                            |host| Command::Connect(host.id),
                            cx,
                        ),
                        command_palette::snippets(self, cx),
                        command_palette::port_forwards(
                            self.port_forwards.read(cx),
                            self.hosts.read(cx),
                            cx,
                        ),
                        command_palette::areas(),
                        command_palette::commands(self, cx),
                    ],
                    placeholder: command_palette::PLACEHOLDER,
                    nothing_found: "Nothing found".into(),
                    quick_connect: Some(QuickConnect {
                        hosts: self.hosts.clone(),
                        side: None,
                    }),
                };
                self.open_palette(offer, window, cx);
            }
            Command::NewSession => self.offer_targets(None, window, cx),
            Command::NewLocalShell => self
                .sessions
                .update(cx, |sessions, cx| sessions.open_shell(window, cx)),
            Command::SplitRight => self.offer_split(Side::Right, window, cx),
            Command::SplitBelow => self.offer_split(Side::Below, window, cx),
            Command::Split(side, target) => {
                if let PaneTarget::Host(host) = &target
                    && self.hosts.read(cx).obstacle(host, cx).is_some()
                {
                    return self.show_obstacle(host.id, window, cx);
                }
                self.sessions.update(cx, |sessions, cx| {
                    sessions.split(side, target, window, cx);
                });
            }
            Command::MoveToNewTab => self.sessions.update(cx, |sessions, cx| {
                if let Some(id) = sessions.active_terminal(cx).map(TerminalPane::id) {
                    sessions.move_to_new_tab(id, window, cx);
                }
            }),
            Command::GoToTerminal(side) => self.sessions.update(cx, |sessions, cx| {
                let tab = sessions.active().map(|tab| tab.read(cx));
                if let Some(id) = tab.and_then(|tab| tab.neighbour(side, cx)) {
                    sessions.show_terminal(id, window, cx);
                }
            }),
            Command::ToggleFocusMode => {
                if let Some(tab) = self.sessions.read(cx).active().cloned() {
                    tab.update(cx, |tab, cx| {
                        let view = match tab.view() {
                            WorkspaceView::Split => WorkspaceView::Focus,
                            WorkspaceView::Focus => WorkspaceView::Split,
                        };
                        tab.set_view(view, cx);
                    });
                }
            }
            Command::ToggleBroadcast => {
                if let Some(tab) = self.sessions.read(cx).active().cloned() {
                    tab.update(cx, |tab, cx| tab.toggle_broadcast(window, cx));
                }
            }
            Command::SaveWorkspace => {
                let tab = self.sessions.read(cx).active().cloned();
                if let Some(tab) = tab.filter(|tab| tab.read(cx).can_be_saved(cx)) {
                    save_workspace(&tab, &self.context(), window, cx);
                }
            }
            Command::OpenWorkspace(id) => self.sessions.update(cx, |sessions, cx| {
                sessions.open_workspace(id, window, cx);
            }),
            Command::CloseTerminal => self.sessions.update(cx, |sessions, cx| {
                if let Some(id) = sessions.active_terminal(cx).map(TerminalPane::id) {
                    sessions.close_terminal(id, window, cx);
                }
            }),
            Command::OpenAnotherSession => {
                if let Some(host) = self.host_with_session(cx) {
                    self.sessions
                        .update(cx, |sessions, cx| sessions.open_another(&host, window, cx));
                }
            }
            Command::NewHost => {
                let area = self.show_with_side_panel::<HostsArea>(window, cx);
                area.update(cx, |area, cx| area.new_host(window, cx));
            }
            Command::ImportHosts => {
                let (index, area) = self.find_area::<HostsArea>();
                self.show_area(index, window, cx);
                area.update(cx, |area, cx| area.import_hosts(window, cx));
            }
            Command::InsertSnippet(id) => {
                let Some(snippet) = self.snippets.read(cx).get(id, cx).cloned() else {
                    return;
                };
                match self.terminal_for_snippet(cx).cloned() {
                    Some(terminal) => {
                        insert_or_offer_to_run(&snippet, terminal, &self.context(), window, cx);
                    }
                    None => {
                        let area = self.show_with_side_panel::<SnippetsArea>(window, cx);
                        area.update(cx, |area, cx| area.select(id, window, cx));
                    }
                }
            }
            Command::NewSnippet => {
                let area = self.show_with_side_panel::<SnippetsArea>(window, cx);
                area.update(cx, |area, cx| area.edit_new(window, cx));
            }
            Command::AnswerKeyRequest => {
                let terminal = self.sessions.read(cx).active_terminal(cx);
                if let Some(pane) = terminal.and_then(TerminalPane::session).cloned() {
                    pane.update(cx, |pane, cx| pane.focus_key_request(window, cx));
                }
            }
            Command::CloseTab => self.sessions.update(cx, |sessions, cx| {
                if let Some(tab) = sessions.active().map(Entity::entity_id) {
                    sessions.ask_to_close(tab, window, cx);
                }
            }),
            Command::ToggleSidePanel => {
                if self.side_panel(cx).is_some() {
                    self.toggle_side_panel(cx);
                }
            }
            Command::ShowArea(index) => self.show_area(index, window, cx),
            Command::ShowKeys => {
                let (index, area) = self.find_area::<KeysArea>();
                self.show_area(index, window, cx);
                area.update(cx, KeysArea::show_my_keys);
            }
            Command::ShowIdentity(id) => {
                let area = self.show_with_side_panel::<KeysArea>(window, cx);
                area.update(cx, |area, cx| area.show_identity(id, window, cx));
            }
            Command::NewIdentity => {
                let area = self.show_with_side_panel::<KeysArea>(window, cx);
                area.update(cx, |area, cx| area.new_identity(window, cx));
            }
            Command::NewPortForward => {
                let area = self.show_with_side_panel::<ForwardingArea>(window, cx);
                area.update(cx, |area, cx| area.new_port_forward(window, cx));
            }
            Command::ShowHostKeys {
                address,
                port,
                jump_host,
            } => {
                let area = self.show_with_side_panel::<KeysArea>(window, cx);
                area.update(cx, |area, cx| {
                    area.show_host_keys(&address, port, jump_host, window, cx);
                });
            }
            Command::Connect(id) => {
                let Some(host) = self.hosts.read(cx).get(id, cx).cloned() else {
                    return;
                };
                if self.sessions.read(cx).obstacle(&host, cx).is_some() {
                    self.show_obstacle(id, window, cx);
                } else {
                    self.sessions
                        .update(cx, |sessions, cx| sessions.connect(&host, window, cx));
                }
            }
            Command::TogglePortForward(id) => {
                let forwards = self.port_forwards.read(cx);
                if !forwards.state(id).goes_on() && forwards.obstacle(id, cx).is_some() {
                    // The side panel tells why.
                    let area = self.show_with_side_panel::<ForwardingArea>(window, cx);
                    area.update(cx, |area, cx| area.select(id, window, cx));
                } else {
                    self.port_forwards
                        .update(cx, |forwards, cx| forwards.toggle(id, window, cx));
                }
            }
            Command::QuickConnect(target, side) => {
                let hosts = self.hosts.read(cx);
                if let Some(host) = hosts.for_target(&target, cx) {
                    return self.run(open_host(host, side), window, cx);
                }
                match hosts.keys_by_use(cx).as_slice() {
                    [] => self.connect_with(target, None, side, window, cx),
                    [key] => self.connect_with(target, Some(key.id), side, window, cx),
                    keys => {
                        let offer = command_palette::Offer {
                            groups: vec![command_palette::keys(&target, side, keys)],
                            placeholder: "Find a key",
                            nothing_found: "No key found".into(),
                            quick_connect: None,
                        };
                        self.open_palette(offer, window, cx);
                    }
                }
            }
            Command::ConnectWith(target, key, side) => {
                self.connect_with(target, key, side, window, cx);
            }
            Command::ShowTerminal(id) => self
                .sessions
                .update(cx, |sessions, cx| sessions.show_terminal(id, window, cx)),
            Command::Lock => unreachable!("has returned above"),
            Command::Quit => self.request_close(window, cx),
        }
        cx.notify();
    }

    /// Opens the Command Palette with all that a new terminal can be for. With a side, it
    /// comes there beside the active one, or else into a new tab.
    fn offer_targets(&mut self, side: Option<Side>, window: &mut Window, cx: &mut Context<Self>) {
        let has_hosts = self.hosts.read(cx).list(cx).next().is_some();
        let then = |target| match (side, target) {
            (Some(side), target) => Command::Split(side, target),
            (None, PaneTarget::Host(host)) => Command::Connect(host.id),
            (None, PaneTarget::LocalShell) => Command::NewLocalShell,
        };
        let offer = command_palette::Offer {
            groups: command_palette::targets(self, then, cx),
            placeholder: "Find a host",
            nothing_found: match has_hosts {
                false => format!("{NO_HOSTS}. {NO_HOSTS_HINT}").into(),
                true => "No host found".into(),
            },
            quick_connect: Some(QuickConnect {
                hosts: self.hosts.clone(),
                side,
            }),
        };
        self.open_palette(offer, window, cx);
    }

    fn offer_split(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.sessions.read(cx).active();
        if tab.is_some_and(|tab| tab.read(cx).can_split(side)) {
            self.offer_targets(Some(side), window, cx);
        }
    }

    /// Shows the Host, because nobody can log in to it. The side panel tells why.
    fn show_obstacle(&mut self, host: HostId, window: &mut Window, cx: &mut Context<Self>) {
        let area = self.show_with_side_panel::<HostsArea>(window, cx);
        area.update(cx, |area, cx| area.select(host, window, cx));
    }

    /// Every time in a new terminal.
    fn connect_with(
        &self,
        target: QuickTarget,
        key: Option<KeyId>,
        side: Option<Side>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host = Host {
            name: target.address.clone(),
            address: target.address,
            port: target.port,
            login: HostLogin::Own(Login {
                user: target.user,
                key,
                password: None,
            }),
            last_used: Some(SystemTime::now()),
            ..blank_host()
        };
        self.sessions.update(cx, |sessions, cx| {
            let target = PaneTarget::Host(Box::new(host));
            match side {
                Some(side) => sessions.split(side, target, window, cx),
                None => sessions.open(target, window, cx),
            }
        });
    }

    /// Closes the window, with which the app ends. Waits for what
    /// [`Self::has_to_wait`] names and for the sync, but not forever.
    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_question.is_some() || self.closing.is_some() {
            return;
        }
        self.close_palette(window, cx);
        let limit = if self.has_to_wait(cx) {
            QUIT_LIMIT
        } else if self.sync.read(cx).is_syncing() {
            SYNC_QUIT_LIMIT
        } else {
            return self.close_or_ask(window, cx);
        };
        self.closing = Some(cx.spawn_in(window, async move |app_window, cx| {
            cx.background_executor().timer(limit).await;
            // Fails when the window is gone.
            let _ = app_window.update_in(cx, |app_window, window, cx| {
                if app_window.vault.read(cx).is_deleting_key() {
                    // The event about it ends the closing.
                    return app_window
                        .vault
                        .update(cx, VaultState::stop_waiting_for_deletion);
                }
                app_window.closing = None;
                app_window.close_or_ask(window, cx);
            });
        }));
    }

    /// Whether a Session is connected, a Local Shell or a Port Forward runs, or a Recovery
    /// Code, a half filled form, an unfinished import or an unfinished Backup would be lost.
    fn has_reason_to_ask(&self, cx: &App) -> bool {
        let mut terminals = self.sessions.read(cx).terminals(cx);
        terminals.any(|terminal| terminal.is_live(cx))
            || self.port_forwards.read(cx).active() > 0
            || self.vault.read(cx).has_unconfirmed_code()
            || self.vault.read(cx).is_saving_backup()
            || !self.context().unsaved_input(cx).is_empty()
    }

    /// Asks before closing if there is a reason to.
    fn close_or_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_reason_to_ask(cx) {
            return close(window, cx);
        }
        // It may be minimized. On Windows this simulates a press of Alt, which an
        // active window would take for a part of a shortcut.
        if !window.is_window_active() {
            window.activate_window();
        }
        let (_, hosts_area) = self.find_area::<HostsArea>();
        let hosts_changes = cx.observe_in(&hosts_area, window, |app_window, _, window, cx| {
            app_window.review_close_question(window, cx);
        });
        let (_, keys_area) = self.find_area::<KeysArea>();
        let keys_changes = cx.observe_in(&keys_area, window, |app_window, _, window, cx| {
            app_window.review_close_question(window, cx);
        });
        let (_, snippets_area) = self.find_area::<SnippetsArea>();
        let snippets_changes =
            cx.observe_in(&snippets_area, window, |app_window, _, window, cx| {
                app_window.review_close_question(window, cx);
            });
        let (_, forwarding_area) = self.find_area::<ForwardingArea>();
        let forwarding_changes =
            cx.observe_in(&forwarding_area, window, |app_window, _, window, cx| {
                app_window.review_close_question(window, cx);
            });
        let running_changes =
            cx.observe_in(&self.port_forwards, window, |app_window, _, window, cx| {
                app_window.review_close_question(window, cx);
            });
        let terminals: Vec<_> = self.sessions.read(cx).terminals(cx).cloned().collect();
        let changes = terminals
            .iter()
            .map(|terminal| terminal.observe(window, cx, Self::review_close_question));
        let changes: Vec<_> = changes.collect();
        let changes = changes.into_iter();
        self.close_question = Some(CloseQuestion {
            _changes: changes
                .chain([
                    hosts_changes,
                    keys_changes,
                    snippets_changes,
                    forwarding_changes,
                    running_changes,
                ])
                .collect(),
            dialog: ask_to_close(self, window, cx),
        });
        cx.notify();
    }

    /// Takes the question back when there is nothing left to ask. But the question
    /// of a Host would get the keys meant for this one.
    fn review_close_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab_waits = self
            .sessions
            .read(cx)
            .active()
            .is_some_and(|tab| tab.read(cx).waits(cx));
        let host_waits = tab_waits || self.port_forwards.read(cx).needs_answer();
        if !host_waits && !self.has_reason_to_ask(cx) {
            self.keep_open(window, cx);
        }
    }

    fn keep_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(question) = self.close_question.take() {
            self.close_dialog(question.dialog, window, cx);
            cx.notify();
        }
    }

    fn open_palette(
        &mut self,
        offer: command_palette::Offer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let app_window = cx.weak_entity();
        self.palette = Some(command_palette::open(offer, app_window, window, cx));
    }

    /// Returns whether it was open.
    pub(crate) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(palette) = self.palette.take() else {
            return false;
        };
        self.close_dialog(palette, window, cx);
        true
    }

    fn close_dialog(&self, dialog: DialogId, window: &mut Window, cx: &mut Context<Self>) {
        window.close_dialog_by_id(dialog, cx);
        self.sessions
            .update(cx, |sessions, cx| sessions.review_questions(window, cx));
    }

    /// The Host that the window is about, if it has a Session and can have another.
    pub(crate) fn host_with_session(&self, cx: &App) -> Option<Host> {
        let host = self.side_panel(cx)?.host(cx)?;
        let has_access = self.hosts.read(cx).obstacle(&host, cx).is_none();
        let has_session = self.sessions.read(cx).has_session(host.id, cx);
        (has_session && has_access).then_some(host)
    }

    /// The Area with this view, and its index in [`AREAS`].
    fn find_area<V: Render>(&self) -> (usize, Entity<V>) {
        let mut views = self.area_views.iter().enumerate();
        let area = views.find_map(|(index, view)| {
            let area = view.clone()?.downcast::<V>().ok()?;
            Some((index, area))
        });
        area.expect("there is an Area with this view")
    }

    /// Changes the Area behind the tab "Vault". What the last one tells about a
    /// deletion goes.
    fn choose_area(&mut self, index: usize, cx: &mut Context<Self>) {
        if index != self.area {
            let (_, hosts_area) = self.find_area::<HostsArea>();
            hosts_area.update(cx, HostsArea::forget_deleted);
            let (_, keys_area) = self.find_area::<KeysArea>();
            keys_area.update(cx, KeysArea::forget_deleted);
            let (_, snippets_area) = self.find_area::<SnippetsArea>();
            snippets_area.update(cx, SnippetsArea::forget_deleted);
            let (_, forwarding_area) = self.find_area::<ForwardingArea>();
            forwarding_area.update(cx, ForwardingArea::forget_deleted);
            // One of the areas shows them.
            self.sync.update(cx, SyncState::refresh_devices);
        }
        self.area = index;
        cx.notify();
    }

    fn show_area(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_area(index, cx);
        self.sessions
            .update(cx, |sessions, cx| sessions.show(None, window, cx));
    }

    /// Shows the Area with this view, and its side panel.
    fn show_with_side_panel<V: Render>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<V> {
        let (index, area) = self.find_area();
        self.side_panel_open = true;
        self.show_area(index, window, cx);
        cx.notify();
        area
    }

    /// Shows the settings at the section with this title.
    fn show_settings(&mut self, section: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (index, settings) = self.find_area::<SettingsArea>();
        self.show_area(index, window, cx);
        settings.read(cx).show(section, cx);
        cx.notify();
    }

    fn toggle_side_panel(&mut self, cx: &mut Context<Self>) {
        self.side_panel_open = !self.side_panel_open;
        cx.notify();
    }

    /// A title bar with nothing but the buttons of the window.
    fn empty_title_bar(cx: &Context<Self>) -> TitleBar {
        TitleBar::new()
            // Otherwise the button that GPUI Kit draws on Linux asks nobody.
            .on_close_window(cx.listener(|app_window, _, window, cx| {
                app_window.request_close(window, cx);
            }))
    }

    fn title_bar(&mut self, has_side_panel: bool, cx: &Context<Self>) -> TitleBar {
        let sessions = self.sessions.read(cx);
        let shown = sessions.active();
        let position = |tab| sessions.tabs().iter().position(|other| other == tab);
        let shown_position = shown.and_then(position);
        let shown = shown.map(Entity::entity_id);
        if shown != self.revealed {
            self.revealed = shown;
            if let Some(position) = shown_position {
                self.tabs_scroll.scroll_to_item(position);
            }
        }

        let vault = Tab::new()
            .label("Vault")
            .prefix(Icon::new(IconName::Lock).size(tokens::FONT_SIZE_L))
            .on_click(self.show_on_click(None))
            .capture_any_mouse_down(leave_keyboard);
        let insert_after = self.drops_after;
        let drop_color = cx.theme().drop_target;
        let tabs = sessions.tabs().iter().enumerate().map(|(index, tab)| {
            let id = tab.entity_id();
            let drag = TabDrag(tab.clone());
            let group = SharedString::from(format!("tab-{index}"));
            let tab = tab.read(cx);
            let title = tab.title(cx);
            Tab::new()
                .label(title.clone())
                .prefix(state_mark(tab, cx))
                .suffix(
                    div()
                        .flex()
                        .items_center()
                        .gap(tokens::SPACE_XS)
                        .when(tab.is_changed(cx), |suffix| suffix.child(changed_mark()))
                        .when(tab.is_production(cx), |suffix| {
                            suffix.child(ProductionMark::new("production").short())
                        })
                        .child(
                            Button::new("close")
                                .small()
                                .ghost()
                                .icon(IconName::Close)
                                .accessibility_label(format!("Close {title}"))
                                .on_click(self.close_on_click(id)),
                        ),
                )
                .tooltip(TruncatedText::tooltip("tab-title", title.clone()))
                .on_click(self.show_on_click(Some(id)))
                .on_drag(drag, move |_, _, _, cx| {
                    let title = title.clone();
                    cx.new(|_| TabDragPreview(title))
                })
                // Every tab hears of every move.
                .on_drag_move(
                    cx.listener(|app_window, event: &DragMoveEvent<TabDrag>, _, cx| {
                        let position = event.event.position;
                        let after = position.x > event.bounds.center().x;
                        if event.bounds.contains(&position) && app_window.drops_after != after {
                            app_window.drops_after = after;
                            cx.notify();
                        }
                    }),
                )
                .on_drop(cx.listener(move |app_window, drag, _, cx| {
                    app_window.drop_tab(drag, index, cx);
                }))
                .group(group.clone())
                // Shows where a dragged tab would go.
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .w(px(2.))
                        .map(|line| match insert_after {
                            true => line.right_0(),
                            false => line.left_0(),
                        })
                        .group_drag_over::<TabDrag>(group, move |line| line.bg(drop_color)),
                )
                .capture_any_mouse_down(leave_keyboard)
                .on_aux_click({
                    let close = self.close_on_click(id);
                    move |event, window, cx| {
                        if event.is_middle_click() {
                            close(event, window, cx);
                        }
                    }
                })
        });
        let action = match self.side_panel_open {
            true => "Hide side panel",
            false => "Show side panel",
        };
        let toggle = Button::new("toggle-side-panel")
            .ghost()
            .small()
            .icon(IconName::PanelRight)
            .tooltip(with_keys(action, &Command::ToggleSidePanel, cx))
            .disabled(!has_side_panel)
            .on_click(cx.listener(|app_window, _, _, cx| app_window.toggle_side_panel(cx)));
        // In a bar of its own the Vault stays when the others scroll.
        let vault = TabBar::new("vault-tab")
            .folder()
            .when(shown.is_none(), |bar| bar.selected_index(0))
            .child(vault.text_size(tokens::FONT_SIZE_M));
        let tabs = TabBar::new("window-tabs")
            .folder()
            .track_scroll(&self.tabs_scroll)
            .max_width(tokens::TAB_MAX_WIDTH)
            .when_some(shown_position, TabBar::selected_index)
            .children(tabs.map(|tab| tab.text_size(tokens::FONT_SIZE_M)));
        let new_session = Button::new("new-session")
            .small()
            .ghost()
            .icon(IconName::Plus)
            .accessibility_label("New session")
            .tooltip(with_keys("New session", &Command::NewSession, cx))
            .on_click(|_, window, cx| {
                window.dispatch_action(Box::new(Run(Command::NewSession)), cx);
            });
        Self::empty_title_bar(cx)
            .child(
                div()
                    // Without a width of its own, many tabs would push the window
                    // buttons out.
                    .w_0()
                    .flex_1()
                    .flex()
                    // Windows takes a click on anything else for the title bar. On
                    // the tabs themselves, this would keep the wheel from the bar.
                    .child(div().flex_none().occlude().child(vault))
                    .child(div().min_w_0().occlude().child(tabs))
                    .child(
                        div()
                            .flex_none()
                            .self_center()
                            .px(tokens::SPACE_XS)
                            .occlude()
                            .child(new_session),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .px(tokens::SPACE_S)
                    .occlude()
                    .child(toggle),
            )
    }

    /// Moves the dragged tab to the side of the one at `index` where the pointer is.
    fn drop_tab(&self, TabDrag(dragged): &TabDrag, index: usize, cx: &mut Context<Self>) {
        let target = index + usize::from(self.drops_after);
        self.sessions.update(cx, |sessions, cx| {
            let from = sessions.tabs().iter().position(|tab| tab == dragged);
            if let Some(from) = from {
                // Its old place closes first.
                let to = target - usize::from(target > from);
                sessions.reorder(from + 1, to + 1, cx);
            }
        });
    }

    fn show_on_click(
        &self,
        tab: Option<EntityId>,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + use<> {
        let sessions = self.sessions.clone();
        move |_, window, cx| sessions.update(cx, |sessions, cx| sessions.show(tab, window, cx))
    }

    fn close_on_click(&self, tab: EntityId) -> impl Fn(&ClickEvent, &mut Window, &mut App) + use<> {
        let sessions = self.sessions.clone();
        move |_, window, cx| {
            // The click is not for the tab, which would show it.
            cx.stop_propagation();
            sessions.update(cx, |sessions, cx| sessions.ask_to_close(tab, window, cx));
        }
    }

    fn areas(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let area = &AREAS[self.area];
        let content = match &self.area_views[self.area] {
            Some(view) => view.clone().into_any_element(),
            None => EmptyState::new("upcoming", format!("Upcoming: {}", area.name), area.purpose)
                .icon(area.icon)
                .into_any_element(),
        };
        div()
            .size_full()
            .flex()
            .child(self.navigation(window, cx))
            .child(div().flex_1().min_w_0().child(content))
            .into_any_element()
    }

    /// The panel for what is shown now, unless it is an Area without one.
    pub(crate) fn side_panel(&self, cx: &App) -> Option<SidePanel> {
        let beside_terminal = |subject| {
            SidePanel::new(self.context(), subject).with_snippets(self.snippets_panel.clone())
        };
        let subject = match self.sessions.read(cx).active_terminal(cx) {
            Some(TerminalPane::Session(pane)) => {
                return Some(beside_terminal(Subject::Session(pane.clone())));
            }
            Some(TerminalPane::LocalShell(pane)) => {
                return Some(beside_terminal(Subject::Shell(pane.clone())));
            }
            None => {
                let area = self.area_views[self.area].clone()?;
                match area.downcast::<HostsArea>() {
                    // The preview needs the room.
                    Ok(hosts) if hosts.read(cx).is_importing() => return None,
                    Ok(hosts) => Subject::Host(hosts),
                    Err(area) => match area.downcast::<KeysArea>() {
                        Ok(keys) if keys.read(cx).is_importing_host_keys() => return None,
                        Ok(keys) => Subject::Key(keys),
                        Err(area) => match area.downcast::<SnippetsArea>() {
                            Ok(snippets) => Subject::Snippet(snippets),
                            Err(area) => Subject::PortForward(area.downcast().ok()?),
                        },
                    },
                }
            }
        };
        Some(SidePanel::new(self.context(), subject))
    }

    fn context(&self) -> AreaContext {
        AreaContext {
            hosts: self.hosts.clone(),
            identities: self.identities.clone(),
            port_forwards: self.port_forwards.clone(),
            snippets: self.snippets.clone(),
            workspaces: self.workspaces.clone(),
            sessions: self.sessions.clone(),
            vault: self.vault.clone(),
            sync: self.sync.clone(),
        }
    }

    fn navigation(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let forwarding = self.find_area::<ForwardingArea>().0;
        let ended = self.port_forwards.read(cx).needs_user();
        let areas = |at_bottom| {
            let areas = AREAS.iter().enumerate();
            let areas = areas.filter(move |(_, area)| area.at_bottom == at_bottom);
            areas.map(|(index, area)| {
                SidebarMenuItem::new(area.name)
                    .id(area.name)
                    .icon(Icon::new(area.icon))
                    .text_size(tokens::FONT_SIZE_M)
                    .active(index == self.area)
                    .when(ended && index == forwarding, |item| {
                        let label = format!("{}, a port forward has stopped by itself", area.name);
                        item.accessibility_label(label).suffix(|_, _| {
                            Icon::new(IconName::TriangleAlert)
                                .size(tokens::FONT_SIZE_M)
                                .text_color(Hsla::from(tokens::DANGER))
                        })
                    })
                    .on_click(cx.listener(move |app_window, _, _, cx| {
                        app_window.choose_area(index, cx);
                    }))
            })
        };
        let sync = self.sync_indicator.read(cx).shown().map(|shown| {
            SidebarMenuItem::new(shown.text())
                .id("sync-indicator")
                .icon(Icon::new(shown.icon()))
                .text_size(tokens::FONT_SIZE_M)
                .when(shown.is_problem(), |item| {
                    item.text_color(Hsla::from(tokens::DANGER))
                })
                .on_click(cx.listener(|app_window, _, window, cx| {
                    app_window.show_settings(settings_area::SYNC, window, cx);
                }))
        });
        let top = SidebarMenu::new().children(areas(false));
        let bottom = SidebarMenu::new().children(sync).children(areas(true));
        Sidebar::new("navigation")
            .collapsible(SidebarCollapsible::None)
            .w(tokens::NAVIGATION_WIDTH)
            .child(top)
            .footer(bottom.w_full().render("navigation-bottom", window, cx))
    }
}

impl Render for AppWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            // An input method may keep the press of a key to itself.
            .capture_key_up(cx.listener(|app_window, _, _, cx| {
                app_window.auto_locker.update(cx, |locker, cx| {
                    locker.handle_input(SystemTime::now(), cx);
                });
            }))
            .child(AutoLocker::mouse_listener(&self.auto_locker))
            .child(self.content(window, cx))
    }
}

impl AppWindow {
    fn content(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        look_for_dialogs(window, cx);
        let screen = match &self.screen {
            Screen::Open => return self.app(window, cx),
            Screen::Starting => None,
            Screen::Setup(setup) => Some(setup.clone().into_any_element()),
            Screen::Locked(lock_screen) => Some(lock_screen.clone().into_any_element()),
            Screen::NewRecoveryCode { view, .. } => Some(
                div()
                    .size_full()
                    .flex()
                    .child(view.clone())
                    .into_any_element(),
            ),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(Self::empty_title_bar(cx))
            .children(self.unsaved_notice(cx))
            .children(self.failed_backup_notice(cx))
            .children(clipboard_notice(cx))
            .children(self.key_notice(cx))
            .children(self.ended_approval_notice(cx))
            .child(div().flex_1().min_h_0().children(screen))
            .into_any_element()
    }

    /// What the window shows while the Vault is open.
    fn app(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let active = self.sessions.read(cx).active().cloned();
        let asking = active
            .as_ref()
            .is_some_and(|tab| tab.read(cx).is_asking(cx));
        let other_dialog = self.palette.is_some() || self.close_question.is_some();
        let content = match active {
            Some(tab) => tab.into_any_element(),
            None => self.areas(window, cx),
        };
        let side_panel = self.side_panel(cx);
        let title_bar = self.title_bar(side_panel.is_some(), cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            // The question concerns one tab only, so the others stay in reach. A
            // click there would go through any other dialog, though.
            .child(match asking && !other_dialog {
                true => above_dialogs(div().flex_none().child(title_bar)).into_any_element(),
                false => title_bar.into_any_element(),
            })
            // The palette covers the title bar, so the window gets its buttons
            // and the place to move it by once more.
            .when(self.palette.is_some(), |this| {
                let title_bar = Self::empty_title_bar(cx)
                    .bg(gpui_kit::transparent_black())
                    .border_color(gpui_kit::transparent_black());
                let title_bar = div().absolute().top_0().left_0().w_full().child(title_bar);
                this.child(above_dialogs(title_bar.id("window-buttons")))
            })
            .children(self.unsaved_notice(cx))
            .children(self.failed_backup_notice(cx))
            .children(clipboard_notice(cx))
            .children(self.key_notice(cx))
            .children(self.quick_unlock_notice(cx))
            .children(self.ended_approval_notice(cx))
            .children(self.new_device_notice(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(div().flex_1().min_w_0().child(content))
                    .children(side_panel.filter(|_| self.side_panel_open)),
            )
            .into_any_element()
    }

    /// Tells that a change of the Vault is lost.
    fn unsaved_notice(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let dismiss =
            Button::new("dismiss-unsaved-notice").on_click(cx.listener(|app_window, _, _, cx| {
                app_window.unsaved = None;
                cx.notify();
            }));
        Some(notice("unsaved-notice", self.unsaved.clone()?, dismiss))
    }

    /// Tells that there is no new Backup, until the user has seen it. Also after
    /// starting over, which may have relied on it.
    fn failed_backup_notice(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let dismiss = Button::new("dismiss-failed-backup-notice").on_click(cx.listener(
            |app_window, _, _, cx| {
                app_window.failed_backup = None;
                cx.notify();
            },
        ));
        let message = self.failed_backup.clone()?;
        Some(notice("failed-backup-notice", message, dismiss))
    }

    /// Tells what has gone wrong with the key in the credential store.
    fn key_notice(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let vault = self.vault.read(cx);
        let problems = vault.key_problems();
        let messages = problems.map(|problem| match problem {
            KeyProblem::NotStored if vault.sync_server().is_some() => {
                "The credential store of the system has not taken the key of the vault. After a \
                 restart, the vault is locked."
            }
            KeyProblem::NotStored => {
                "The credential store of the system has not taken the key of the vault. After a \
                 restart, CryTerm asks for the master password."
            }
            KeyProblem::OpensAfterRestart if vault.sync_server().is_some() => {
                "The key of the vault may still be in the credential store of the system. If you \
                 restart CryTerm, the vault may open without signing in. To prevent that, delete \
                 the entry of CryTerm there."
            }
            KeyProblem::OpensAfterRestart => {
                "The key of the vault may still be in the credential store of the system. If you \
                 restart CryTerm, the vault may open without the master password. To prevent \
                 that, delete the entry of CryTerm there."
            }
            KeyProblem::LeftBehind => {
                "An old key of the vault may still be in the credential store of the system. \
                 Delete the entry of CryTerm there."
            }
        });
        let message = messages.collect::<Vec<_>>().join(" ");
        if message.is_empty() {
            return None;
        }
        let dismiss =
            Button::new("dismiss-key-notice").on_click(cx.listener(|app_window, _, _, cx| {
                app_window
                    .vault
                    .update(cx, |vault, cx| vault.dismiss_key_problems(cx));
            }));
        Some(notice("key-notice", message, dismiss))
    }

    /// Tells that a new device still has no access.
    fn ended_approval_notice(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let dismiss = Button::new("dismiss-ended-approval-notice").on_click(cx.listener(
            |app_window, _, _, cx| {
                app_window.has_ended_approval = false;
                cx.notify();
            },
        ));
        let message = "The new device was not approved, because the vault was locked. Begin again \
                       on the new device.";
        self.has_ended_approval
            .then(|| notice("ended-approval-notice", message, dismiss))
    }

    /// Tells that a new device waits. Only a click opens the dialog, because the user may
    /// be typing in a terminal.
    fn new_device_notice(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let request = self.sync.read(cx).request()?;
        let compare = Button::new("compare-with-new-device").on_click(
            cx.listener(move |app_window, _, window, cx| app_window.approve(request, window, cx)),
        );
        let dismiss = Button::new("dismiss-new-device-notice").on_click(cx.listener(
            move |app_window, _, _, cx| {
                app_window
                    .sync
                    .update(cx, |sync, cx| sync.forget_request(request, cx));
            },
        ));
        let notice = notice(
            "new-device-notice",
            "A new device wants your vault. Only go on if you have it in front of you.",
            dismiss,
        );
        Some(notice.child(compare.small().label("Compare…")))
    }

    fn approve(&mut self, request: ApprovalRequest, window: &mut Window, cx: &mut Context<Self>) {
        self.sync
            .update(cx, |sync, cx| sync.forget_request(request, cx));
        let access = self.vault.update(cx, |vault, cx| vault.access(cx));
        let (dialog, approval) = approval_dialog::open(access, request, window, cx);
        cx.subscribe_in(
            &approval,
            window,
            move |app_window, _, _: &DismissEvent, window, cx| {
                app_window.approval = None;
                app_window.close_dialog(dialog, window, cx);
            },
        )
        .detach();
        self.approval = Some(approval);
    }

    /// Offers to switch Quick Unlock on again, for example after a new Master Password.
    fn quick_unlock_notice(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        if !self.vault.read(cx).is_quick_unlock_offered() {
            return None;
        }
        let show_settings =
            Button::new("show-quick-unlock").on_click(cx.listener(|app_window, _, window, cx| {
                app_window.show_settings(settings_area::QUICK_UNLOCK, window, cx);
            }));
        let dismiss = Button::new("dismiss-quick-unlock-notice").on_click(cx.listener(
            |app_window, _, _, cx| {
                app_window
                    .vault
                    .update(cx, |vault, cx| vault.dismiss_quick_unlock_offer(cx));
            },
        ));
        // Also after a new start or a replacement of the Vault that has failed.
        let message = "Quick Unlock has been switched off. You can switch it on again in the \
                       settings.";
        let notice = notice("quick-unlock-notice", message, dismiss);
        Some(notice.child(show_settings.small().label("Show settings")))
    }
}

/// Shows the terminal of the Host, or always opens another one beside the active one.
fn open_host(host: &Host, side: Option<Side>) -> Command {
    match side {
        Some(side) => Command::Split(side, PaneTarget::Host(Box::new(host.clone()))),
        None => Command::Connect(host.id),
    }
}

/// A tooltip that also tells the shortcut of the command, if it has one.
fn with_keys(text: &str, command: &Command, cx: &App) -> String {
    match command.keys(cx) {
        Some(keys) => format!("{text} ({})", Kbd::format(&keys)),
        None => text.to_owned(),
    }
}

/// Closes the window once no secret is left in the clipboard. That needs the
/// window's event loop on Linux, where it may have to serve the text itself.
fn close(window: &mut Window, cx: &mut App) {
    let cleared = cx.update_global::<SecretClipboard, _>(|clipboard, cx| clipboard.cleared(cx));
    window
        .spawn(cx, async move |cx| {
            // Fails when the app quits.
            let _ = cleared.await;
            // Fails when the window is gone.
            let _ = cx.update(|window, _| window.remove_window());
        })
        .detach();
}

/// Tells that a secret was not copied, or may still be in the clipboard.
fn clipboard_notice(cx: &App) -> Option<impl IntoElement> {
    let message = match cx.global::<SecretClipboard>().problem()? {
        ClipboardProblem::NotCopied => "Nothing was copied. The clipboard cannot be reached.",
        ClipboardProblem::NotCleared => {
            "A secret may still be in the clipboard, which cannot be reached. \
             Copy something else to replace it."
        }
    };
    let dismiss = Button::new("dismiss-clipboard-notice").on_click(|_, _, cx| {
        cx.update_global::<SecretClipboard, _>(|clipboard, _| {
            clipboard.dismiss_problem();
        })
    });
    Some(notice("clipboard-notice", message, dismiss))
}

/// A bar above the content of the window or of a tab. It takes the keyboard from nobody, because the
/// reason for it may lie in the background.
pub(crate) fn notice(
    id: &'static str,
    message: impl Into<SharedString>,
    dismiss: Button,
) -> impl IntoElement + ParentElement {
    let message = message.into();
    div()
        .id(id)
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
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(tokens::DANGER)
                .child(message),
        )
        .child(dismiss.small().label("Dismiss"))
}

/// Draws a title bar above the dialogs. Nothing below it gets a press, or else
/// Windows takes its buttons for the backdrop of the dialog.
fn above_dialogs(title_bar: impl InteractiveElement + IntoElement) -> impl IntoElement {
    deferred(title_bar.occlude()).with_priority(ABOVE_DIALOGS)
}

/// Opens the question whether to close the window. It names everything that would
/// end or be lost. Only its main button means yes.
fn ask_to_close(
    app_window: &AppWindow,
    window: &mut Window,
    cx: &mut Context<AppWindow>,
) -> DialogId {
    let sessions = app_window.sessions.clone();
    let port_forwards = app_window.port_forwards.clone();
    let vault = app_window.vault.clone();
    let context = app_window.context();
    let app_window = cx.weak_entity();
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let cancel = || {
            let app_window = app_window.clone();
            move |window: &mut Window, cx: &mut App| {
                app_window
                    .update(cx, |app_window, cx| app_window.keep_open(window, cx))
                    .ok();
            }
        };
        let (confirm, escape, cancel) = (cancel(), cancel(), cancel());
        let live = sessions.read(cx).terminals(cx);
        let live = live.filter(|terminal| terminal.is_live(cx));
        let (sessions, shells): (Vec<_>, Vec<_>) = live.partition(|it| it.shell().is_none());
        let (title, answer) = question::to_end(&[
            Ending::sessions(sessions.len()),
            Ending::local_shells(shells.len()),
            Ending {
                verb: "stop",
                count: port_forwards.read(cx).active(),
                what: "port forward",
                answer: "Stop and quit",
            },
        ])
        .unwrap_or_else(|| ("Quit CryTerm?".to_owned(), "Quit"));
        let code = vault.read(cx).has_unconfirmed_code().then_some(
            "You have not confirmed your new recovery code yet. After quitting, CryTerm cannot \
             show it again.",
        );
        let input = context.unsaved_input(cx);
        let backup = vault
            .read(cx)
            .is_saving_backup()
            .then_some("Your backup is not finished yet. If you quit now, you may not have it.");
        let losses: Vec<_> = code.into_iter().chain(input).chain(backup).collect();
        alert
            .title(title)
            .when(!losses.is_empty(), |alert| {
                alert.description(losses.join(" "))
            })
            // An animated exit would go on above the next question.
            .entrance(DialogEntrance::None)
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
                        Button::new("keep-sessions")
                            .label("Cancel")
                            .on_click(move |_, window, cx| cancel(window, cx)),
                    )
                    .child(
                        Button::new("close-sessions")
                            .primary()
                            .label(answer)
                            .on_click(|_, window, cx| close(window, cx)),
                    ),
            )
    })
}

/// Leaves the keyboard with the terminal, for a press on a tab, which may end as a
/// drag or with another button, and on what lies above the terminal. GPUI Kit's
/// tab takes the keyboard before any handler of ours gets the press, unless this
/// happens in the capture phase.
pub(crate) fn leave_keyboard(_: &MouseDownEvent, window: &mut Window, _: &mut App) {
    window.prevent_default();
}

/// Tells that the Workspace of a tab is in the Vault in another way.
fn changed_mark() -> impl IntoElement {
    div()
        .id("changed")
        .test_support()
        .role(Role::Image)
        .aria_label("Changed since it was saved")
        .flex_none()
        .size(tokens::SPACE_XS)
        .rounded_full()
        .bg(Hsla::from(tokens::TEXT_MUTED))
}

/// Shows the state of the terminals beside the name of their tab, but first of all
/// whether one needs the user.
fn state_mark(tab: &WorkspaceTab, cx: &App) -> AnyElement {
    let mark = div()
        .id("state")
        .test_support()
        .role(Role::Image)
        .size(tokens::SPACE_S)
        .rounded_full();
    if tab.needs_answer(cx) {
        return mark
            .aria_label("Needs an answer")
            .bg(Hsla::from(tokens::TEXT))
            .into_any_element();
    }
    match tab.is_live(cx) {
        true => LiveDot::new("state").into_any_element(),
        false => mark
            .aria_label(tab.state_label(cx))
            .border_1()
            .border_color(Hsla::from(tokens::TEXT_MUTED))
            .into_any_element(),
    }
}
