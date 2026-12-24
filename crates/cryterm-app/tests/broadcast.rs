//! What the user enters goes to several terminals at once.

mod support;

use cryterm_app::SessionState;
use gpui_kit::TestAppContext;
use support::{
    login_host::LoginHost,
    session::{Keys, Window},
    splits::{SPLIT_BELOW, SPLIT_RIGHT, log_in, names, open, split, start},
    vault_host::VaultHost,
};

const BROADCAST: Keys = ("cmd-shift-i", "ctrl-shift-i");
const FOCUS_MODE: Keys = ("cmd-shift-m", "ctrl-shift-m");
const CONFIRM: &str = "secondary-enter";
const NAMES: [&str; 3] = ["atlas", "harbor", "delta"];

type Hosts = [(LoginHost, VaultHost); 3];

/// All three in one tab, of which "delta" is the active one.
async fn open_three<'a>(hosts: &Hosts, cx: &'a mut TestAppContext) -> Window<'a> {
    let mut window = open(hosts, cx).await;
    split(&mut window, SPLIT_RIGHT, "harbor");
    split(&mut window, SPLIT_BELOW, "delta");
    window
}

/// What stands above the terminals.
fn status(window: &mut Window) -> Option<String> {
    window.label("broadcast")
}

/// Waits until exactly this has come in at each of them since the start.
#[track_caller]
fn assert_typed<const N: usize>(
    window: &mut Window,
    hosts: &[(LoginHost, VaultHost); N],
    typed: [&str; N],
) {
    window.wait_until("the hosts get the input", |_| {
        let mut hosts = hosts.iter().zip(typed);
        hosts.all(|((host, _), typed)| host.typed().len() >= typed.len())
    });
    window.settle();
    let actual = hosts.each_ref().map(|(host, _)| host.typed());
    assert_eq!(actual, typed);
}

/// Shows this on the Host and waits until its terminal has it.
fn write(window: &mut Window, hosts: &Hosts, index: usize, output: &str) {
    hosts[index].0.write(&format!("{output}ready"));
    window.wait_until("the terminal shows it", |window| {
        window.sessions(|sessions, _, cx| {
            let terminal = sessions.terminals(cx).nth(index).unwrap().terminal(cx);
            terminal.read(cx).screen_text().contains("ready")
        })
    });
}

#[gpui_kit::test]
async fn sends_everything_once_in_the_form_each_program_wants(cx: &mut TestAppContext) {
    let hosts = start("broadcast-forms", NAMES);
    let mut window = open_three(&hosts, cx).await;
    // Cursor keys of an application, and Bracketed Paste.
    write(&mut window, &hosts, 0, "\x1b[?1h");
    write(&mut window, &hosts, 1, "\x1b[?2004h");
    assert_eq!(status(&mut window), None);
    window.press_keys(BROADCAST);
    let expected = "Broadcasting to 3 of 3 terminals";
    assert_eq!(status(&mut window).as_deref(), Some(expected));

    window.input("ls");
    window.press("up");
    window.compose("a", "ä");
    window.paste("x y".to_owned());
    window.press("ctrl-c");
    assert_typed(
        &mut window,
        &hosts,
        [
            "ls\x1bOAäx y\x03",
            "ls\x1b[Aä\x1b[200~x y\x1b[201~\x03",
            "ls\x1b[Aäx y\x03",
        ],
    );

    window.press_keys(BROADCAST);
    assert_eq!(status(&mut window), None);
    window.input("!");
    window.wait_until("the host has it", |_| hosts[2].0.typed().ends_with('!'));
    assert!(!hosts[0].0.typed().ends_with('!'));
}

#[gpui_kit::test]
async fn leaves_out_what_the_user_takes_out(cx: &mut TestAppContext) {
    let hosts = start("broadcast-out", NAMES);
    let mut window = open_three(&hosts, cx).await;
    window.press_keys(BROADCAST);
    let sign = |window: &mut Window, name: &str| {
        let labels = window.sign_labels();
        labels.into_iter().find(|label| label.contains(name))
    };
    let out = Some("Take harbor out of the broadcast".to_owned());
    assert_eq!(sign(&mut window, "harbor"), out);
    window.click_in_pane("harbor", "broadcast-sign");
    let expected = "Broadcasting to 2 of 3 terminals";
    assert_eq!(status(&mut window).as_deref(), Some(expected));
    let back = Some("Broadcast to harbor as well".to_owned());
    assert_eq!(sign(&mut window, "harbor"), back);

    // It is the active one now, and out.
    window.click_pane("harbor");
    window.input("h");
    assert_typed(&mut window, &hosts, ["", "h", ""]);
    window.click_pane("atlas");
    window.input("a");
    assert_typed(&mut window, &hosts, ["a", "h", "a"]);
    window.click_in_pane("harbor", "broadcast-sign");
    window.input("b");
    assert_typed(&mut window, &hosts, ["ab", "hb", "ab"]);

    // The list of the Focus Mode has the signs as well.
    window.press_keys(FOCUS_MODE);
    assert_eq!(names(&mut window), ["harbor"]);
    assert_eq!(window.sign_labels().len(), 4);
    window.press_keys(FOCUS_MODE);

    // One alone is no Broadcast.
    window.click_in_pane("atlas", "broadcast-sign");
    window.click_in_pane("delta", "broadcast-sign");
    assert_eq!(status(&mut window), None);
    assert_eq!(window.terminal_focused(), Some(true));
}

#[gpui_kit::test]
async fn leaves_out_what_is_new_or_comes_back(cx: &mut TestAppContext) {
    let hosts = start("broadcast-lost", NAMES);
    let mut window = open(&hosts, cx).await;
    // There is nothing to choose from yet.
    window.press_keys(BROADCAST);
    assert_eq!(status(&mut window), None);
    split(&mut window, SPLIT_RIGHT, "harbor");
    window.press_keys(BROADCAST);
    split(&mut window, SPLIT_BELOW, "delta");
    let expected = "Broadcasting to 2 of 3 terminals";
    assert_eq!(status(&mut window).as_deref(), Some(expected));
    window.click_in_pane("delta", "broadcast-sign");
    window.input("a");
    assert_typed(&mut window, &hosts, ["a", "a", "a"]);

    hosts[0].0.hang_up();
    window.wait_until("it is out", |window| {
        status(window).as_deref() == Some(expected)
    });
    window.input("b");
    assert_typed(&mut window, &hosts, ["a", "ab", "ab"]);
    window.look_at_pane(0);
    window.wait_until("it cannot come back by itself", |window| {
        matches!(window.state(), SessionState::NeedsUser(_))
    });
    window.click_in_pane("atlas", "reconnect");
    log_in(&mut window);
    window.click_pane("harbor");
    window.input("c");
    assert_typed(&mut window, &hosts, ["a", "abc", "abc"]);
}

#[gpui_kit::test]
async fn asks_once_for_all_production_hosts(cx: &mut TestAppContext) {
    let mut hosts = start("broadcast-production", NAMES);
    for (_, target) in &mut hosts[..2] {
        target.host.is_production = true;
    }
    let mut window = open_three(&hosts, cx).await;
    let question = |window: &mut Window| window.label("risky-input");

    window.press_keys(BROADCAST);
    let expected = "Production\nBroadcast to 2 production hosts?\natlas\nharbor\n\
                    All that you type goes to them as well.";
    assert_eq!(question(&mut window).as_deref(), Some(expected));
    window.press("escape");
    assert_eq!(status(&mut window), None);
    window.input("d");
    assert_typed(&mut window, &hosts, ["", "", "d"]);

    window.press_keys(BROADCAST);
    window.press(CONFIRM);
    let expected = "Broadcasting to 3 of 3 terminals";
    assert_eq!(status(&mut window).as_deref(), Some(expected));
    window.input("ls");
    window.press("enter");
    assert_eq!(question(&mut window), None);
    window.input("reboot");
    let before = ["ls\rreboot", "ls\rreboot", "dls\rreboot"];
    assert_typed(&mut window, &hosts, before);

    window.press("enter");
    let asked = question(&mut window).unwrap();
    assert!(asked.contains("Send this to atlas, harbor?"), "{asked}");
    window.input("more");
    assert_typed(&mut window, &hosts, before);
    window.press("escape");
    assert_typed(&mut window, &hosts, before);

    window.press("enter");
    window.press(CONFIRM);
    let after = ["ls\rreboot\r", "ls\rreboot\r", "dls\rreboot\r"];
    assert_typed(&mut window, &hosts, after);
    assert_eq!(question(&mut window), None);
}

#[gpui_kit::test]
async fn ends_when_the_vault_locks(cx: &mut TestAppContext) {
    let mut hosts = start("broadcast-lock", NAMES);
    hosts[0].1.host.is_production = true;
    let mut window = open_three(&hosts, cx).await;
    window.press_keys(BROADCAST);
    window.press(CONFIRM);
    window.input("reboot");
    window.press("enter");
    assert!(window.is_there("risky-input"));
    window.press_lock();
    window.unlock();
    assert_eq!(status(&mut window), None);
    assert!(!window.is_there("risky-input"));
    window.input("d");
    assert_typed(&mut window, &hosts, ["reboot", "reboot", "rebootd"]);
}

#[gpui_kit::test]
async fn keeps_the_wheel_and_the_answers_of_a_terminal_to_itself(cx: &mut TestAppContext) {
    let hosts = start("broadcast-own", NAMES);
    let mut window = open_three(&hosts, cx).await;
    window.press_keys(BROADCAST);
    // Asks the terminal for its state.
    write(&mut window, &hosts, 0, "\x1b[5n");
    assert_typed(&mut window, &hosts, ["\x1b[0n", "", ""]);
    // A full screen program without mouse support gets cursor keys for the wheel.
    write(&mut window, &hosts, 2, "\x1b[?1049h\x1b[?1007h");
    window.click_pane("delta");
    window.scroll_pane("delta");
    window.wait_until("the program gets it", |_| !hosts[2].0.typed().is_empty());
    window.settle();
    assert_eq!(hosts[0].0.typed(), "\x1b[0n");
    assert_eq!(hosts[1].0.typed(), "");
}
