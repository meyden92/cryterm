//! Drives the main window of the app against a real network.

use std::{
    thread,
    time::{Duration, Instant},
};

use cryterm_app::{AppWindow, LaunchTarget, SessionState, SessionTab};
use cryterm_ssh::EndReason;
use cryterm_terminal::TerminalSize;
use gpui_kit::{
    AppContext, ClipboardItem, Entity, TestAppContext, WindowHandle, base::Root, px, size,
    test::TestWindowExt,
};

use super::test_host::TestHost;

/// How long anything may take, far more than it should.
const PATIENCE: Duration = Duration::from_secs(60);

const POLL_INTERVAL: Duration = Duration::from_millis(5);

/// The main window with a session.
pub struct Window<'a> {
    cx: &'a mut TestAppContext,
    pub handle: WindowHandle<Root>,
    pub tab: Entity<SessionTab>,
}

impl<'a> Window<'a> {
    pub async fn open(target: LaunchTarget, cx: &'a mut TestAppContext) -> Self {
        // Tokio wakes tasks of GPUI from its own threads.
        cx.executor().allow_parking();
        cx.update(cryterm_app::init);
        let handle = cx
            .update(|cx| cryterm_app::open_main_window(Some(target), cx))
            .await
            .expect("open the main window");
        let tab = handle
            .update(cx, |root, _, cx| {
                let app_window = root.view().clone().downcast::<AppWindow>();
                let app_window = app_window.expect("the content is an AppWindow");
                app_window.read(cx).session_tab().cloned()
            })
            .expect("the main window is open")
            .expect("a session tab");
        let mut window = Self { cx, handle, tab };
        window.draw();
        window
    }

    /// Opens a session, accepts the host key and waits for the shell.
    pub async fn connected(host: &TestHost, cx: &'a mut TestAppContext) -> Self {
        Self::connected_to(host.target(), cx).await
    }

    pub async fn connected_to(target: LaunchTarget, cx: &'a mut TestAppContext) -> Self {
        let mut window = Self::open(target, cx).await;
        window.wait_for_state(SessionState::AwaitingHostKey);
        window.click("accept-host-key");
        window.wait_for_state(SessionState::Connected);
        window.wait_for_prompt();
        window
    }

    /// Lets everything go on for some time.
    pub fn watch(&mut self, duration: Duration) {
        let started = Instant::now();
        self.wait_until("the time is up", |_| started.elapsed() >= duration);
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
            assert!(
                started.elapsed() < limit,
                "waited in vain until {what}; state: {:?}; screen:\n{}",
                self.state(),
                self.screen()
            );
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

    pub fn state(&mut self) -> SessionState {
        self.tab.read_with(self.cx, |tab, _| tab.state())
    }

    pub fn screen(&mut self) -> String {
        self.tab
            .read_with(self.cx, |tab, cx| tab.terminal().read(cx).screen_text())
    }

    pub fn size(&mut self) -> TerminalSize {
        self.tab
            .read_with(self.cx, |tab, cx| tab.terminal().read(cx).size())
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

    pub fn press(&mut self, key: &str) {
        self.draw();
        self.update(|window, cx| window.press(key, cx));
        self.cx.run_until_parked();
    }

    /// Types a command and presses Enter.
    pub fn run_command(&mut self, command: &str) {
        self.draw();
        self.update(|window, cx| window.input(command, cx));
        self.press("enter");
    }

    /// Waits until the last line of the screen is an empty prompt.
    #[track_caller]
    pub fn wait_for_prompt(&mut self) {
        self.wait_until("the shell shows its prompt", |window| {
            window.screen().trim_end().ends_with("dev@test-host:~$")
        });
    }

    pub fn paste(&mut self, text: String) {
        self.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string(text)));
        self.press(if cfg!(target_os = "macos") {
            "cmd-v"
        } else {
            "ctrl-shift-v"
        });
    }

    /// The label of an element for assistive technologies, if it is there.
    pub fn label(&mut self, id: &'static str) -> Option<String> {
        self.draw();
        self.update(|window, _| {
            let element = window.try_find(id)?;
            Some(element.label()?.to_owned())
        })
    }

    /// Closes the window, and with it everything in it.
    pub fn close(self) {
        let Self { cx, handle, tab } = self;
        drop(tab);
        cx.update_window(handle.into(), |_, window, _| window.remove_window())
            .expect("the main window is open");
        cx.run_until_parked();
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
