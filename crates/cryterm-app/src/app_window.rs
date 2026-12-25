use std::{mem, path::PathBuf, time::SystemTime};

use cryterm_sync::{ApprovalRequest, Stopped};
use cryterm_ui::{LiveDot, ProductionMark, TruncatedText, tokens};
use cryterm_vault::{
    Host, HostId, HostLogin, KeyId, Login, RecoveryCode, Side, VaultError, WorkspaceView,
};
use gpui_kit::{
    AnyElement, AnyView, App, BorrowAppContext, Bounds, ClickEvent, Context, DismissEvent, Div,
    DragMoveEvent, ElementId, Entity, EntityId, Hsla, IntoElement, MouseDownEvent, Pixels, Render,
    Role, ScrollHandle, SharedString, Stateful, Subscription, Task, TestSupportExt, Window,
    anchored,
    assets::IconName,
    base::ElementExt,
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
use tokio::time::timeout;

use crate::{
    AREAS, AreaContext, AutoLocker, Command, FilesState, HostFiles, Hosts, Identities, PaneTarget,
    PortForwards, QuickTarget, Run, SecretClipboard, Sessions, Snippets, SyncEvent, SyncState,
    TerminalPane, VaultEvent, VaultPhase, VaultState, WorkspaceTab, Workspaces,
    approval_dialog::{self, ApprovalDialog},
    background::{QUIT_LIMIT, SYNC_QUIT_LIMIT},
    backup_texts::why_not_saved,
    closed_dialogs::look_for_dialogs,
    command_palette::{self, QuickConnect},
    file_texts,
    files_area::FilesArea,
    forwarding_area::ForwardingArea,
    hosts::blank_host,
    hosts_area::{HostsArea, NO_HOSTS, NO_HOSTS_HINT, production_mark},
    keys_area::KeysArea,
    lock_screen::LockScreen,
    open_tabs_keeper::OpenTabsKeeper,
    question::{self, Ending},
    recovery_code_view::{Confirmed, RecoveryCodeView, SYNCED_CODE_HINT},
    runtime,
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
    tab_drag::{DragPreview, TabDrag, TabDropPlace},
    transfers::Transfers,
    vault_state::{KeyProblem, explain},
    working_copies::{CopyProblem, WorkingCopies},
    workspace_tab::TabDropped,
};

/// Draws an element above the dialogs, of which at most two are open at a time.
/// The priorities of GPUI Kit rise by a thousand from dialog to dialog.
const ABOVE_DIALOGS: usize = 2500;

/// Of the line that shows between which tabs a dragged one goes.
const DROP_LINE_WIDTH: Pixels = px(2.);

/// How many changed files get a bar of their own.
const MOST_CHANGED_FILES: usize = 3;

/// Where a dragged tab goes on the one that is below the pointer.
#[derive(PartialEq)]
struct DropPlace {
    tab: EntityId,
    index: usize,
    place: TabDropPlace,
}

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
    files: Entity<HostFiles>,
    transfers: Entity<Transfers>,
    working_copies: Entity<WorkingCopies>,
    /// Files that are left from an earlier run could not be deleted.
    leftovers_stay: bool,
    /// How many go on and have stopped, and whether one asks, as the window shows it.
    shown_transfers: (usize, usize, bool),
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
    /// The view of every Area in [`AREAS`].
    area_views: Vec<AnyView>,
    tabs_scroll: ScrollHandle,
    /// The Command Palette while it is open.
    palette: Option<DialogId>,
    close_question: Option<CloseQuestion>,
    /// The user wants to quit while [`Self::has_to_wait`] or the sync. Ends the wait.
    closing: Option<Task<()>>,
    /// The window is about to close. Only [`Self::quit`] still waits.
    quitting: Option<Task<()>>,
    /// The user has just locked the open Vault with [`Command::Lock`].
    is_locked_by_hand: bool,
    /// The Vault was opened with a finger while the user was typing the Master
    /// Password. The rest of it must not reach a terminal.
    is_still_typing: bool,
    /// The tab that was last scrolled into view, because it was shown.
    revealed: Option<EntityId>,
    /// Where the dragged tab goes on the one below the pointer.
    drop_place: Option<DropPlace>,
    /// Where the shown tab or Area is, together with its side panel.
    content_area: Bounds<Pixels>,
    /// Whether the side panel is shown wherever there is one.
    side_panel_open: bool,
    /// Its other half beside every terminal. It also keeps which one is shown.
    snippets_panel: Entity<SnippetsPanel>,
    sync_indicator: Entity<SyncIndicator>,
    _subscriptions: [Subscription; 12],
}

impl AppWindow {
    /// Shows what is needed to open the Vault in `data_dir`, and after that the
    /// Hosts in it. Files of Hosts that other programs edit are in the folder
    /// `working_copies`.
    pub fn new(
        data_dir: PathBuf,
        working_copies: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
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
        let files = cx.new(|cx| HostFiles::new(hosts.clone(), sessions.clone(), cx));
        let transfers =
            cx.new(|cx| Transfers::new(files.clone(), hosts.clone(), sessions.clone(), window, cx));
        let working_copies = cx.new(|cx| {
            let (files, hosts, sessions) = (files.clone(), hosts.clone(), sessions.clone());
            WorkingCopies::new(working_copies, files, hosts, sessions, window, cx)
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
            files: files.clone(),
            transfers: transfers.clone(),
            working_copies: working_copies.clone(),
            vault: vault.clone(),
            sync: sync.clone(),
        };
        let area_views = AREAS
            .iter()
            .map(|area| (area.view)(context.clone(), window, cx));
        Self {
            area: 0,
            area_views: area_views.collect(),
            snippets_panel: cx.new(|cx| SnippetsPanel::new(context, window, cx)),
            tabs_scroll: ScrollHandle::new(),
            palette: None,
            close_question: None,
            closing: None,
            quitting: None,
            is_locked_by_hand: false,
            is_still_typing: false,
            revealed: None,
            drop_place: None,
            content_area: Bounds::default(),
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
                cx.observe_in(&sessions, window, |app_window, _, window, cx| {
                    app_window.let_files_ask(window, cx);
                }),
                cx.observe(&files, |_, _, cx| cx.notify()),
                cx.observe_in(&transfers, window, |app_window, _, window, cx| {
                    app_window.follow_transfers(window, cx);
                }),
                cx.observe_in(&working_copies, window, |app_window, _, window, cx| {
                    if app_window.close_question.is_some() {
                        app_window.review_close_question(window, cx);
                    }
                    cx.notify();
                }),
            ],
            sync_indicator,
            hosts,
            identities,
            port_forwards,
            snippets,
            workspaces,
            sessions,
            files,
            transfers,
            working_copies,
            leftovers_stay: false,
            shown_transfers: (0, 0, false),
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

    /// Ends all connections and what goes over them, without asking.
    fn end_connections(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.sessions
            .update(cx, |sessions, cx| sessions.close_all(window, cx));
        self.port_forwards
            .update(cx, |forwards, cx| forwards.stop_all(window, cx));
        self.transfers
            .update(cx, |transfers, cx| transfers.remove_all(window, cx));
        self.files
            .update(cx, |files, cx| files.close_all(window, cx));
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
        self.let_files_ask(window, cx);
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
        self.transfers
            .update(cx, |transfers, _| transfers.forget_dialog());
        self.working_copies
            .update(cx, |copies, _| copies.forget_dialog());
        // Hangs on the pointer above everything else, such as a tab with its name.
        cx.stop_active_drag(window);
        self.drop_place = None;
    }

    fn show_lock_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_dialogs_and_drags(window, cx);
        self.sessions
            .update(cx, |sessions, cx| sessions.lock(window, cx));
        self.port_forwards
            .update(cx, |forwards, cx| forwards.lock(window, cx));
        self.files.update(cx, |files, cx| files.lock(window, cx));
        self.transfers
            .update(cx, |transfers, _| transfers.set_may_ask(false));
        self.working_copies
            .update(cx, |copies, _| copies.set_may_ask(false));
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
        self.let_files_ask(window, cx);
        if self.is_still_typing {
            window.blur(cx);
        }
        cx.notify();
    }

    /// The connections for files may ask while the user sees what they are for.
    fn let_files_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (index, area) = self.find_area::<FilesArea>();
        let is_open = matches!(self.screen, Screen::Open);
        let is_visible = is_open && self.sessions.read(cx).active().is_none() && self.area == index;
        if is_visible {
            area.update(cx, |area, cx| area.start(window, cx));
        }
        self.files
            .update(cx, |files, cx| files.set_may_ask(is_visible, window, cx));
        self.transfers
            .update(cx, |transfers, _| transfers.set_may_ask(is_visible));
        // The user has just asked for the upload, in whatever tab.
        self.working_copies
            .update(cx, |copies, _| copies.set_may_ask(is_open));
    }

    /// The progress alone does not concern the window.
    fn follow_transfers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let transfers = self.transfers.read(cx);
        let shown = (
            transfers.active(),
            transfers.stopped(),
            transfers.needs_user(),
        );
        if self.shown_transfers != shown || transfers.has_waiting_question() {
            self.shown_transfers = shown;
            cx.notify();
        }
        if self.close_question.is_some() {
            self.review_close_question(window, cx);
        }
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

    pub fn files(&self) -> &Entity<HostFiles> {
        &self.files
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
                        command_palette::files_of_hosts(self.hosts.read(cx), cx),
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
            Command::BrowseFiles(id) => self.browse_files(id, window, cx),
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

    fn browse_files(&mut self, id: HostId, window: &mut Window, cx: &mut Context<Self>) {
        let hosts = self.hosts.read(cx);
        let sessions = self.sessions.read(cx);
        let of_session = || {
            let mut panes = sessions.sessions(cx).map(|pane| pane.read(cx).host());
            panes.find(|host| host.id == id)
        };
        // One from Quick Connect is only there.
        let Some(host) = hosts.get(id, cx).or_else(of_session).cloned() else {
            return;
        };
        let is_connected = self.files.read(cx).state(id) == FilesState::Connected;
        if !is_connected && hosts.get(id, cx).is_some() && hosts.obstacle(&host, cx).is_some() {
            return self.show_obstacle(id, window, cx);
        }
        let (index, area) = self.find_area::<FilesArea>();
        self.show_area(index, window, cx);
        area.update(cx, |area, cx| area.browse(&host, window, cx));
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
        if self.close_question.is_some() || self.closing.is_some() || self.quitting.is_some() {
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

    /// Whether a Session is connected, a Local Shell or a Port Forward runs, or an
    /// unfinished transfer, a change of an open file, a Recovery Code, a half filled form,
    /// an unfinished import or an unfinished Backup would be lost.
    fn has_reason_to_ask(&self, cx: &App) -> bool {
        let mut terminals = self.sessions.read(cx).terminals(cx);
        terminals.any(|terminal| terminal.is_live(cx))
            || self.port_forwards.read(cx).active() > 0
            || self.vault.read(cx).has_unconfirmed_code()
            || self.vault.read(cx).is_saving_backup()
            || self.transfers.read(cx).unfinished() > 0
            || self.working_copies.read(cx).with_changes() > 0
            || !self.context().unsaved_input(cx).is_empty()
    }

    /// Asks before closing if there is a reason to.
    fn close_or_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_reason_to_ask(cx) {
            return self.quit(window, cx);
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

    /// Removes what transfers have half done, finishes the uploads of open files and closes
    /// the window. A Host that does not answer holds that up only for a while.
    fn quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_open(window, cx);
        self.working_copies.update(cx, |copies, _| copies.give_up());
        self.transfers
            .update(cx, |transfers, cx| transfers.remove_all(window, cx));
        let (transfers, copies) = (self.transfers.read(cx), self.working_copies.read(cx));
        if !transfers.is_cleaning() && !copies.is_uploading() {
            return self.close(window, cx);
        }
        let (cleaned, uploaded) = (transfers.cleaned(), copies.uploaded());
        let ended = async { tokio::join!(cleaned, uploaded) };
        let ended = runtime::spawn(async { timeout(QUIT_LIMIT, ended).await.is_ok() });
        self.quitting = Some(cx.spawn_in(window, async move |app_window, cx| {
            ended.await;
            // Fails when the window is gone.
            let _ = app_window.update_in(cx, Self::close);
        }));
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.working_copies.update(cx, WorkingCopies::delete_all);
        close(window, cx);
    }

    /// Takes the question back when there is nothing left to ask. But the question
    /// of a Host would get the keys meant for this one.
    fn review_close_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab_waits = self
            .sessions
            .read(cx)
            .active()
            .is_some_and(|tab| tab.read(cx).waits(cx));
        let host_waits = tab_waits
            || self.port_forwards.read(cx).needs_answer()
            || self.files.read(cx).has_waiting_question(cx);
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
            let area = view.clone().downcast::<V>().ok()?;
            Some((index, area))
        });
        area.expect("there is an Area with this view")
    }

    /// Changes the Area behind the tab "Vault". What the last one tells about a
    /// deletion goes.
    fn choose_area(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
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
        self.let_files_ask(window, cx);
        cx.notify();
    }

    fn show_area(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_area(index, window, cx);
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
        let app_window = cx.weak_entity();
        let tabs = sessions.tabs().iter().enumerate().map(|(index, tab)| {
            let id = tab.entity_id();
            let (drag, below) = (TabDrag(tab.clone()), tab.clone());
            let app_window = app_window.clone();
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
                    // The one from an earlier drag does not count any more.
                    let _ = app_window.update(cx, |app_window, _| app_window.drop_place = None);
                    let title = title.clone();
                    cx.new(|_| DragPreview(title))
                })
                // Every tab hears of every move.
                .on_drag_move(cx.listener(
                    move |app_window, event: &DragMoveEvent<TabDrag>, _, cx| {
                        app_window.follow_tab(&below, index, event, cx);
                    },
                ))
                .on_drop(cx.listener(move |app_window, drag, window, cx| {
                    app_window.drop_tab(drag, id, window, cx);
                }))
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
                    .flex()
                    .items_center()
                    .gap(tokens::SPACE_XS)
                    .occlude()
                    .children(self.transfers_button(cx))
                    .child(toggle),
            )
    }

    /// Tells in every tab that something is copied or waits for the user.
    fn transfers_button(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let (active, stopped, needs_user) = self.shown_transfers;
        let host_asks = self.files.read(cx).needs_user();
        let forwards = self.port_forwards.read(cx).stopped();
        let texts = [
            (active, "transfer is running", "transfers are running"),
            (stopped, "transfer has stopped", "transfers have stopped"),
            (
                forwards,
                "port forward has stopped",
                "port forwards have stopped",
            ),
        ];
        let texts = texts.into_iter().filter(|(count, ..)| *count > 0);
        let texts = texts.map(|(count, one, several)| match count {
            1 => format!("1 {one}"),
            count => format!("{count} {several}"),
        });
        let question = host_asks.then(|| "A host asks you something".to_owned());
        let texts: Vec<_> = texts.chain(question).collect();
        if texts.is_empty() {
            return None;
        }
        let text = SharedString::from(texts.join(", "));
        let count = active + stopped + forwards;
        let is_about_files = active + stopped > 0 || host_asks;
        let button = Button::new("show-transfers")
            .small()
            .ghost()
            .icon(IconName::ArrowDownUp)
            .when(count > 0, |button| button.label(count.to_string()))
            .accessibility_label(text.clone())
            .tooltip(text)
            .when(needs_user || host_asks || forwards > 0, |button| {
                button.child(needs_answer_mark("needs-user"))
            })
            .on_click(cx.listener(move |app_window, _, window, cx| {
                if !is_about_files {
                    let (index, _) = app_window.find_area::<ForwardingArea>();
                    return app_window.show_area(index, window, cx);
                }
                let (index, area) = app_window.find_area::<FilesArea>();
                area.update(cx, FilesArea::show_transfers);
                app_window.show_area(index, window, cx);
            }));
        Some(button)
    }

    /// Notes where the dragged tab would go on the one below the pointer. Its outer
    /// quarters are for the order.
    fn follow_tab(
        &mut self,
        below: &Entity<WorkspaceTab>,
        index: usize,
        event: &DragMoveEvent<TabDrag>,
        cx: &mut Context<Self>,
    ) {
        let position = event.event.position;
        let bounds = event.bounds.intersect(&self.tabs_scroll.bounds());
        let over = below.entity_id();
        if !bounds.contains(&position) {
            // The pointer has left this one.
            if self.drop_place.as_ref().is_some_and(|it| it.tab == over) {
                self.drop_place = None;
                cx.notify();
            }
            return;
        }
        let TabDrag(dragged) = event.drag(cx);
        let from_center = position.x - bounds.center().x;
        let is_central = from_center.abs() < bounds.size.width / 4. && dragged != below;
        let mut area = self.content_area;
        if self.side_panel_open {
            // The panel that every terminal has, also if the shown Area has none.
            area.size.width -= tokens::SIDE_PANEL_WIDTH;
        }
        let below = below.read(cx);
        let side = is_central.then(|| below.side_for(dragged.read(cx), area));
        let place = match side.flatten() {
            Some(side) => TabDropPlace::Into {
                beside: below.active().id(),
                side,
            },
            None if from_center > px(0.) => TabDropPlace::After,
            None => TabDropPlace::Before,
        };
        let place = Some(DropPlace {
            tab: over,
            index,
            place,
        });
        if self.drop_place != place {
            self.drop_place = place;
            cx.notify();
        }
    }

    /// Shows where the dragged tab goes. A child of the tab could not cover it, because
    /// GPUI Kit gives it a place in the label.
    fn drop_mark(&self, window: &Window, cx: &App) -> Option<impl IntoElement + use<>> {
        let it = self.drop_place.as_ref().filter(|_| cx.has_active_drag())?;
        let tab = self.sessions.read(cx).tabs().get(it.index)?;
        let mut bounds = self.tabs_scroll.bounds_for_item(it.index)?;
        bounds.origin += self.tabs_scroll.offset();
        let mut bounds = bounds.intersect(&self.tabs_scroll.bounds());
        // The tabs may have moved since the pointer did.
        if tab.entity_id() != it.tab || !bounds.contains(&window.mouse_position()) {
            return None;
        }
        let mut color = cx.theme().drag_border;
        match it.place {
            TabDropPlace::Before => bounds.size.width = DROP_LINE_WIDTH,
            TabDropPlace::After => {
                bounds.origin.x = bounds.right() - DROP_LINE_WIDTH;
                bounds.size.width = DROP_LINE_WIDTH;
            }
            TabDropPlace::Into { .. } => color = cx.theme().drop_target,
        }
        let mark = div()
            .id("tab-drop-place")
            .test_support()
            .w(bounds.size.width)
            .h(bounds.size.height)
            .bg(color);
        let mark = deferred(anchored().position(bounds.origin).child(mark));
        // The title bar may be above the dialogs itself.
        Some(mark.with_priority(ABOVE_DIALOGS))
    }

    /// Moves the dragged tab beside the one it is dropped on or into it.
    fn drop_tab(
        &mut self,
        TabDrag(dragged): &TabDrag,
        onto: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The bar may have scrolled since the pointer moved.
        let place = self.drop_place.take().filter(|it| it.tab == onto);
        let Some(DropPlace { place, .. }) = place else {
            return;
        };
        self.sessions.update(cx, |sessions, cx| {
            let mut tabs = sessions.tabs().iter();
            let Some(index) = tabs.position(|tab| tab.entity_id() == onto) else {
                return;
            };
            let target = match place {
                TabDropPlace::Before => index,
                TabDropPlace::After => index + 1,
                TabDropPlace::Into { beside, side } => {
                    let dropped = TabDropped {
                        tab: dragged.clone(),
                        beside,
                        side,
                    };
                    let onto = sessions.tabs()[index].clone();
                    sessions.join_tabs(&onto, &dropped, window, cx);
                    return;
                }
            };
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
        let content = self.area_views[self.area].clone();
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
                let area = self.area_views[self.area].clone();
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
            files: self.files.clone(),
            transfers: self.transfers.clone(),
            working_copies: self.working_copies.clone(),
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
                    .on_click(cx.listener(move |app_window, _, window, cx| {
                        app_window.choose_area(index, window, cx);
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
        // One that has waited for a dialog, which is gone now.
        if self.files.read(cx).has_waiting_question(cx) && !window.has_active_dialog(cx) {
            let files = self.files.downgrade();
            window.defer(cx, move |window, cx| {
                // Fails when the window is gone.
                let _ = files.update(cx, |files, cx| files.review_questions(window, cx));
            });
        } else if self.transfers.read(cx).has_waiting_question() && !window.has_active_dialog(cx) {
            let transfers = self.transfers.downgrade();
            window.defer(cx, move |window, cx| {
                if !window.has_active_dialog(cx) {
                    // The same.
                    let _ = transfers.update(cx, |transfers, cx| transfers.ask(window, cx));
                }
            });
        } else if self.working_copies.read(cx).has_waiting_question()
            && !window.has_active_dialog(cx)
        {
            let copies = self.working_copies.downgrade();
            window.defer(cx, move |window, cx| {
                if !window.has_active_dialog(cx) {
                    // The same.
                    let _ = copies.update(cx, |copies, cx| copies.ask(window, cx));
                }
            });
        }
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
        let app_window = cx.entity();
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
            .children(self.leftovers_notice(cx))
            .children(self.changed_files(cx))
            .children(self.drop_mark(window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .on_prepaint(move |area, _, cx| {
                        app_window.update(cx, |app_window, _| app_window.content_area = area);
                    })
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

    /// Tells that files of Hosts are left from a run that has not ended as it should.
    fn leftovers_notice(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let count = self.working_copies.read(cx).leftovers();
        let are = match count {
            0 => return None,
            1 => "is",
            _ => "are",
        };
        let files = file_texts::count(count, "file");
        let message = match self.leftovers_stay {
            true => format!(
                "{files} from last time could not be deleted. Another program may still use them."
            ),
            false => format!(
                "{files} from last time {are} still on this device and may hold changes that were \
                 not uploaded."
            ),
        };
        let show = Button::new("show-leftovers").on_click(cx.listener(|app_window, _, _, cx| {
            app_window.working_copies.read(cx).show_leftovers(cx);
        }));
        let delete =
            Button::new("delete-leftovers").on_click(cx.listener(|app_window, _, _, cx| {
                let deleted = app_window
                    .working_copies
                    .update(cx, WorkingCopies::delete_leftovers);
                app_window.leftovers_stay = deleted.is_err();
            }));
        let dismiss =
            Button::new("dismiss-leftovers").on_click(cx.listener(|app_window, _, _, cx| {
                app_window
                    .working_copies
                    .update(cx, WorkingCopies::ignore_leftovers);
            }));
        let notice = notice("leftovers", message, dismiss)
            .child(show.small().label("Show files"))
            .child(delete.small().label("Delete"));
        Some(notice)
    }

    /// Offers to upload what other programs have saved. In every tab, because the user
    /// looks at the other program and not at the Area.
    fn changed_files(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let entries = self.working_copies.read(cx).list().iter();
        let entries: Vec<_> = entries.filter(|entry| entry.asks()).collect();
        if entries.len() > MOST_CHANGED_FILES {
            let message = format!("{} open files have changed.", entries.len());
            let show = Button::new("show-changed-files")
                .small()
                .label("Show in Files");
            let show = show.on_click(cx.listener(|app_window, _, window, cx| {
                let (index, _) = app_window.find_area::<FilesArea>();
                app_window.show_area(index, window, cx);
            }));
            let bar = bar("changed-files", message, tokens::TEXT).child(show);
            return vec![bar.into_any_element()];
        }
        let hosts = self.hosts.read(cx);
        let bars = entries.into_iter().map(|entry| {
            let (id, name) = (entry.id, entry.name());
            let host = &hosts.current(&entry.host, cx).name;
            let (message, color) = match entry.problem() {
                Some(CopyProblem::Upload(reason)) => (
                    format!("{name} was not uploaded to {host}. {reason}"),
                    tokens::DANGER,
                ),
                _ => (format!("{name} on {host} has changed."), tokens::TEXT),
            };
            let upload = Button::new("upload-changes")
                .small()
                .primary()
                .label("Upload");
            let upload = upload.on_click(cx.listener(move |app_window, _, window, cx| {
                let copies = app_window.working_copies.clone();
                copies.update(cx, |copies, cx| copies.upload(id, window, cx));
            }));
            let later = Button::new("upload-later").small().label("Not now");
            let later = later.on_click(cx.listener(move |app_window, _, _, cx| {
                let copies = app_window.working_copies.clone();
                copies.update(cx, |copies, cx| copies.put_off(id, cx));
            }));
            let mark = production_mark(entry.host.id, hosts, cx).map(ProductionMark::short);
            bar(("changed-file", id.0), message, color)
                .children(mark)
                .child(upload)
                .child(later)
                .into_any_element()
        });
        bars.collect()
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

/// Tells above the content of the window or of a tab that something has gone wrong.
pub(crate) fn notice(
    id: &'static str,
    message: impl Into<SharedString>,
    dismiss: Button,
) -> impl IntoElement + ParentElement {
    bar(id, message, tokens::DANGER).child(dismiss.small().label("Dismiss"))
}

/// It takes the keyboard from nobody, because the reason for it may lie in the background.
fn bar(
    id: impl Into<ElementId>,
    message: impl Into<SharedString>,
    color: tokens::Color,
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
        .child(div().flex_1().min_w_0().text_color(color).child(message))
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
    let transfers = app_window.transfers.clone();
    let working_copies = app_window.working_copies.clone();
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
        let quit = {
            let app_window = app_window.clone();
            move |window: &mut Window, cx: &mut App| {
                app_window
                    .update(cx, |app_window, cx| app_window.quit(window, cx))
                    .ok();
            }
        };
        let live = sessions.read(cx).terminals(cx);
        let live = live.filter(|terminal| terminal.is_live(cx));
        let (sessions, shells): (Vec<_>, Vec<_>) = live.partition(|it| it.shell().is_none());
        let transfers = transfers.read(cx).unfinished();
        let (title, answer) = question::to_end(&[
            Ending::sessions(sessions.len()),
            Ending::local_shells(shells.len()),
            Ending {
                verb: "stop",
                count: port_forwards.read(cx).active(),
                what: "port forward",
                answer: "Stop and quit",
            },
            Ending {
                verb: "stop",
                count: transfers,
                what: "transfer",
                answer: "Stop and quit",
            },
        ])
        .unwrap_or_else(|| ("Quit CryTerm?".to_owned(), "Quit"));
        let code = vault.read(cx).has_unconfirmed_code().then_some(
            "You have not confirmed your new recovery code yet. After quitting, CryTerm cannot \
             show it again.",
        );
        let transfers =
            (transfers > 0).then_some("What is not copied yet cannot be resumed after quitting.");
        let files = match working_copies.read(cx).with_changes() {
            0 => None,
            1 => {
                Some("1 file has changes that were not uploaded. Quitting deletes them.".to_owned())
            }
            count => Some(format!(
                "{count} files have changes that were not uploaded. Quitting deletes them."
            )),
        };
        let input = context.unsaved_input(cx);
        let backup = vault
            .read(cx)
            .is_saving_backup()
            .then_some("Your backup is not finished yet. If you quit now, you may not have it.");
        let losses: Vec<_> = code
            .into_iter()
            .chain(transfers)
            .chain(files.as_deref())
            .chain(input)
            .chain(backup)
            .collect();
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
                            .on_click(move |_, window, cx| quit(window, cx)),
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

fn mark(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Image)
        .size(tokens::SPACE_S)
        .rounded_full()
}

fn needs_answer_mark(id: &'static str) -> impl IntoElement {
    mark(id)
        .test_support()
        .aria_label("Needs an answer")
        .bg(Hsla::from(tokens::TEXT))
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
    if tab.needs_answer(cx) {
        return needs_answer_mark("state").into_any_element();
    }
    match tab.is_live(cx) {
        true => LiveDot::new("state").into_any_element(),
        false => mark("state")
            .test_support()
            .aria_label(tab.state_label(cx))
            .border_1()
            .border_color(Hsla::from(tokens::TEXT_MUTED))
            .into_any_element(),
    }
}
