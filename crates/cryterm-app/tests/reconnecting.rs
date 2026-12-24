//! How a Session comes back by itself after its connection was lost.

mod support;

use std::time::{Duration, SystemTime};

use cryterm_app::{Need, SessionState};
use cryterm_ssh::EndReason;
use cryterm_vault::{Conflict, ConflictId, Device, DeviceKeys, EntryValue, HostValue};
use gpui_kit::TestAppContext;
use support::{
    login_host::LoginHost,
    session::Window,
    vault_host::{VaultHost, VaultKey},
};

const PASSWORD: &str = "invented password of the host";
const CODE: &str = "246810";
const LOST: &str = "The connection to the host was lost.";

/// What a screen reader says as long as CryTerm tries, without the time.
fn trying(reason: &str) -> Option<String> {
    Some(format!("{reason} CryTerm tries again by itself."))
}

/// Opens a Session with this Host and saves its password.
async fn connected<'a>(target: &VaultHost, cx: &'a mut TestAppContext) -> Window<'a> {
    let mut window = Window::open_with(vec![target.clone()], cx).await;
    open(&mut window, target);
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.click("accept-host-key");
    window.wait_for_state(SessionState::AwaitingLogin);
    window.click("save-password");
    window.focus("login-password");
    window.input(PASSWORD);
    window.press("enter");
    window
}

fn open(window: &mut Window, target: &VaultHost) {
    window.sessions(|sessions, window, cx| sessions.open_another(target, window, cx));
    window.look_at_shown();
}

/// Ends the connection and waits until the Session has noticed.
fn lose(window: &mut Window, host: &LoginHost) {
    host.hang_up();
    window.wait_for_state(SessionState::WaitingToReconnect);
}

fn states(window: &mut Window) -> Vec<SessionState> {
    window.sessions(|sessions, _, cx| {
        let sessions = sessions.terminals(cx).filter_map(|it| it.session());
        sessions.map(|session| session.read(cx).state()).collect()
    })
}

#[gpui_kit::test]
async fn comes_back_with_its_history(cx: &mut TestAppContext) {
    let host = LoginHost::new("return-history", PASSWORD);
    let mut window = connected(&host.target("atlas"), cx).await;
    window.wait_for_state(SessionState::Connected);
    host.write("what was there before");
    window.wait_until("the output is there", |window| {
        window.screen().starts_with("what was there before")
    });
    host.hang_up();
    window.wait_for_state(SessionState::WaitingToReconnect);
    assert_eq!(window.label("session-notice"), trying(LOST));
    // Nobody gets this.
    window.input("lost");
    window.wait_for_state(SessionState::Connected);
    assert!(!window.is_there("session-notice"));
    assert_eq!(window.form_dialog(), None);
    assert!(window.screen().starts_with("what was there before"));
    window.input("x");
    window.wait_until("the host gets the input", |_| !host.typed().is_empty());
    assert_eq!(host.typed(), "x");
    assert_eq!(host.connections(), 2);
}

/// The time goes by for the Session, but not for the network.
#[gpui_kit::test]
async fn waits_longer_from_one_attempt_to_the_next(cx: &mut TestAppContext) {
    let host = LoginHost::new("return-waits", PASSWORD);
    let mut window = connected(&host.target("atlas"), cx).await;
    window.wait_for_state(SessionState::Connected);
    host.set_answers(false);
    lose(&mut window, &host);
    let assert_waits = |window: &mut Window, seconds: u64| {
        let longest = Duration::from_secs(seconds);
        // Some of it has gone by already.
        window.advance_clock(longest / 2 - Duration::from_millis(400));
        assert_eq!(window.state(), SessionState::WaitingToReconnect);
        window.advance_clock(longest / 2 + Duration::from_millis(400));
        assert_eq!(window.state(), SessionState::Connecting);
    };
    let label = window.label("session-notice");
    for seconds in [1, 2, 4, 8, 16, 32, 60, 60] {
        assert_waits(&mut window, seconds);
        assert_eq!(window.label("session-notice"), label);
        window.wait_until("the attempt reaches the host", |_| {
            host.unfinished_logins() == 1
        });
        lose(&mut window, &host);
    }

    host.set_answers(true);
    window.advance_clock(Duration::from_secs(60));
    window.wait_for_state(SessionState::Connected);
    // The Host could answer before the test looks at the attempt.
    host.set_answers(false);
    // This one has not lasted.
    lose(&mut window, &host);
    assert_waits(&mut window, 60);
    host.set_answers(true);
    window.wait_for_state(SessionState::Connected);
    window.advance_clock(Duration::from_secs(10));
    host.set_answers(false);
    lose(&mut window, &host);
    assert_waits(&mut window, 1);
    host.set_answers(true);
    window.wait_for_state(SessionState::Connected);
}

#[gpui_kit::test]
async fn goes_on_while_nobody_answers_there(cx: &mut TestAppContext) {
    let host = LoginHost::new("return-gone", PASSWORD);
    let target = host.target("atlas");
    let mut window = connected(&target, cx).await;
    window.wait_for_state(SessionState::Connected);
    lose(&mut window, &host);
    drop(host);
    let reason = format!(
        "Cannot reach an SSH server at 127.0.0.1, port {}.",
        target.port
    );
    // Stops short of the time after which the vault locks by itself.
    for _ in 0..8 {
        window.advance_clock(Duration::from_secs(60));
        window.wait_for_state(SessionState::WaitingToReconnect);
        assert_eq!(window.label("session-notice"), trying(&reason));
    }
    window.click("stop-reconnecting");
    assert_eq!(window.state(), SessionState::Ended(EndReason::ClosedByUser));
    window.advance_clock(Duration::from_secs(120));
    assert_eq!(window.state(), SessionState::Ended(EndReason::ClosedByUser));
    // One that the user begins fails for good.
    window.click("reconnect");
    window.wait_for_end(EndReason::Unreachable);
    window.advance_clock(Duration::from_secs(120));
    assert_eq!(window.state(), SessionState::Ended(EndReason::Unreachable));
}

#[gpui_kit::test]
async fn stops_and_goes_ahead_when_the_user_wants(cx: &mut TestAppContext) {
    let host = LoginHost::new("return-wish", PASSWORD);
    let atlas = host.target("atlas");
    let mut window = connected(&atlas, cx).await;
    window.wait_for_state(SessionState::Connected);
    // Right away, without any time going by.
    let connect: [fn(&mut Window, &VaultHost); 2] = [
        |window, _| window.click("reconnect"),
        |window, atlas| {
            window.sessions(|sessions, window, cx| sessions.connect(atlas, window, cx));
        },
    ];
    for connect in connect {
        host.set_answers(false);
        lose(&mut window, &host);
        connect(&mut window, &atlas);
        assert_eq!(window.state(), SessionState::Connecting);
        host.set_answers(true);
        window.wait_for_state(SessionState::Connected);
    }
    assert_eq!(window.titles(), ["Vault", "atlas"]);

    // During an attempt as well.
    host.set_answers(false);
    lose(&mut window, &host);
    window.wait_until("the attempt reaches the host", |_| {
        host.unfinished_logins() == 1
    });
    window.click("stop-reconnecting");
    window.wait_for_end(EndReason::ClosedByUser);
    host.set_answers(true);
    window.advance_clock(Duration::from_secs(60));
    assert_eq!(window.state(), SessionState::Ended(EndReason::ClosedByUser));

    // What the user ends does not come back.
    window.click("reconnect");
    window.wait_for_state(SessionState::Connected);
    window.disconnect(1);
    window.wait_for_end(EndReason::ClosedByUser);
    window.advance_clock(Duration::from_secs(60));
    assert_eq!(window.state(), SessionState::Ended(EndReason::ClosedByUser));
}

#[gpui_kit::test]
async fn goes_on_by_itself_when_the_user_was_too_early(cx: &mut TestAppContext) {
    let host = LoginHost::new("return-early", PASSWORD);
    let mut window = connected(&host.target("atlas"), cx).await;
    window.wait_for_state(SessionState::Connected);
    host.set_answers(false);
    lose(&mut window, &host);
    window.click("reconnect");
    window.wait_until("the attempt reaches the host", |_| {
        host.unfinished_logins() == 1
    });
    lose(&mut window, &host);
    host.set_answers(true);
    window.advance_clock(Duration::from_secs(60));
    window.wait_for_state(SessionState::Connected);
}

#[gpui_kit::test]
async fn asks_nothing_by_itself(cx: &mut TestAppContext) {
    let host = LoginHost::with_code("return-code", PASSWORD, CODE);
    let atlas = host.target("atlas");
    let mut window = connected(&atlas, cx).await;
    let answer = |window: &mut Window| {
        window.wait_until("the host wants a code", |window| {
            window
                .form_dialog()
                .is_some_and(|dialog| !dialog.contains("password"))
        });
        window.input(CODE);
        window.press("enter");
        window.wait_for_state(SessionState::Connected);
    };
    window.wait_until("the host has the password", |_| {
        host.received().iter().any(|it| it.ends_with(PASSWORD))
    });
    answer(&mut window);

    host.hang_up();
    window.wait_for_state(SessionState::NeedsUser(Need::Answer));
    assert_eq!(window.form_dialog(), None);
    assert_eq!(window.terminal_focused(), Some(true));
    let notice = window.label("session-notice");
    assert_eq!(notice.as_deref(), Some("atlas asks for a code."));
    let mark = Some("Needs an answer".to_owned());
    assert_eq!(window.tabs()[1].1, mark);
    // No login stays half finished, and none begins.
    window.wait_until("the attempt is over", |_| host.unfinished_logins() == 0);
    let connections = host.connections();
    window.advance_clock(Duration::from_secs(120));
    assert_eq!(host.connections(), connections);
    window.click("reconnect");
    answer(&mut window);

    // The user begins an attempt, but it is another one after the Vault was locked.
    host.set_answers(false);
    lose(&mut window, &host);
    window.click("reconnect");
    assert_eq!(window.state(), SessionState::Connecting);
    window.press_lock();
    host.set_answers(true);
    window.unlock();
    window.wait_for_state(SessionState::NeedsUser(Need::Answer));
    assert_eq!(window.form_dialog(), None);
}

#[gpui_kit::test]
async fn leaves_what_is_not_clear_to_the_user(cx: &mut TestAppContext) {
    let host = LoginHost::new("return-unclear", PASSWORD);
    let mut window = connected(&host.target("atlas"), cx).await;
    window.wait_for_state(SessionState::Connected);
    let known = window.vault(|vault, _| vault.contents().unwrap().known_hosts.clone());

    lose(&mut window, &host);
    window.change_elsewhere(|contents| contents.known_hosts.clear());
    window.wait_for_state(SessionState::NeedsUser(Need::HostKey));
    let notice = window.label("session-notice");
    assert_eq!(
        notice.as_deref(),
        Some("The host key of atlas is not confirmed.")
    );
    assert!(!window.asks_for_host_key());

    let trusted = known.clone();
    window.change_elsewhere(|contents| contents.known_hosts = trusted);
    window.click("reconnect");
    window.wait_for_state(SessionState::Connected);
    lose(&mut window, &host);
    let other = VaultKey::generate("return-unclear-other").key;
    let other = other.public_key().to_openssh().unwrap();
    window.change_elsewhere(|contents| contents.known_hosts[0].keys = vec![other]);
    window.wait_for_end(EndReason::HostKeyChanged);
    let connections = host.connections();
    window.advance_clock(Duration::from_secs(120));
    window.watch(Duration::from_millis(200));
    assert_eq!(host.connections(), connections);

    window.change_elsewhere(|contents| contents.known_hosts = known);
    window.click("reconnect");
    window.wait_for_state(SessionState::Connected);
    lose(&mut window, &host);
    window.change_elsewhere(|contents| {
        let keys = DeviceKeys::random();
        contents.devices.push(Device {
            id: keys.id,
            name: "studio".to_owned(),
            public_key: keys.private_key.public_key(),
            added_at: SystemTime::UNIX_EPOCH,
            pushes: 0,
            removed: None,
        });
        contents.conflicts.push(Conflict {
            id: ConflictId::random(),
            at: SystemTime::now(),
            device: Some(keys.id),
            other: EntryValue::Host(contents.hosts[0].id, HostValue::Port(2222)),
        });
    });
    window.wait_for_state(SessionState::NeedsUser(Need::Decision));
    assert!(window.dialogs().is_empty());
    window.click("reconnect");
    assert_eq!(window.dialogs(), ["Connect with the current values?"]);
}

#[gpui_kit::test]
async fn rests_while_the_vault_is_locked(cx: &mut TestAppContext) {
    let host = LoginHost::new("return-locked", PASSWORD);
    let mut window = connected(&host.target("atlas"), cx).await;
    window.wait_for_state(SessionState::Connected);
    let assert_rests = |window: &mut Window| {
        let connections = host.connections();
        window.advance_clock(Duration::from_secs(120));
        window.watch(Duration::from_millis(200));
        assert_eq!(window.state(), SessionState::WaitingToReconnect);
        assert_eq!(host.connections(), connections);
    };
    let assert_returns = |window: &mut Window| {
        window.unlock();
        window.wait_for_state(SessionState::Connected);
        assert_eq!(window.form_dialog(), None);
    };

    window.press_lock();
    lose(&mut window, &host);
    assert_rests(&mut window);
    assert_returns(&mut window);

    lose(&mut window, &host);
    window.press_lock();
    assert_rests(&mut window);
    assert_returns(&mut window);

    host.set_answers(false);
    lose(&mut window, &host);
    window.wait_until("the attempt reaches the host", |_| {
        host.unfinished_logins() == 1
    });
    window.press_lock();
    window.wait_until("the attempt is over", |_| host.unfinished_logins() == 0);
    host.set_answers(true);
    assert_rests(&mut window);
    assert_returns(&mut window);
}

#[gpui_kit::test]
async fn brings_twelve_sessions_back_four_at_a_time(cx: &mut TestAppContext) {
    let host = LoginHost::new("return-twelve", PASSWORD);
    let atlas = host.target("atlas");
    let mut window = connected(&atlas, cx).await;
    // Only now is its password in the Vault, for the others.
    window.wait_for_state(SessionState::Connected);
    for _ in 1..12 {
        open(&mut window, &atlas);
    }
    let wait_for_all = |window: &mut Window, state| {
        window.wait_until("all sessions get there", |window| {
            states(window) == [state; 12]
        });
    };
    wait_for_all(&mut window, SessionState::Connected);
    host.set_answers(false);
    host.hang_up();
    window.wait_until("four of them reach the host", |_| {
        host.unfinished_logins() == 4
    });
    window.advance_clock(Duration::from_secs(1));
    window.watch(Duration::from_millis(300));
    assert_eq!(host.unfinished_logins(), 4);
    host.set_answers(true);
    wait_for_all(&mut window, SessionState::Connected);
    assert_eq!(host.most_unfinished_logins(), 4);
    assert_eq!(host.connections(), 24);
}
