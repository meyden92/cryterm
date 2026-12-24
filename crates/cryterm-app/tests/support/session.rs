//! Drives the main window of the app against a real network.

use std::{
    cell::RefCell,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    thread,
    time::{Duration, Instant, SystemTime},
};

use cryterm_app::{
    AppWindow, AutoLocker, HostFiles, PortForwards, QuickUnlocker, SecretClipboard, SessionPane,
    SessionState, Sessions, StoredKeys, SuggestedSshConfig, VaultPhase, VaultState,
};
use cryterm_ssh::EndReason;
use cryterm_terminal::{TerminalSize, UserInput};
use cryterm_vault::{Contents, Host, HostLogin, KdfCost, Password, Vault};
use gpui_kit::{
    App, AppContext, BorrowAppContext, Bounds, ClipboardItem, Context, Decorations, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, InputEvent, KeyDownEvent, KeyUpEvent,
    Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, OperatingSystem, Pixels,
    PlatformInfo, PlatformTarget, Point, Role, ScrollDelta, ScrollEvent, TestAppContext, Tiling,
    VisualTestContext, WindowHandle,
    base::Root,
    component::WindowExt,
    point, px, size,
    test::{ClickOptions, ElementSnapshot, TestInput, TestQueryExt, TestWindowExt},
};
use tempfile::TempDir;

use super::{
    clipboard::TestClipboard,
    key_store::TestKeyStore,
    quick_unlock::TestQuickUnlock,
    test_host::TestHost,
    vault_host::{self, VaultHost},
};

/// Opens every Vault that the tests create themselves.
pub const PASSWORD: &str = "invented password of the tests";

/// How long anything may take, far more than it should.
const PATIENCE: Duration = Duration::from_secs(60);

const POLL_INTERVAL: Duration = Duration::from_millis(5);

/// A shortcut on macOS, and the one on the other systems.
pub type Keys<'a> = (&'a str, &'a str);

/// The main window with a session, unless it was opened without one.
pub struct Window<'a> {
    cx: &'a mut TestAppContext,
    pub handle: WindowHandle<Root>,
    /// The Session that the driver looks at, whether its tab is shown or not.
    pub session: Option<Entity<SessionPane>>,
    /// Takes the place of the real one for secrets.
    pub clipboard: TestClipboard,
    /// Takes the place of `~/.ssh`. Empty at first.
    pub ssh_dir: TempDir,
    /// The folder of the Vault, unless it belongs to the test.
    _data_dir: Option<TempDir>,
}

/// A folder with an empty Vault that costs as little as possible to unlock.
pub fn data_dir_with_vault() -> TempDir {
    data_dir_with_hosts(Vec::new())
}

/// The same with these Hosts and their keys in the Vault.
pub fn data_dir_with_hosts(hosts: Vec<VaultHost>) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let password = Password::new(PASSWORD).unwrap();
    let (mut vault, _) = Vault::create(dir.path(), &password, KdfCost::MINIMUM).unwrap();
    let add = vault_host::add(hosts, |text| vault.seal(text));
    vault.change(add).unwrap();
    dir
}

/// Types the group that the window asks for and returns the whole code.
pub fn confirm_recovery_code(window: &mut Window) -> String {
    assert_eq!(window.form_title(), "Write down your recovery code");
    let code = window.label("recovery-code").unwrap();
    let question = window.label("asked-group").unwrap();
    let asked = question.chars().find(char::is_ascii_digit).unwrap();
    let asked = asked.to_digit(10).unwrap() as usize - 1;
    window.input(code.split(' ').nth(asked).unwrap());
    window.press("enter");
    code
}

impl<'a> Window<'a> {
    /// Opens a window with this Host in its Vault and connects to it.
    pub async fn open(host: VaultHost, cx: &'a mut TestAppContext) -> Self {
        let mut window = Self::open_with(vec![host.clone()], cx).await;
        window.sessions(|sessions, window, cx| {
            sessions.set_timings(host.timings);
            sessions.connect(&host, window, cx);
        });
        window.look_at_shown();
        window.draw();
        window
    }

    /// Opens a window with an unlocked Vault of its own that contains these Hosts.
    pub async fn open_with(hosts: Vec<VaultHost>, cx: &'a mut TestAppContext) -> Self {
        let data_dir = data_dir_with_hosts(hosts);
        let mut window = Self::start(data_dir.path(), cx).await;
        window._data_dir = Some(data_dir);
        window.unlock();
        window
    }

    /// Opens a window that still has to open the Vault in this folder, or to
    /// create it there.
    pub async fn start(data_dir: &Path, cx: &'a mut TestAppContext) -> Self {
        // Tokio wakes tasks of GPUI from its own threads.
        cx.executor().allow_parking();
        // Otherwise a random number of turns counts as the time limit for quitting.
        cx.executor().set_block_on_ticks(100_000..=100_000);
        let clipboard = TestClipboard::default();
        let ssh_dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            cryterm_app::init(cx);
            cx.set_global(SuggestedSshConfig(ssh_dir.path().join("config")));
            cx.set_global(SecretClipboard::new(Box::new(clipboard.clone()), cx));
        });
        let handle = cx
            .update(|cx| {
                // The setup has to find out itself that the folder is missing.
                let folder = if data_dir.exists() {
                    data_dir
                } else {
                    ssh_dir.path()
                };
                let working_copies = folder.join("working-copies");
                cryterm_app::open_main_window(data_dir.to_owned(), working_copies, cx)
            })
            .await
            .expect("open the main window");
        let mut window = Self {
            cx,
            handle,
            session: None,
            clipboard,
            ssh_dir,
            _data_dir: None,
        };
        window.cx.run_until_parked();
        window.draw();
        window
    }

    /// The same on a system with this credential store. The window does not wait for
    /// its answers.
    pub async fn start_with_key_store(
        data_dir: &Path,
        store: &TestKeyStore,
        cx: &'a mut TestAppContext,
    ) -> Self {
        cx.update(|cx| {
            // Of an earlier window.
            cx.clear_key_bindings();
            cx.set_global(StoredKeys::new(Box::new(store.clone())));
        });
        Self::start(data_dir, cx).await
    }

    /// The same on a system with this fingerprint check. The window does not wait for
    /// the user's answers to it.
    pub async fn start_with_quick_unlock(
        data_dir: &Path,
        quick_unlock: &TestQuickUnlock,
        cx: &'a mut TestAppContext,
    ) -> Self {
        cx.update(|cx| {
            // Of an earlier window.
            cx.clear_key_bindings();
            cx.set_global(QuickUnlocker::new(Arc::new(quick_unlock.clone())));
        });
        let mut window = Self::start(data_dir, cx).await;
        // Like every system does with a new window, but not the one of the tests.
        window.activate();
        window
    }

    /// Unlocks the Vault with the password of the tests.
    #[track_caller]
    pub fn unlock(&mut self) {
        assert!(self.is_locked());
        self.input(PASSWORD);
        self.press("enter");
        assert!(!self.is_locked(), "{:?}", self.label("vault-problem"));
        self.look_at_shown();
        self.draw();
    }

    pub fn is_locked(&mut self) -> bool {
        self.is_there("lock-screen")
    }

    /// Presses the shortcut that locks the Vault.
    pub fn press_lock(&mut self) {
        self.press_shortcut("l");
    }

    /// Besides the lock screen, there are only the title bar and the buttons of
    /// the window.
    #[track_caller]
    pub fn assert_only_the_lock_screen_is_there(&mut self) {
        self.draw();
        let elements = self.update(|window, _| window.elements());
        assert!(!elements.is_empty());
        let has = |element: &ElementSnapshot, id: &'static str| element.path().contains(&id.into());
        for element in elements {
            let is_title_bar = element.path().last() == Some(&"title-bar".into());
            // Linux has them on both sides.
            let is_window_button = ["window-controls-start", "window-controls"]
                .iter()
                .any(|side| has(&element, side));
            let is_expected = is_title_bar || is_window_button || has(&element, "lock-screen");
            assert!(is_expected, "{element:?}");
        }
    }

    /// Makes the window describe itself to assistive technologies from now on.
    pub fn connect_screen_reader(&mut self) {
        VisualTestContext::from_window(self.handle.into(), self.cx)
            .simulate_accessibility_activation();
    }

    /// All that assistive technologies get to know about the window.
    pub fn accessibility_tree(&mut self) -> String {
        self.draw();
        self.update(|window, _| window.debug_a11y_tree_json())
            .expect("a screen reader is connected")
    }

    /// Presses the mouse button on a tab and moves the tab, without letting go.
    pub fn start_dragging_tab(&mut self, position: usize) {
        let from = self.tab_bounds(position).center();
        self.start_dragging(from);
    }

    /// The same for whatever is at this place.
    pub fn start_dragging(&mut self, from: Point<Pixels>) {
        self.draw();
        let pressed_button = Some(MouseButton::Left);
        let down = MouseDownEvent {
            button: MouseButton::Left,
            position: from,
            click_count: 1,
            ..Default::default()
        };
        self.update(|window, cx| window.dispatch_event(down.to_platform_input(), cx));
        for distance in [10., 40.] {
            let moved = MouseMoveEvent {
                position: from + point(px(distance), px(0.)),
                pressed_button,
                ..Default::default()
            };
            self.update(|window, cx| window.dispatch_event(moved.to_platform_input(), cx));
        }
    }

    /// Moves the pointer to this distance from the left, without a button.
    pub fn move_mouse(&mut self, left: f32) {
        self.dispatch(MouseMoveEvent {
            position: point(px(left), px(300.)),
            ..Default::default()
        });
    }

    /// Turns the wheel where the pointer is.
    pub fn turn_wheel(&mut self) {
        let position = self.update(|window, _| window.mouse_position());
        self.dispatch(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), px(10.))),
            ..Default::default()
        });
    }

    /// Presses the mouse button where the pointer is.
    pub fn press_mouse(&mut self) {
        self.press_mouse_for(1);
    }

    /// Clicks there once more, for the system the second half of a double click.
    pub fn click_again(&mut self) {
        self.press_mouse_for(2);
        let position = self.update(|window, _| window.mouse_position());
        self.dispatch(MouseUpEvent {
            button: MouseButton::Left,
            position,
            click_count: 2,
            ..Default::default()
        });
    }

    fn press_mouse_for(&mut self, click_count: usize) {
        let position = self.update(|window, _| window.mouse_position());
        self.dispatch(MouseDownEvent {
            button: MouseButton::Left,
            position,
            click_count,
            ..Default::default()
        });
    }

    pub fn release_mouse(&mut self) {
        let position = self.update(|window, _| window.mouse_position());
        self.dispatch(MouseUpEvent {
            button: MouseButton::Left,
            position,
            click_count: 1,
            ..Default::default()
        });
    }

    pub fn dispatch(&mut self, event: impl InputEvent) {
        self.draw();
        self.update(|window, cx| window.dispatch_event(event.to_platform_input(), cx));
        self.cx.run_until_parked();
    }

    /// Presses a key for an input method, which writes this text into the terminal.
    /// The window only gets to know that the key is let go.
    pub fn compose(&mut self, key: &'static str, text: &str) {
        let terminal = self
            .session()
            .read_with(self.cx, |session, _| session.terminal().clone());
        self.draw();
        self.update(|window, cx| {
            let handler = ElementInputHandler::new(Bounds::default(), terminal);
            TestInput::new(handler, window).commit_text(text, cx);
        });
        self.dispatch(KeyUpEvent {
            keystroke: Keystroke::parse(key).unwrap(),
        });
    }

    /// Presses a key without letting it go. The second time, the system repeats it.
    pub fn key_down(&mut self, key: &str) {
        let keystroke = self.keystroke(key);
        self.dispatch(KeyDownEvent {
            keystroke,
            is_held: false,
            prefer_character_input: false,
        });
    }

    pub fn key_up(&mut self, key: &str) {
        let keystroke = self.keystroke(key);
        self.dispatch(KeyUpEvent { keystroke });
    }

    fn keystroke(&mut self, key: &str) -> Keystroke {
        let system = self.update(|_, cx| cx.platform_info().os);
        Keystroke::parse_with_os(key, system).unwrap()
    }

    /// Whether something hangs on the pointer. GPUI draws it above everything
    /// else, but no element of the test shows it.
    pub fn is_dragging(&mut self) -> bool {
        self.update(|_, cx| cx.has_active_drag())
    }

    /// Presses the shortcut that locks the Vault and types on so fast that the
    /// window has not been drawn since. The text comes as a key as well as from
    /// the system, which still knows the terminal.
    pub fn press_lock_and_type_on(&mut self, text: &'static str) {
        let terminal = self.sessions(|sessions, _, cx| {
            let terminal = sessions.active_terminal(cx).expect("a tab is shown");
            terminal.terminal(cx)
        });
        self.draw();
        let os = self.update(|_, cx| cx.platform_info().os);
        let key_down = |keys: &str| KeyDownEvent {
            keystroke: Keystroke::parse_with_os(keys, os).unwrap(),
            is_held: false,
            prefer_character_input: false,
        };
        let lock = key_down(&self.shortcut("l"));
        self.update(|window, cx| window.dispatch_event(lock.to_platform_input(), cx));
        self.update(|window, cx| {
            for key in text.chars() {
                window.dispatch_event(key_down(&key.to_string()).to_platform_input(), cx);
            }
            let handler = ElementInputHandler::new(Bounds::default(), terminal);
            TestInput::new(handler, window).commit_text(text, cx);
        });
        self.cx.run_until_parked();
    }

    /// Locks the Vault. From then on, every change of the tab adds its state,
    /// whether a dialog is open and whether its terminal takes input.
    pub fn lock_and_watch_the_tab(&mut self) -> Rc<RefCell<Vec<(SessionState, bool, bool)>>> {
        let news = Rc::new(RefCell::new(Vec::new()));
        let session = self.session();
        self.vault(|vault, cx| vault.lock(cx));
        self.update(|window, cx| {
            let news = news.clone();
            window
                .observe(&session, cx, move |session, window, cx| {
                    let has_dialog = window.has_active_dialog(cx);
                    let terminal = session.read(cx).terminal().clone();
                    let takes_input =
                        terminal.update(cx, |terminal, cx| terminal.accepts_text_input(window, cx));
                    let state = session.read(cx).state();
                    news.borrow_mut().push((state, has_dialog, takes_input));
                })
                .detach();
        });
        news
    }

    /// The title of the form that sets up or unlocks the Vault.
    pub fn form_title(&mut self) -> String {
        self.label("vault-form-title").expect("a form is shown")
    }

    /// What the form says is wrong.
    pub fn problem(&mut self) -> Option<String> {
        self.label("vault-problem")
    }

    /// Does something with the Vault of the window.
    pub fn vault<R>(
        &mut self,
        action: impl FnOnce(&mut VaultState, &mut Context<VaultState>) -> R,
    ) -> R {
        self.app_window(|app_window, _, cx| {
            let vault = app_window.read(cx).vault().clone();
            vault.update(cx, action)
        })
    }

    /// Changes the Vault as if that came from another device.
    pub fn change_elsewhere(&mut self, change: impl FnOnce(&mut Contents) + Send + 'static) {
        self.vault(|vault, cx| vault.change(change, cx).detach());
        self.settle();
    }

    /// Does something with what locks the Vault of the window by itself.
    pub fn auto_locker<R>(
        &mut self,
        action: impl FnOnce(&mut AutoLocker, &mut Context<AutoLocker>) -> R,
    ) -> R {
        self.app_window(|app_window, _, cx| {
            let locker = app_window.read(cx).auto_locker().clone();
            locker.update(cx, action)
        })
    }

    /// Does something with the clipboard for secrets, and waits for it.
    pub fn secret_clipboard<R>(
        &mut self,
        action: impl FnOnce(&mut SecretClipboard, &mut App) -> R,
    ) -> R {
        let result = self.cx.update(|cx| cx.update_global(action));
        self.cx.run_until_parked();
        result
    }

    /// Opens a session, accepts the host key and waits for the shell.
    pub async fn connected(host: &TestHost, cx: &'a mut TestAppContext) -> Self {
        Self::connected_to(host.target(), cx).await
    }

    pub async fn connected_to(target: VaultHost, cx: &'a mut TestAppContext) -> Self {
        let mut window = Self::open(target, cx).await;
        window.wait_for_state(SessionState::AwaitingHostKey);
        window.click("accept-host-key");
        window.wait_for_state(SessionState::Connected);
        window.wait_for_prompt();
        window
    }

    /// Adds a Host to the open Vault and returns it as it is there. Its key is not
    /// added a second time.
    pub async fn add(&mut self, host: VaultHost) -> Host {
        let VaultHost { mut host, key, .. } = host;
        let id = self.vault(|vault, cx| vault.add_key(key.name, key.key, cx));
        let HostLogin::Own(login) = &mut host.login else {
            panic!("has no login of its own");
        };
        login.key = Some(id.await.unwrap());
        let added = host.clone();
        let change =
            self.vault(|vault, cx| vault.change(|contents| contents.hosts.push(added), cx));
        change.await.unwrap();
        host
    }

    /// Does something with the connections for files.
    pub fn files<R>(
        &mut self,
        action: impl FnOnce(&mut HostFiles, &mut gpui_kit::Window, &mut Context<HostFiles>) -> R,
    ) -> R {
        self.app_window(|app_window, window, cx| {
            let files = app_window.read(cx).files().clone();
            files.update(cx, |files, cx| action(files, window, cx))
        })
    }

    /// Does something with the sessions of the window, and waits until a new one
    /// has its private key.
    pub fn sessions<R>(
        &mut self,
        action: impl FnOnce(&mut Sessions, &mut gpui_kit::Window, &mut Context<Sessions>) -> R,
    ) -> R {
        let result = self.app_window(|app_window, window, cx| {
            let sessions = app_window.read(cx).sessions().clone();
            sessions.update(cx, |sessions, cx| action(sessions, window, cx))
        });
        self.cx.run_until_parked();
        result
    }

    /// Does something with the Port Forwards of the window.
    pub fn port_forwards<R>(
        &mut self,
        action: impl FnOnce(&mut PortForwards, &mut gpui_kit::Window, &mut Context<PortForwards>) -> R,
    ) -> R {
        let result = self.app_window(|app_window, window, cx| {
            let forwards = app_window.read(cx).port_forwards().clone();
            forwards.update(cx, |forwards, cx| action(forwards, window, cx))
        });
        self.cx.run_until_parked();
        result
    }

    /// Connects to a Host and locks the Vault before anything in the background gets
    /// its turn.
    pub fn connect_and_lock(&mut self, host: &Host) {
        self.app_window(|app_window, window, cx| {
            let sessions = app_window.read(cx).sessions().clone();
            sessions.update(cx, |sessions, cx| sessions.connect(host, window, cx));
            let vault = app_window.read(cx).vault().clone();
            vault.update(cx, |vault, cx| vault.lock(cx));
        });
        self.cx.run_until_parked();
    }

    /// When each Host was last used, once that is written.
    pub fn last_used(&mut self) -> Vec<Option<SystemTime>> {
        self.cx.run_until_parked();
        self.app_window(|app_window, _, cx| {
            let hosts = app_window.read(cx).hosts().read(cx).list(cx);
            hosts.map(|host| host.last_used).collect()
        })
    }

    fn app_window<R>(
        &mut self,
        action: impl FnOnce(Entity<AppWindow>, &mut gpui_kit::Window, &mut App) -> R,
    ) -> R {
        self.handle
            .update(self.cx, |root, window, cx| {
                let app_window = root.view().clone().downcast::<AppWindow>();
                action(app_window.expect("the content is an AppWindow"), window, cx)
            })
            .expect("the main window is open")
    }

    /// The name of every tab in order, with the state of its session.
    pub fn tabs(&mut self) -> Vec<(String, Option<String>)> {
        let marks = self.elements(Role::Image);
        let label = |element: &ElementSnapshot| element.label().unwrap().to_owned();
        let tabs = self.elements(Role::Tab).into_iter().map(|tab| {
            let mark = marks
                .iter()
                .find(|mark| mark.path().starts_with(tab.path()));
            (label(&tab), mark.map(label))
        });
        tabs.collect()
    }

    pub fn shown_tab(&mut self) -> String {
        self.selected(Role::Tab)
    }

    pub fn shown_area(&mut self) -> String {
        self.selected(Role::TreeItem)
    }

    /// The label of the only selected element with this role.
    #[track_caller]
    fn selected(&mut self, role: Role) -> String {
        let mut elements = self.elements(role);
        elements.retain(|element| element.selected() == Some(true));
        assert_eq!(elements.len(), 1, "selected: {elements:?}");
        elements[0].label().unwrap().to_owned()
    }

    pub fn elements(&mut self, role: Role) -> Vec<ElementSnapshot> {
        self.draw();
        self.update(|window, _| window.find_all_by_role(role))
    }

    pub fn titles(&mut self) -> Vec<String> {
        self.tabs().into_iter().map(|(title, _)| title).collect()
    }

    /// The tiles in this list, each with the picture of a session.
    pub fn tiles(&mut self, list: &'static str) -> Vec<ElementSnapshot> {
        let mut tiles = self.elements(Role::ListBoxOption);
        tiles.retain(|tile| tile.path().contains(&list.into()));
        tiles
    }

    pub fn tile_labels(&mut self, list: &'static str) -> Vec<String> {
        let tiles = self.tiles(list).into_iter();
        tiles.map(|tile| tile.label().unwrap().to_owned()).collect()
    }

    pub fn click_tile(&mut self, list: &'static str, position: usize) {
        let id = self.tiles(list)[position].path().last().unwrap().clone();
        self.update(|window, cx| window.click(id, cx));
        self.cx.run_until_parked();
    }

    pub fn double_click_tile(&mut self, list: &'static str, position: usize) {
        let id = self.tiles(list)[position].path().last().unwrap().clone();
        self.update(|window, cx| window.double_click(id, cx));
        self.cx.run_until_parked();
    }

    /// Clicks the tab at this position. The Vault is the first one.
    pub fn click_tab(&mut self, position: usize) {
        self.click_tab_with(position, MouseButton::Left);
    }

    pub fn middle_click_tab(&mut self, position: usize) {
        self.click_tab_with(position, MouseButton::Middle);
    }

    fn click_tab_with(&mut self, position: usize, button: MouseButton) {
        let (bar, tab) = tab_ids(position);
        self.draw();
        self.update(|window, cx| {
            let options = ClickOptions::new().with_button(button);
            window.within(bar).click_with_options(tab, options, cx);
        });
        self.cx.run_until_parked();
    }

    /// Clicks the button that closes the tab.
    pub fn close_tab(&mut self, position: usize) {
        let (bar, tab) = tab_ids(position);
        self.draw();
        self.update(|window, cx| window.within(bar).within(tab).click("close", cx));
        self.cx.run_until_parked();
    }

    /// Drops one tab on the far edge of another.
    pub fn drag_tab(&mut self, from: usize, to: usize) {
        self.drag_tab_to(from, to, 0.95);
    }

    /// Drops one tab on another, at this part of its width.
    pub fn drag_tab_to(&mut self, from: usize, to: usize, part: f32) {
        let from = self.tab_bounds(from).center();
        let to = self.tab_bounds(to);
        self.drag(from, point(to.left() + to.size.width * part, to.center().y));
    }

    /// Moves the pointer with the dragged tab to this place.
    pub fn move_dragged(&mut self, position: Point<Pixels>) {
        self.dispatch(MouseMoveEvent {
            position,
            pressed_button: Some(MouseButton::Left),
            ..Default::default()
        });
    }

    pub fn drag(&mut self, from: Point<Pixels>, to: Point<Pixels>) {
        self.draw();
        self.update(|window, cx| window.drag(from, to, cx));
        self.cx.run_until_parked();
    }

    pub fn bounds(&mut self, id: &'static str) -> Bounds<Pixels> {
        self.draw();
        self.update(|window, _| window.find(id).bounds())
    }

    /// The terminals of the shown tab with their names and places.
    pub fn panes(&mut self) -> Vec<(String, Bounds<Pixels>)> {
        let panes = self.pane_elements().into_iter();
        panes
            .map(|pane| (pane.label().unwrap().to_owned(), pane.bounds()))
            .collect()
    }

    fn pane_elements(&mut self) -> Vec<ElementSnapshot> {
        let mut groups = self.elements(Role::Group);
        groups.retain(|group| {
            let id = group.path().last().unwrap().to_string();
            id.starts_with("terminal-pane")
        });
        groups
    }

    fn pane_id(&mut self, name: &str) -> ElementId {
        let panes = self.pane_elements();
        let mut panes = panes.iter();
        let pane = panes.find(|pane| pane.label() == Some(name));
        let pane = pane.unwrap_or_else(|| panic!("no terminal of {name}"));
        pane.path().last().unwrap().clone()
    }

    pub fn active_pane(&mut self) -> String {
        self.sessions(|sessions, _, cx| {
            let terminal = sessions.active_terminal(cx).expect("a tab is shown");
            terminal.title(cx).to_string()
        })
    }

    pub fn click_pane(&mut self, name: &str) {
        let id = self.pane_id(name);
        self.update(|window, cx| window.within(id).click("terminal", cx));
        self.cx.run_until_parked();
    }

    /// Turns the wheel up by a few lines above this terminal.
    pub fn scroll_pane(&mut self, name: &str) {
        let id = self.pane_id(name);
        let lines = ScrollDelta::Lines(point(0., 3.));
        self.update(|window, cx| window.within(id).scroll("terminal", lines, cx));
        self.cx.run_until_parked();
    }

    /// Moves the keyboard to an element of this terminal.
    pub fn focus_in_pane(&mut self, name: &str, element: &'static str) {
        let id = self.pane_id(name);
        self.update(|window, cx| {
            while window.within(id.clone()).find(element).focused() != Some(true) {
                window.focus_next(cx);
                window.render_frame(cx);
            }
        });
    }

    /// Clicks an element of this terminal.
    pub fn click_in_pane(&mut self, name: &str, element: &'static str) {
        let id = self.pane_id(name);
        self.update(|window, cx| window.within(id).click(element, cx));
        self.cx.run_until_parked();
    }

    #[track_caller]
    pub fn click_button(&mut self, label: &str) {
        let buttons = self.elements(Role::Button);
        let button = buttons.iter().find(|button| button.label() == Some(label));
        let button = button.unwrap_or_else(|| panic!("no {label} in {buttons:?}"));
        let id = button.path().last().unwrap().clone();
        self.update(|window, cx| window.click(id, cx));
        self.cx.run_until_parked();
    }

    /// The labels of all signs that show who takes part in a Broadcast.
    pub fn sign_labels(&mut self) -> Vec<String> {
        self.draw();
        self.update(|window, _| {
            let signs = window.find_all("broadcast-sign").into_iter();
            signs.map(|sign| sign.label().unwrap().to_owned()).collect()
        })
    }

    pub fn choose_in_menu(&mut self, title: &str) {
        let items = self.elements(Role::MenuItem);
        let item = items.iter().find(|item| item.label() == Some(title));
        let item = item.unwrap_or_else(|| panic!("no {title} in {items:?}"));
        // Other things have the same numbers.
        let [.., menu, id] = item.path() else {
            panic!("{item:?}");
        };
        let (menu, id) = (menu.clone(), id.clone());
        self.update(|window, cx| window.within(menu).click(id, cx));
        self.cx.run_until_parked();
    }

    /// Makes the driver look at this terminal of the shown tab.
    pub fn look_at_pane(&mut self, index: usize) {
        self.session = self.sessions(|sessions, _, cx| {
            let tab = sessions.active()?.read(cx);
            tab.terminals().nth(index)?.session().cloned()
        });
    }

    /// Scrolls sideways over the tab at this position.
    pub fn scroll_tabs(&mut self, position: usize, distance: f32) {
        let (bar, tab) = tab_ids(position);
        self.draw();
        let delta = ScrollDelta::Pixels(point(px(distance), px(0.)));
        self.update(|window, cx| window.within(bar).scroll(tab, delta, cx));
        self.cx.run_until_parked();
    }

    /// What appears when the pointer rests on the tab, all of it in the window.
    pub fn tooltip_of_tab(&mut self, position: usize) -> Option<String> {
        let (bar, tab) = tab_ids(position);
        self.draw();
        self.update(|window, cx| window.within(bar).hover(tab, cx));
        self.cx.executor().advance_clock(Duration::from_secs(1));
        self.cx.run_until_parked();
        self.draw();
        self.update(|window, _| {
            let title = window.try_find("tab-title")?;
            assert!(title.bounds().right() <= window.viewport_size().width);
            Some(title.label()?.to_owned())
        })
    }

    /// Whether the whole tab is in the window and not hidden by the Vault.
    pub fn tab_fits(&mut self, position: usize) -> bool {
        let vault = self.tab_bounds(0);
        let tab = self.tab_bounds(position);
        let width = self.update(|window, _| window.viewport_size().width);
        let start = if position == 0 { px(0.) } else { vault.right() };
        tab.left() >= start && tab.right() <= width
    }

    pub fn tab_bounds(&mut self, position: usize) -> Bounds<Pixels> {
        let (bar, tab) = tab_ids(position);
        self.draw();
        self.update(|window, _| window.within(bar).find(tab).bounds())
    }

    /// Makes the driver look at the active terminal of the tab at this position,
    /// without showing it.
    pub fn look_at(&mut self, position: usize) {
        self.session = self.sessions(|sessions, _, cx| {
            let tab = sessions.tabs().get(position - 1)?.read(cx);
            tab.active().session().cloned()
        });
    }

    /// Makes the driver look at the active terminal.
    pub fn look_at_shown(&mut self) {
        self.session =
            self.sessions(|sessions, _, cx| sessions.active_terminal(cx)?.session().cloned());
    }

    /// Ends the Session in the active terminal of the tab at this position.
    pub fn disconnect(&mut self, position: usize) {
        self.sessions(|sessions, _, cx| {
            let tab = sessions.tabs()[position - 1].read(cx);
            tab.active().session().unwrap().read(cx).disconnect();
        });
    }

    pub fn click_area(&mut self, name: &str) {
        self.click_area_and_go_on(name);
        self.cx.run_until_parked();
    }

    /// See [`Window::click_and_go_on`].
    pub fn click_area_and_go_on(&mut self, name: &str) {
        if name == "Settings" {
            // All sections are in view, so that the tests need not scroll.
            self.resize(1280., 5000.);
        }
        self.draw();
        self.update(|window, cx| {
            let item = window.within("navigation").find_by_label(name);
            let [.., row, _] = item.path() else {
                panic!("{name} is not in a row");
            };
            window.click(row.clone(), cx);
        });
    }

    /// Lets everything go on for some time.
    pub fn watch(&mut self, duration: Duration) {
        let started = Instant::now();
        self.wait_until("the time is up", |_| started.elapsed() >= duration);
    }

    /// Lets the window finish whatever is on its way with the Vault. Only for telling
    /// that nothing happens: what is expected needs [`Window::wait_until`].
    #[track_caller]
    pub fn settle(&mut self) {
        self.wait_until("the vault is not busy", |window| {
            window.vault(|vault, _| !matches!(vault.phase(), VaultPhase::Busy))
        });
        self.watch(Duration::from_millis(100));
    }

    /// Lets time pass for GPUI, but not for the network.
    pub fn advance_clock(&mut self, duration: Duration) {
        self.cx.executor().advance_clock(duration);
        self.cx.run_until_parked();
    }

    /// Lets time pass for GPUI until the first timer after it is up. That one has
    /// not had its turn yet.
    pub fn advance_clock_unnoticed(&mut self, duration: Duration) {
        let executor = self.cx.executor();
        let end = executor.now() + duration;
        while self.cx.dispatcher.advance_clock_to_next_timer() && executor.now() < end {
            self.cx.run_until_parked();
        }
    }

    /// Lets this number of tasks go on, or parts of them.
    pub fn go_on(&mut self, turns: usize) {
        for _ in 0..turns {
            self.cx.executor().tick();
        }
    }

    /// Waits in real time, while GPUI goes on. Its own `wait_for` only knows
    /// the time of the test, in which nothing arrives from the network.
    #[track_caller]
    pub fn wait_until(&mut self, what: &str, condition: impl FnMut(&mut Self) -> bool) {
        self.wait_until_within(PATIENCE, what, condition);
    }

    #[track_caller]
    pub fn wait_until_within(
        &mut self,
        limit: Duration,
        what: &str,
        mut condition: impl FnMut(&mut Self) -> bool,
    ) {
        let started = Instant::now();
        while !condition(self) {
            if started.elapsed() >= limit {
                let session = self
                    .session
                    .is_some()
                    .then(|| (self.state(), self.screen()));
                panic!("waited in vain until {what}; session: {session:?}");
            }
            thread::sleep(POLL_INTERVAL);
            self.cx.executor().advance_clock(POLL_INTERVAL);
            self.cx.run_until_parked();
        }
    }

    #[track_caller]
    pub fn wait_for_state(&mut self, state: SessionState) {
        self.wait_until(&format!("the state is {state:?}"), |window| {
            window.state() == state
        });
        self.draw();
    }

    #[track_caller]
    pub fn wait_for_end(&mut self, reason: EndReason) {
        self.wait_for_state(SessionState::Ended(reason));
    }

    #[track_caller]
    fn session(&self) -> Entity<SessionPane> {
        self.session.clone().expect("a session")
    }

    pub fn state(&mut self) -> SessionState {
        self.session()
            .read_with(self.cx, |session, _| session.state())
    }

    pub fn screen(&mut self) -> String {
        self.session().read_with(self.cx, |session, cx| {
            session.terminal().read(cx).screen_text()
        })
    }

    /// The same for the active terminal, whatever runs in it.
    pub fn active_screen(&mut self) -> String {
        self.sessions(|sessions, _, cx| {
            let terminal = sessions.active_terminal(cx).expect("a tab is shown");
            terminal.terminal(cx).read(cx).screen_text()
        })
    }

    pub fn size(&mut self) -> TerminalSize {
        self.session()
            .read_with(self.cx, |session, cx| session.terminal().read(cx).size())
    }

    pub fn resize(&mut self, width: f32, height: f32) {
        let size = size(px(width), px(height));
        self.cx.simulate_window_resize(self.handle.into(), size);
        self.draw();
    }

    /// Waits until the Host reports the size that the terminal has now.
    #[track_caller]
    pub fn wait_for_size_on_host(&mut self) {
        let TerminalSize { columns, rows, .. } = self.size();
        // Differs from what an earlier call has left on the screen.
        let marker = u32::from(rows) * 1000 + u32::from(columns);
        self.run_command(&format!(
            "until [ \"$(stty size)\" = '{rows} {columns}' ]; do sleep 0.1; done; \
             clear; echo $(({rows} * 1000 + {columns}))"
        ));
        self.wait_until("the host knows the size", |window| {
            window.screen().starts_with(&format!("{marker}\n"))
        });
        self.wait_for_prompt();
    }

    pub fn draw(&mut self) {
        self.update(|window, cx| window.render_frame(cx));
    }

    pub fn click(&mut self, id: &'static str) {
        self.draw();
        self.update(|window, cx| window.click(id, cx));
        self.cx.run_until_parked();
    }

    /// Clicks before anything in the background gets its turn, so that whatever the
    /// click begins is still going on afterwards.
    pub fn click_and_go_on(&mut self, id: &'static str) {
        self.draw();
        self.update(|window, cx| window.click(id, cx));
    }

    pub fn press(&mut self, key: &str) {
        // As outside of tests, everything can react before the key is let go.
        if self.keystroke(key).key == "enter" {
            self.key_down(key);
            return self.key_up(key);
        }
        self.draw();
        self.update(|window, cx| window.press(key, cx));
        self.cx.run_until_parked();
    }

    /// Presses a shortcut that has nothing in common on the systems.
    pub fn press_keys(&mut self, (mac, other): Keys) {
        let keys = match self.update(|_, cx| cx.platform_info().os) {
            OperatingSystem::Mac => mac,
            _ => other,
        };
        self.press(keys);
    }

    /// Holds a key down until it has repeated twice.
    pub fn hold(&mut self, keys: &'static str) {
        let keystroke = Keystroke::parse(keys).unwrap();
        for is_held in [false, true, true] {
            self.dispatch(KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held,
                prefer_character_input: false,
            });
        }
        self.dispatch(KeyUpEvent { keystroke });
    }

    pub fn press_shortcut(&mut self, letter: &str) {
        let keys = self.shortcut(letter);
        self.press(&keys);
    }

    /// The shortcut with this letter, whose modifiers depend on the system.
    fn shortcut(&mut self, letter: &str) -> String {
        let modifiers = match self.update(|_, cx| cx.platform_info().os) {
            OperatingSystem::Mac => "cmd",
            _ => "ctrl-shift",
        };
        format!("{modifiers}-{letter}")
    }

    /// Pretends to be on another system. The shortcuts stay as they were bound.
    pub fn run_on(&mut self, os: OperatingSystem) {
        run_on(os, self.cx);
    }

    /// Presses a key like Windows, which types the character of AltGr itself
    /// if the app leaves the key alone.
    pub fn press_altgr_on_windows(&mut self, key: &'static str, character: &str) {
        let event = KeyDownEvent {
            keystroke: Keystroke::parse(key).unwrap(),
            is_held: false,
            prefer_character_input: true,
        };
        let terminal = self
            .session()
            .read_with(self.cx, |session, _| session.terminal().clone());
        self.draw();
        self.update(|window, cx| {
            let result = window.dispatch_event(event.to_platform_input(), cx);
            assert!(result.propagate, "{key} is a shortcut");
            let handler = ElementInputHandler::new(Bounds::default(), terminal);
            TestInput::new(handler, window).commit_text(character, cx);
        });
        self.cx.run_until_parked();
    }

    /// Presses the shortcut of the Command Palette.
    pub fn toggle_palette(&mut self) {
        self.press_shortcut("k");
    }

    /// The entries that the Command Palette shows, or `None` when it is closed.
    pub fn palette(&mut self) -> Option<Vec<String>> {
        let mut entries = self.elements(Role::ListBoxOption);
        let palette = self.update(|window, _| window.try_find("command-palette"))?;
        entries.retain(|entry| entry.path().starts_with(palette.path()));
        let entries = entries.iter().filter_map(|entry| entry.label());
        Some(entries.map(str::to_owned).collect())
    }

    /// Whether the open Command Palette has an entry with this title.
    pub fn offers(&mut self, title: &str) -> bool {
        // Entries further down are only there once they are searched for.
        self.input(title);
        let entries = self.palette().expect("the palette is open");
        for _ in title.chars() {
            self.press("backspace");
        }
        entries.iter().any(|entry| entry == title)
    }

    /// Searches in the open Command Palette and runs the first result.
    pub fn choose(&mut self, text: &str) {
        self.input(text);
        self.press("enter");
    }

    /// Connects from the command palette to this port as `bob`, with the first key if
    /// there are several.
    pub fn quick_connect(&mut self, port: u16) {
        self.choose(&format!("bob@127.0.0.1:{port}"));
        if self.palette().is_some() {
            self.press("enter");
        }
        self.look_at_shown();
    }

    /// Presses Enter for so long that it repeats before it is released. Only macOS is sure
    /// to mark the repetition. Unlike with [`Self::press`], the app reacts before that.
    pub fn hold_enter(&mut self) {
        let keystroke = Keystroke::parse("enter").unwrap();
        let os = self.update(|_, cx| cx.platform_info().os);
        let down = |is_held| KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held,
            prefer_character_input: false,
        };
        let events = [
            down(false).to_platform_input(),
            down(os == OperatingSystem::Mac).to_platform_input(),
            KeyUpEvent {
                keystroke: keystroke.clone(),
            }
            .to_platform_input(),
        ];
        for event in events {
            self.update(|window, cx| window.dispatch_event(event, cx));
            self.settle();
        }
    }

    pub fn input(&mut self, text: &str) {
        self.draw();
        self.update(|window, cx| window.input(text, cx));
    }

    /// Hands a Snippet to the terminal.
    pub fn enter(&mut self, input: UserInput) {
        let terminal = self
            .session()
            .read_with(self.cx, |session, _| session.terminal().clone());
        terminal.update(self.cx, |terminal, cx| terminal.enter(input, cx));
        self.cx.run_until_parked();
    }

    /// Types a command and presses Enter.
    pub fn run_command(&mut self, command: &str) {
        self.input(command);
        self.press("enter");
    }

    /// Waits until the last line of the screen is an empty prompt.
    #[track_caller]
    pub fn wait_for_prompt(&mut self) {
        self.wait_until("the shell shows its prompt", |window| {
            window.screen().trim_end().ends_with("-host:~$")
        });
    }

    pub fn paste(&mut self, text: String) {
        self.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string(text)));
        self.press_shortcut("v");
    }

    /// Whether the window shows the question about a host key.
    pub fn asks_for_host_key(&mut self) -> bool {
        self.label("host-key").is_some()
    }

    /// Moves the keyboard to a button of the window.
    pub fn focus(&mut self, id: &'static str) {
        self.draw();
        self.update(|window, cx| {
            while window.find(id).focused() != Some(true) {
                window.focus_next(cx);
                window.render_frame(cx);
            }
        });
    }

    /// Gives the keyboard to the row of the list where Tab stops.
    pub fn focus_list(&mut self, list: &'static str) {
        while !self
            .tiles(list)
            .iter()
            .any(|row| row.focused() == Some(true))
        {
            self.update(|window, cx| window.focus_next(cx));
        }
    }

    pub fn is_there(&mut self, id: &'static str) -> bool {
        self.draw();
        self.update(|window, _| window.try_find(id).is_some())
    }

    /// The label of an element for assistive technologies, if it is there.
    pub fn label(&mut self, id: &'static str) -> Option<String> {
        self.draw();
        self.update(|window, _| {
            let element = window.try_find(id)?;
            Some(element.label()?.to_owned())
        })
    }

    /// Whether a terminal has the keyboard, or `None` when none is shown.
    pub fn terminal_focused(&mut self) -> Option<bool> {
        self.draw();
        self.update(|window, _| {
            let terminals = window.find_all("terminal");
            let focused = terminals.iter().any(|it| it.focused() == Some(true));
            (!terminals.is_empty()).then_some(focused)
        })
    }

    pub fn navigation_focused(&mut self) -> bool {
        let menus = self.elements(Role::Tree);
        menus.iter().any(|menu| menu.focused() == Some(true))
    }

    /// How long GPUI is busy each time that something has arrived.
    pub fn time_turns(&mut self, count: usize) -> Vec<Duration> {
        let turns = (0..count).map(|_| {
            thread::sleep(POLL_INTERVAL);
            let started = Instant::now();
            self.cx.executor().advance_clock(POLL_INTERVAL);
            self.cx.run_until_parked();
            started.elapsed()
        });
        turns.collect()
    }

    /// Presses the button of the system that closes the window. The window has to
    /// refuse and decide later, because Linux locks it meanwhile.
    pub fn press_close_button(&mut self) {
        let mut system = VisualTestContext::from_window(self.handle.into(), self.cx);
        let before = self.dialogs();
        assert!(!system.simulate_close());
        assert!(self.is_open());
        assert_eq!(self.dialogs(), before);
        self.cx.run_until_parked();
    }

    /// Presses the shortcut that quits the app.
    pub fn press_quit(&mut self) {
        self.press_shortcut("q");
    }

    /// The same, and lets this time pass after every single thing that the background
    /// or the window does. Stops as soon as there is a question. Returns whether
    /// there is one, because the background may be faster. The Vault must not lock
    /// by itself.
    pub fn press_quit_and_wait(&mut self, duration: Duration) -> bool {
        let keys = self.shortcut("q");
        self.update(|window, cx| window.press(&keys, cx));
        while self.is_open() && self.dialogs().is_empty() {
            self.cx.executor().tick();
            // Unlike that of the executor, this does nothing else.
            self.cx.dispatcher.scheduler().clock().advance(duration);
        }
        self.is_open()
    }

    /// Presses the shortcut that closes the shown tab.
    pub fn press_close_tab(&mut self) {
        self.press_shortcut("w");
    }

    /// The user goes to another app.
    pub fn deactivate(&mut self) {
        VisualTestContext::from_window(self.handle.into(), self.cx).deactivate_window();
    }

    /// The user comes back to CryTerm.
    pub fn activate(&mut self) {
        self.update(|window, _| window.activate_window());
        self.cx.run_until_parked();
    }

    pub fn is_active(&mut self) -> bool {
        self.update(|window, _| window.is_window_active())
    }

    /// Leaves the frame of the window and its buttons to the app, like most
    /// desktops on Linux.
    pub fn draw_frame(&mut self) {
        let tiling = Tiling::default();
        self.cx
            .simulate_window_decorations_change(self.handle.into(), Decorations::Client { tiling });
        self.cx.run_until_parked();
    }

    pub fn is_open(&mut self) -> bool {
        !self.cx.windows().is_empty()
    }

    /// The titles of all questions that are open, one above the other.
    pub fn dialogs(&mut self) -> Vec<String> {
        let dialogs = self.elements(Role::AlertDialog).into_iter();
        dialogs
            .map(|dialog| dialog.label().unwrap().to_owned())
            .collect()
    }

    /// The title of the form that lies above the window.
    pub fn form_dialog(&mut self) -> Option<String> {
        let dialogs = self.elements(Role::Dialog);
        assert!(dialogs.len() <= 1, "{dialogs:?}");
        dialogs.first()?.label().map(str::to_owned)
    }

    /// Answers the dialog of the system that asks for files. `None` closes it.
    pub fn choose_files(&mut self, files: Option<Vec<PathBuf>>) {
        self.cx.simulate_path_prompt_response(|options| {
            assert!(options.files && options.multiple && !options.directories);
            files
        });
        self.cx.run_until_parked();
    }

    /// Answers the dialog of the system that asks for one file. `None` closes it.
    pub fn choose_file(&mut self, file: Option<PathBuf>) {
        self.cx.simulate_path_prompt_response(|options| {
            assert!(options.files && !options.multiple && !options.directories);
            file.map(|file| vec![file])
        });
        self.cx.run_until_parked();
    }

    /// Answers the dialog of the system that asks where to save a file. `None`
    /// closes it.
    pub fn choose_new_file(&mut self, file: Option<PathBuf>) {
        self.cx.simulate_new_path_selection(|_| file);
        self.cx.run_until_parked();
    }

    /// Chooses the file and stops as soon as it is being written, or after this
    /// number of turns. Tells whether it is being written.
    pub fn choose_new_file_and_stop(&mut self, file: PathBuf, turns: usize) -> bool {
        self.cx.simulate_new_path_selection(|_| Some(file));
        for _ in 0..turns {
            self.cx.executor().tick();
        }
        self.label("vault-progress").is_some()
    }

    /// Chooses the file and locks the Vault after this number of turns. Tells
    /// whether a Backup was on its way into the file by then.
    pub fn choose_new_file_and_lock(&mut self, file: PathBuf, turns: usize) -> bool {
        let is_writing = self.choose_new_file_and_stop(file, turns)
            && self.label("vault-progress").as_deref() == Some("Saving and checking the backup…");
        self.vault(|vault, cx| vault.lock(cx));
        is_writing
    }

    /// Lets the background or the window do one thing.
    pub fn tick(&mut self) {
        self.cx.executor().tick();
    }

    /// Whether the system asks for a file to read.
    pub fn asks_for_files(&self) -> bool {
        self.cx.did_prompt_for_paths()
    }

    /// Whether the system asks where to save a file.
    pub fn asks_for_new_file(&self) -> bool {
        self.cx.did_prompt_for_new_path()
    }

    /// Another app copies a text, and the user pastes it into a field.
    pub fn copy_elsewhere_and_paste(&mut self, text: &str) {
        self.clipboard.copy_elsewhere(text);
        let item = ClipboardItem::new_string(text.to_owned());
        self.update(|_, cx| cx.write_to_clipboard(item));
        let is_mac = cfg!(target_os = "macos");
        self.press(if is_mac { "cmd-v" } else { "ctrl-v" });
    }

    /// What the app has copied without treating it as a secret.
    pub fn copied(&self) -> Option<String> {
        self.cx.read_from_clipboard()?.text()
    }

    /// What the app has opened in the browser last.
    pub fn opened_url(&self) -> Option<String> {
        self.cx.opened_url()
    }

    /// The file that another program was asked to open last.
    pub fn opened_file(&self) -> Option<PathBuf> {
        self.cx.opened_path()
    }

    /// Quits the app. The tabs and the Port Forwards are kept until then, so that no
    /// connection ends because its owner is gone.
    pub fn quit(mut self) {
        let _tabs = self.sessions(|sessions, _, _| sessions.tabs().to_vec());
        let _forwards = self.port_forwards(|_, _, cx| cx.entity());
        self.cx.quit();
    }

    /// The window is gone before anything in the background gets its turn, and
    /// the app ends with it.
    pub fn close_and_quit(mut self) {
        self.session = None;
        self.update(|window, _| window.remove_window());
        self.cx.quit();
    }

    /// Closes the window, and with it everything in it.
    pub fn close(self) {
        self.end();
    }

    /// Ends the app and starts it again. The Vault is locked then.
    pub async fn restart(self) -> Self {
        let (cx, data_dir) = self.end();
        Self::start_again(cx, data_dir).await
    }

    /// Starts the app as if it had crashed at this moment.
    pub async fn crash_and_restart(self) -> Self {
        let copy = tempfile::tempdir().unwrap();
        for entry in fs::read_dir(self.data_dir()).unwrap() {
            let entry = entry.unwrap();
            // The Working Copies are no part of the data.
            if entry.file_type().unwrap().is_file() {
                fs::copy(entry.path(), copy.path().join(entry.file_name())).unwrap();
            }
        }
        let (cx, _) = self.end();
        Self::start_again(cx, Some(copy)).await
    }

    /// The folder of the Vault, for a window that has one of its own.
    pub fn data_dir(&self) -> &Path {
        self._data_dir.as_ref().unwrap().path()
    }

    async fn start_again(cx: &'a mut TestAppContext, data_dir: Option<TempDir>) -> Self {
        cx.update(|cx| cx.clear_key_bindings());
        let mut window = Self::start(data_dir.as_ref().unwrap().path(), cx).await;
        window._data_dir = data_dir;
        window
    }

    fn end(self) -> (&'a mut TestAppContext, Option<TempDir>) {
        let Self {
            cx,
            handle,
            session,
            clipboard: _,
            ssh_dir: _ssh_dir,
            _data_dir,
        } = self;
        drop(session);
        cx.update_window(handle.into(), |_, window, _| window.remove_window())
            .expect("the main window is open");
        cx.run_until_parked();
        (cx, _data_dir)
    }

    pub fn update<R>(
        &mut self,
        update: impl FnOnce(&mut gpui_kit::Window, &mut gpui_kit::App) -> R,
    ) -> R {
        self.cx
            .update_window(self.handle.into(), |_, window, cx| update(window, cx))
            .expect("the main window is open")
    }
}

/// The bar with the tab at this position, and the tab in it. The Vault has a bar
/// of its own.
fn tab_ids(position: usize) -> (&'static str, usize) {
    match position.checked_sub(1) {
        None => ("vault-tab", 0),
        Some(index) => ("window-tabs", index),
    }
}

/// A shell that reads no startup files.
pub fn shell_program() -> Vec<OsString> {
    match cfg!(windows) {
        true => vec!["cmd.exe".into(), "/D".into()],
        false => vec!["/bin/sh".into()],
    }
}

pub fn run_on(os: OperatingSystem, cx: &mut TestAppContext) {
    cx.set_platform_info(PlatformInfo {
        os,
        target: PlatformTarget::Native,
    });
}
