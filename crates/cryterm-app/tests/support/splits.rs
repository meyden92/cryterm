//! Several terminals in one tab, each with a Host of its own.

use cryterm_app::SessionState;
use cryterm_terminal::TerminalSize;
use gpui_kit::{Bounds, Pixels, TestAppContext};

use super::{
    login_host::LoginHost,
    session::{Keys, Window},
    vault_host::VaultHost,
};

pub const PASSWORD: &str = "secret";

pub const SPLIT_RIGHT: Keys = ("cmd-d", "ctrl-shift-d");
pub const SPLIT_BELOW: Keys = ("cmd-shift-d", "ctrl-shift-e");

pub const BROADCAST: Keys = ("cmd-shift-i", "ctrl-shift-i");
pub const FOCUS_MODE: Keys = ("cmd-shift-m", "ctrl-shift-m");

/// Hosts with these names that all take [`PASSWORD`].
pub fn start<const N: usize>(test: &str, names: [&str; N]) -> [(LoginHost, VaultHost); N] {
    names.map(|name| {
        let host = LoginHost::new(&format!("{test}-{name}"), PASSWORD);
        let target = host.target(name);
        (host, target)
    })
}

pub async fn open<'a, const N: usize>(
    hosts: &[(LoginHost, VaultHost); N],
    cx: &'a mut TestAppContext,
) -> Window<'a> {
    let targets = hosts.iter().map(|(_, target)| target.clone());
    let mut window = Window::open_with(targets.collect(), cx).await;
    let first = &hosts[0].1;
    window.sessions(|sessions, window, cx| sessions.open_another(first, window, cx));
    log_in(&mut window);
    window
}

/// Answers what the Host in the active terminal asks.
pub fn log_in(window: &mut Window) {
    window.look_at_shown();
    window.wait_until("the host answers", |window| {
        window.state() != SessionState::Connecting
    });
    if window.state() == SessionState::AwaitingHostKey {
        window.click("accept-host-key");
        window.wait_for_state(SessionState::AwaitingLogin);
    }
    window.input(PASSWORD);
    window.press("enter");
    window.wait_for_state(SessionState::Connected);
}

/// Logs in to each of these Hosts and closes the tab again. Nothing is left to ask
/// afterwards.
pub fn log_in_once<const N: usize>(window: &mut Window, hosts: &[(LoginHost, VaultHost); N]) {
    for (_, target) in hosts {
        window.sessions(|sessions, window, cx| sessions.open_another(target, window, cx));
        window.look_at_shown();
        window.wait_for_state(SessionState::AwaitingHostKey);
        window.click("accept-host-key");
        window.wait_for_state(SessionState::AwaitingLogin);
        window.click("save-password");
        window.focus("login-password");
        window.input(PASSWORD);
        window.press("enter");
        window.wait_for_state(SessionState::Connected);
        window.close_tab(1);
    }
}

/// The same as [`split`] for a Host that asks nothing any more.
pub fn split_known(window: &mut Window, keys: Keys, host: &str) {
    window.press_keys(keys);
    window.choose(host);
    window.look_at_shown();
    window.wait_for_state(SessionState::Connected);
}

/// Presses the keys and connects the new terminal to this Host.
pub fn split(window: &mut Window, keys: Keys, host: &str) {
    window.press_keys(keys);
    assert!(window.palette().is_some(), "{keys:?} offers nothing");
    window.choose(host);
    log_in(window);
}

pub fn names(window: &mut Window) -> Vec<String> {
    window.panes().into_iter().map(|(name, _)| name).collect()
}

pub fn place(window: &mut Window, name: &str) -> Bounds<Pixels> {
    let panes = window.panes();
    let pane = panes.iter().find(|(other, _)| other == name);
    pane.unwrap_or_else(|| panic!("no {name} in {panes:?}")).1
}

/// The Hosts are those of the terminals in the tab, in the same order.
pub fn assert_hosts_know_the_sizes<const N: usize>(
    window: &mut Window,
    hosts: &[(LoginHost, VaultHost); N],
) {
    let sizes = window.sessions(|sessions, _, cx| {
        let terminals = sessions.terminals(cx);
        let sizes = terminals.map(|terminal| terminal.terminal(cx).read(cx).size());
        sizes.collect::<Vec<_>>()
    });
    for ((host, _), TerminalSize { columns, rows, .. }) in hosts.iter().zip(sizes) {
        window.wait_until("the host knows its size", |_| {
            host.size() == (columns.into(), rows.into())
        });
    }
}
