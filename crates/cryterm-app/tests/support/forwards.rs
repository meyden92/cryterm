//! Port Forwards in the Vault of a test, and programs that use them.

use std::{
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::Duration,
};

use cryterm_vault::{Endpoint, ForwardRule, HostId, PortForward, PortForwardId};
use gpui_kit::{ElementId, Role, TestAppContext, test::TestWindowExt};

use super::{login_host::LoginHost, session::Window, vault_host::VaultHost};

pub const LOOPBACK: &str = "127.0.0.1";

pub fn endpoint(address: &str, port: u16) -> Endpoint {
    Endpoint {
        address: address.to_owned(),
        port,
    }
}

/// One that connects again by itself.
pub fn forward(name: &str, host: HostId, rule: ForwardRule) -> PortForward {
    PortForward {
        id: PortForwardId::random(),
        name: name.to_owned(),
        host,
        rule,
        reconnects: true,
        deleted_at: None,
    }
}

/// From this port on this device to port 5432 of this address.
pub fn local(port: u16, address: &str) -> ForwardRule {
    ForwardRule::Local {
        bind: endpoint(LOOPBACK, port),
        destination: endpoint(address, 5432),
    }
}

/// From this port on the Host to that one on this device.
pub fn remote(port: u16, own: u16) -> ForwardRule {
    ForwardRule::Remote {
        bind: endpoint(LOOPBACK, port),
        destination: endpoint(LOOPBACK, own),
    }
}

pub fn free_port() -> u16 {
    let listener = TcpListener::bind((LOOPBACK, 0)).unwrap();
    listener.local_addr().unwrap().port()
}

/// The port of a program that sends everything back, until the test ends.
pub fn echo() -> u16 {
    let listener = TcpListener::bind((LOOPBACK, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    echo_on(listener);
    port
}

pub fn echo_on(listener: TcpListener) {
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            thread::spawn(move || {
                let mut back = stream.try_clone().unwrap();
                // Fails when the other side hangs up.
                let _ = io::copy(&mut stream, &mut back);
            });
        }
    });
}

/// A connection to this port, on which nothing takes longer than a test may wait.
pub fn program(port: u16) -> TcpStream {
    let stream = TcpStream::connect((LOOPBACK, port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream
}

/// Sends the text through the connection and returns what comes back.
pub fn talk(stream: &mut TcpStream, text: &str) -> String {
    stream.write_all(text.as_bytes()).unwrap();
    let mut answer = vec![0; text.len()];
    stream.read_exact(&mut answer).unwrap();
    String::from_utf8(answer).unwrap()
}

/// Whether programs get an answer to a new connection at this port.
pub fn answers(port: u16) -> bool {
    TcpStream::connect((LOOPBACK, port)).is_ok()
}

/// Opens the window with this Host, which the user trusts and whose password is saved,
/// and its Port Forwards, and shows them.
pub async fn open<'a>(
    host: &LoginHost,
    password: &'static str,
    forwards: impl FnOnce(&VaultHost) -> Vec<PortForward>,
    cx: &'a mut TestAppContext,
) -> Window<'a> {
    let atlas = host.target("atlas").with_password(password);
    let forwards = forwards(&atlas);
    let known = host.known();
    let mut window = Window::open_with(vec![atlas], cx).await;
    window.change_elsewhere(|contents| {
        contents.known_hosts.push(known);
        contents.port_forwards = forwards;
    });
    window.click_area("Forwarding");
    window
}

fn row(window: &mut Window, name: &str) -> ElementId {
    let mut rows = window.elements(Role::ListBoxOption).into_iter();
    let row = rows.find(|row| row.label() == Some(name)).expect("the row");
    row.path().last().unwrap().clone()
}

/// Clicks the button at the end of the row.
pub fn toggle(window: &mut Window, name: &str) {
    let row = row(window, name);
    window.update(|window, cx| window.within(row).click("toggle", cx));
    window.advance_clock(Duration::ZERO);
}

pub fn select(window: &mut Window, name: &str) {
    let row = row(window, name);
    window.update(|window, cx| window.click(row, cx));
    window.advance_clock(Duration::ZERO);
}

pub fn double_click(window: &mut Window, name: &str) {
    let row = row(window, name);
    window.update(|window, cx| window.double_click(row, cx));
    window.advance_clock(Duration::ZERO);
}

/// What the list says about it.
pub fn state(window: &mut Window, name: &str) -> String {
    let row = row(window, name);
    window.update(|window, _| {
        let state = window.within(row).find("state");
        state.label().unwrap().to_owned()
    })
}

#[track_caller]
pub fn wait_for(window: &mut Window, name: &str, expected: &str) {
    let mut last = String::new();
    let what = format!("{name} says “{expected}”");
    let started = std::time::Instant::now();
    window.wait_until(&what, |window| {
        last = state(window, name);
        // Shortly before the window gives up, which does not know the last state.
        if started.elapsed() > Duration::from_secs(55) {
            panic!("{name} says “{last}” instead of “{expected}”");
        }
        last == expected
    });
}

pub const RUNNING: &str = "Live for less than 1 min";
