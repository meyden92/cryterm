//! Changing the shortcuts in the Area "Settings".

mod support;

use std::time::Duration;

use cryterm_app::VaultPhase;
use cryterm_vault::{Contents, Shortcuts};
use gpui_kit::{OperatingSystem, TestAppContext, test::TestWindowExt};
use support::{
    network::silent_host,
    session::{Window, data_dir_with_vault, run_on},
    target,
};

/// Commands have buttons with the same ID elsewhere.
const SECTION: &str = "Keyboard shortcuts";

/// How GPUI Kit shows these keys on the system that the test runs on. It does not
/// know the one that the test asks for.
const CTRL_SHIFT: &str = if cfg!(target_os = "macos") {
    "⌃⇧"
} else {
    "Ctrl+Shift+"
};

async fn open(cx: &mut TestAppContext) -> Window<'_> {
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click_area("Settings");
    window
}

/// Clicks a button in the row of a command.
fn click(window: &mut Window, row: &'static str, button: &'static str) {
    window.draw();
    window.update(|window, cx| window.within(SECTION).within(row).click(button, cx));
    window.advance_clock(Duration::ZERO);
}

/// The label of something in the row of a command.
fn label(window: &mut Window, row: &'static str, id: &'static str) -> Option<String> {
    window.draw();
    window.update(|window, _| {
        let element = window.within(SECTION).within(row).try_find(id)?;
        element.label().map(str::to_owned)
    })
}

fn keys(window: &mut Window, row: &'static str) -> String {
    label(window, row, "keys").expect("the row shows its keys")
}

/// Records these keys for a command.
fn record(window: &mut Window, row: &'static str, keys: &str) {
    click(window, row, "change");
    window.press(keys);
}

fn stored(window: &mut Window) -> Shortcuts {
    window.vault(|vault, _| vault.contents().unwrap().shortcuts.clone())
}

#[gpui_kit::test]
async fn changes_removes_and_resets_a_shortcut_on_every_system(cx: &mut TestAppContext) {
    for (os, usual, own) in [
        (OperatingSystem::Mac, "cmd-b", "cmd-j"),
        (OperatingSystem::Windows, "ctrl-shift-b", "ctrl-alt-f5"),
        (OperatingSystem::Linux, "ctrl-shift-b", "alt-j"),
    ] {
        run_on(os, cx);
        let mut window = open(cx).await;
        let row = "toggle-side-panel";
        let toggles = |window: &mut Window, keys: &str| {
            window.click_area("Hosts");
            let before = window.is_there("side-panel");
            window.press(keys);
            let after = window.is_there("side-panel");
            window.click_area("Settings");
            before != after
        };
        let usual_text = keys(&mut window, row);
        assert!(!window.is_there("reset-all-shortcuts"));

        record(&mut window, row, own);
        assert_ne!(keys(&mut window, row), usual_text, "on {os:?}");
        assert!(toggles(&mut window, own), "on {os:?}");
        assert!(!toggles(&mut window, usual), "on {os:?}");
        // The other systems keep theirs.
        let Shortcuts { mac, other } = stored(&mut window);
        let is_mac = os == OperatingSystem::Mac;
        assert_eq!((mac.len(), other.len()), (is_mac.into(), (!is_mac).into()));

        click(&mut window, row, "remove");
        assert_eq!(keys(&mut window, row), "None", "on {os:?}");
        assert!(!toggles(&mut window, own) && !toggles(&mut window, usual));

        click(&mut window, row, "reset");
        assert_eq!(keys(&mut window, row), usual_text, "on {os:?}");
        assert!(toggles(&mut window, usual), "on {os:?}");
        assert!(stored(&mut window) == Shortcuts::default());

        record(&mut window, row, own);
        click(&mut window, "terminal-copy", "remove");
        window.click("reset-all-shortcuts");
        assert_eq!(window.dialogs(), ["Reset all shortcuts?"]);
        window.press("escape");
        assert!(stored(&mut window) != Shortcuts::default());
        window.click("reset-all-shortcuts");
        window.click("answer-yes");
        assert!(stored(&mut window) == Shortcuts::default());
        assert!(toggles(&mut window, usual), "on {os:?}");
        window.close();
        cx.update(|cx| cx.clear_key_bindings());
    }
}

#[gpui_kit::test]
async fn takes_only_keys_that_type_nothing(cx: &mut TestAppContext) {
    let cases = [
        (
            OperatingSystem::Mac,
            &["a", "shift-a", "alt-a", "enter"][..],
            &["cmd-j", "ctrl-j", "f6", "shift-f6"][..],
        ),
        (
            OperatingSystem::Windows,
            &["a", "shift-a", "enter", "ctrl-alt-q", "cmd-j"],
            &["ctrl-j", "alt-j", "f6", "ctrl-alt-left"],
        ),
    ];
    for (os, refused, taken) in cases {
        run_on(os, cx);
        let mut window = open(cx).await;
        for keys in refused {
            record(&mut window, "new-host", keys);
            assert!(window.is_there("recorder"), "{keys} on {os:?}");
            assert!(window.is_there("refusal"), "{keys} on {os:?}");
            window.press("escape");
            assert!(!window.is_there("recorder"), "{keys} on {os:?}");
        }
        assert!(stored(&mut window) == Shortcuts::default());
        for keys in taken {
            record(&mut window, "new-host", keys);
            assert!(!window.is_there("recorder"), "{keys} on {os:?}");
        }
        window.press(taken.last().unwrap());
        assert!(window.is_there("host-form-title"), "on {os:?}");
        window.close();
        cx.update(|cx| cx.clear_key_bindings());
    }
}

/// While a shortcut is recorded, its keys do nothing else.
#[gpui_kit::test]
async fn takes_a_shortcut_from_another_command_only_after_a_question(cx: &mut TestAppContext) {
    run_on(OperatingSystem::Linux, cx);
    let mut window = open(cx).await;
    record(&mut window, "new-host", "ctrl-shift-l");
    assert!(!window.is_locked());
    let taken = format!("{CTRL_SHIFT}L belongs to “Lock vault”.");
    assert_eq!(
        label(&mut window, "new-host", "note").as_deref(),
        Some(taken.as_str())
    );
    click(&mut window, "new-host", "leave");
    assert!(stored(&mut window) == Shortcuts::default());

    record(&mut window, "new-host", "ctrl-shift-l");
    click(&mut window, "new-host", "use-here");
    assert_eq!(keys(&mut window, "new-host"), format!("{CTRL_SHIFT}L"));
    assert_eq!(keys(&mut window, "lock"), "None");
    window.press("ctrl-shift-l");
    assert!(!window.is_locked());
    assert!(window.is_there("host-form-title"));

    // The settings have the keyboard at the question.
    window.click_area("Settings");
    record(&mut window, "new-session", "ctrl-shift-l");
    window.press("tab");
    window.press("enter");
    assert_eq!(keys(&mut window, "new-session"), format!("{CTRL_SHIFT}L"));
    assert_eq!(keys(&mut window, "new-host"), "None");
    // It is still in the row, though the button that was pressed is gone.
    window.press("tab");
    window.press("enter");
    assert!(window.is_there("recorder"));
    window.press("escape");
    record(&mut window, "new-host", "ctrl-shift-l");
    click(&mut window, "new-host", "use-here");

    // Its own keys are not taken.
    window.click_area("Settings");
    record(&mut window, "new-host", "ctrl-shift-l");
    assert!(!window.is_there("use-here") && !window.is_there("recorder"));
}

/// Not even while the user still holds them.
#[gpui_kit::test]
async fn keeps_the_recorded_keys_from_the_commands_until_they_are_let_go(cx: &mut TestAppContext) {
    run_on(OperatingSystem::Linux, cx);
    let mut window = open(cx).await;
    click(&mut window, "new-host", "change");
    window.hold("ctrl-shift-l");
    assert!(!window.is_locked());
    assert!(window.is_there("use-here"));
    click(&mut window, "new-host", "leave");
    click(&mut window, "new-host", "change");
    window.hold("f6");
    assert_eq!(keys(&mut window, "new-host"), "F6");
    assert_eq!(window.shown_area(), "Settings");

    window.press("f6");
    assert!(window.is_there("host-form-title"));
    window.press("ctrl-shift-l");
    assert!(window.is_locked());
}

#[gpui_kit::test]
async fn asks_no_longer_once_another_device_has_settled_it(cx: &mut TestAppContext) {
    run_on(OperatingSystem::Linux, cx);
    let mut window = open(cx).await;
    record(&mut window, "new-host", "ctrl-shift-l");
    assert!(window.is_there("use-here"));
    window.change_elsewhere(|contents| {
        let own = &mut contents.shortcuts.other;
        own.insert("lock".to_owned(), Some("f9".to_owned()));
    });
    assert!(!window.is_there("use-here"));
    assert_eq!(keys(&mut window, "lock"), "F9");
}

#[gpui_kit::test]
async fn stops_recording_when_the_user_goes_elsewhere(cx: &mut TestAppContext) {
    run_on(OperatingSystem::Linux, cx);
    let mut window = open(cx).await;
    click(&mut window, "new-host", "change");
    window.click_area("Hosts");
    window.press("ctrl-shift-k");
    assert!(window.palette().is_some());
    window.press("escape");

    window.click_area("Settings");
    click(&mut window, "new-host", "change");
    // The keys belong to the other command now.
    click(&mut window, "new-session", "change");
    window.press("f6");
    assert_eq!(keys(&mut window, "new-session"), "F6");
    assert_eq!(keys(&mut window, "new-host"), "None");

    click(&mut window, "new-host", "change");
    window.vault(|vault, cx| vault.lock(cx));
    assert!(window.is_locked());
    // Reaches the password field instead.
    window.unlock();
    assert!(!window.is_there("recorder"));
    assert_eq!(stored(&mut window).other.len(), 1);
    window.press("ctrl-shift-k");
    assert!(window.palette().is_some());
}

#[gpui_kit::test]
async fn warns_about_keys_that_programs_use(cx: &mut TestAppContext) {
    run_on(OperatingSystem::Linux, cx);
    let mut window = open(cx).await;
    let note = |window: &mut Window| label(window, "new-host", "note");
    let warning = "Programs in the terminal no longer get these keys.";
    for (keys, expected) in [("ctrl-r", Some(warning)), ("ctrl-,", None)] {
        record(&mut window, "new-host", keys);
        assert_eq!(note(&mut window).as_deref(), expected, "{keys}");
    }
}

#[gpui_kit::test]
async fn follows_the_other_devices_and_settles_their_conflicts(cx: &mut TestAppContext) {
    run_on(OperatingSystem::Linux, cx);
    let mut window = open(cx).await;
    window.change_elsewhere(|contents| {
        let own = &mut contents.shortcuts.other;
        // Two for the same keys, which are also the usual ones of a third.
        for id in ["toggle-side-panel", "new-host"] {
            own.insert(id.to_owned(), Some("ctrl-shift-w".to_owned()));
        }
        own.insert("import-hosts".to_owned(), Some("no-such-key-".to_owned()));
        own.insert("of-a-newer-app".to_owned(), Some("f9".to_owned()));
        let mac = &mut contents.shortcuts.mac;
        mac.insert("lock".to_owned(), None);
    });
    // The first one in the list wins.
    assert_eq!(keys(&mut window, "new-host"), format!("{CTRL_SHIFT}W"));
    for row in ["toggle-side-panel", "close-terminal"] {
        assert_eq!(keys(&mut window, row), "None", "{row}");
        let note = format!("{CTRL_SHIFT}W belongs to “New host”.");
        assert_eq!(label(&mut window, row, "note"), Some(note));
    }
    let note = label(&mut window, "import-hosts", "note").unwrap();
    assert_eq!(note, "CryTerm cannot read this shortcut.");
    assert_eq!(keys(&mut window, "lock"), format!("{CTRL_SHIFT}L"));

    // What this app does not know stays.
    record(&mut window, "new-host", "f6");
    assert!(stored(&mut window).other.contains_key("of-a-newer-app"));
    assert_eq!(
        keys(&mut window, "toggle-side-panel"),
        format!("{CTRL_SHIFT}W")
    );
    window.press("ctrl-shift-l");
    assert!(window.is_locked());
}

#[gpui_kit::test]
async fn keeps_every_other_key_however_often_a_shortcut_changes(cx: &mut TestAppContext) {
    run_on(OperatingSystem::Linux, cx);
    let mut window = open(cx).await;
    let count =
        |window: &mut Window| window.update(|_, cx| cx.key_bindings().borrow().bindings().count());
    record(&mut window, "new-host", "f6");
    let before = count(&mut window);
    for number in 0..100 {
        let keys = format!("f{}", 6 + number % 2);
        window.vault(|vault, cx| {
            let change = move |contents: &mut Contents| {
                let own = &mut contents.shortcuts.other;
                own.insert("new-host".to_owned(), Some(keys));
            };
            vault.change(change, cx).detach();
        });
        window.advance_clock(Duration::ZERO);
    }
    assert_eq!(count(&mut window), before);
    // Lists and fields still have their keys.
    window.press("ctrl-shift-k");
    window.input("snipx");
    window.press("backspace");
    window.press("enter");
    assert_eq!(window.shown_area(), "Snippets");
}

/// Before the Vault is open, nobody knows what the user has chosen.
#[gpui_kit::test]
async fn applies_as_soon_as_the_vault_is_open(cx: &mut TestAppContext) {
    run_on(OperatingSystem::Linux, cx);
    let dir = data_dir_with_vault();
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    window.click_area("Settings");
    record(&mut window, "new-host", "f6");
    window.close();
    cx.update(|cx| cx.clear_key_bindings());

    let mut window = Window::start(dir.path(), cx).await;
    window.press("f6");
    assert!(window.vault(|vault, _| matches!(vault.phase(), VaultPhase::Locked(_))));
    window.unlock();
    window.press("f6");
    assert!(window.is_there("host-form-title"));
}

#[gpui_kit::test]
async fn everything_can_be_reached_without_a_shortcut(cx: &mut TestAppContext) {
    run_on(OperatingSystem::Linux, cx);
    let (_listener, port) = silent_host();
    let mut window = Window::open(target("no-shortcuts", port), cx).await;
    window.click_tab(0);
    window.click_area("Settings");
    for row in ["open-command-palette", "quit"] {
        click(&mut window, row, "remove");
    }
    window.press("ctrl-shift-k");
    assert_eq!(window.palette(), None);
    window.draw();
    window.update(|window, cx| window.within("title-bar").click("new-session", cx));
    assert!(window.palette().is_some());
    window.press("escape");
    window.press("ctrl-shift-q");
    assert!(window.is_open() && window.dialogs().is_empty());
    window.press_close_button();
    assert!(!window.is_open());
}
