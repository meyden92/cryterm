//! The settings of all terminals in the Area "Settings", and those of a Host in its form.

mod support;

use std::time::{Duration, SystemTime};

use cryterm_app::host_element_id;
use cryterm_terminal::{self as terminal, TerminalSettings};
use cryterm_ui::terminal_themes;
use cryterm_vault::{
    Backspace, Contents, CursorShape, CursorStyle, FontSize, OwnTerminalSettings, TerminalFont,
    Theme,
};
use gpui_kit::{Role, TestAppContext, px, test::TestWindowExt};
use support::{
    network::silent_host,
    session::{Window, data_dir_with_vault},
    target,
    vault_host::VaultHost,
};

/// Every test uses a name of its own.
fn host(name: &str, port: u16, own: OwnTerminalSettings) -> VaultHost {
    let mut host = target(name, port).named(name);
    host.terminal = own;
    host
}

fn own_theme(theme: Theme) -> OwnTerminalSettings {
    OwnTerminalSettings {
        theme: Some(theme),
        ..Default::default()
    }
}

/// Shows the settings, with room for all of them.
fn open_settings(window: &mut Window) {
    window.resize(1200., 4000.);
    window.click_area("Settings");
}

/// Opens a menu and takes the first entry with this text.
fn choose(window: &mut Window, menu: &'static str, text: &str) {
    window.click(menu);
    window.input(text);
    window.press("enter");
}

/// Replaces the number in the field for the font size.
fn type_size(window: &mut Window, size: &str) {
    window.click("font-size");
    let is_mac = cfg!(target_os = "macos");
    window.press(if is_mac { "cmd-a" } else { "ctrl-a" });
    window.input(size);
    window.advance_clock(Duration::ZERO);
}

/// The number that the field for the font size shows.
fn shown_size(window: &mut Window) -> String {
    let field = window.elements(Role::SpinButton).remove(0);
    field.numeric_value().unwrap().to_string()
}

/// What a menu shows as chosen.
fn chosen(window: &mut Window, menu: &'static str) -> Option<String> {
    window.draw();
    window.update(|window, _| window.find(menu).value().map(str::to_owned))
}

fn contents<R>(window: &mut Window, read: impl FnOnce(&Contents) -> R) -> R {
    window.vault(|vault, _| read(vault.contents().expect("the vault is open")))
}

fn stored(window: &mut Window, name: &str) -> OwnTerminalSettings {
    contents(window, |contents| {
        let mut hosts = contents.hosts.iter();
        hosts
            .find(|host| host.name == name)
            .unwrap()
            .terminal
            .clone()
    })
}

/// How the terminal in the tab at this position looks.
fn settings(window: &mut Window, tab: usize) -> TerminalSettings {
    window.look_at(tab);
    let session = window.session.clone().unwrap();
    window.update(|_, cx| {
        let terminal = session.read(cx).terminal().read(cx);
        terminal.settings().clone()
    })
}

fn connect(window: &mut Window, host: &VaultHost) {
    window.sessions(|sessions, window, cx| sessions.connect(host, window, cx));
}

/// Shows the form for the Host.
fn edit(window: &mut Window, host: &VaultHost) {
    window.click_tab(0);
    window.click_area("Hosts");
    window.draw();
    let id = host_element_id(host.id);
    window.update(|window, cx| window.click(id, cx));
    window.click("edit-host");
}

#[gpui_kit::test]
async fn applies_every_choice_to_all_open_sessions(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let own = OwnTerminalSettings {
        theme: Some(Theme::Nord),
        font_size: FontSize::new(20),
        ..Default::default()
    };
    let own = host("settings-own", port, own);
    let plain = host("settings-plain", port, Default::default());
    let mut window = Window::open_with(vec![own.clone(), plain.clone()], cx).await;
    connect(&mut window, &own);
    connect(&mut window, &plain);
    window.click_tab(0);
    window.toggle_palette();
    window.choose(&format!("somebody@127.0.0.1:{port}"));
    // With the first of the two keys.
    window.press("enter");
    assert_eq!(window.titles().len(), 4);
    window.click_tab(0);
    let default = TerminalSettings::default();
    for tab in [2, 3] {
        assert_eq!(settings(&mut window, tab), default);
    }

    open_settings(&mut window);
    choose(&mut window, "choose-theme", "solarized light");
    type_size(&mut window, "24");
    window.click("Underline");
    window.click("blinking");
    window.click("Control-H (^H)");
    let expected = TerminalSettings {
        colors: &terminal_themes::SOLARIZED_LIGHT,
        font_size: px(24.),
        cursor: terminal::CursorStyle {
            shape: terminal::CursorShape::Underline,
            blinks: true,
        },
        backspace: terminal::Backspace::ControlH,
        ..default
    };
    for tab in [2, 3] {
        assert_eq!(settings(&mut window, tab), expected, "tab {tab}");
    }
    let of_host = TerminalSettings {
        colors: &terminal_themes::NORD,
        font_size: px(20.),
        ..expected
    };
    assert_eq!(settings(&mut window, 1), of_host);
}

#[gpui_kit::test]
async fn follows_another_device_and_leaves_the_keyboard_alone(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let host = host("settings-elsewhere", port, Default::default());
    let mut window = Window::open_with(vec![host.clone()], cx).await;
    connect(&mut window, &host);
    assert_eq!(window.terminal_focused(), Some(true));
    window.change_elsewhere(|contents| contents.terminal.theme = Theme::Dracula);
    assert_eq!(settings(&mut window, 1).colors, &terminal_themes::DRACULA);
    assert_eq!(window.terminal_focused(), Some(true));

    // While it is locked, the sessions keep what they have.
    window.vault(|vault, cx| vault.lock(cx));
    let session = window.session.clone().unwrap();
    let colors = window.update(|_, cx| {
        let terminal = session.read(cx).terminal().read(cx);
        terminal.settings().colors
    });
    assert_eq!(colors, &terminal_themes::DRACULA);
    window.unlock();

    // The open settings follow as well.
    window.click_tab(0);
    open_settings(&mut window);
    assert_eq!(
        chosen(&mut window, "choose-theme").as_deref(),
        Some("Dracula")
    );
    window.change_elsewhere(|contents| {
        contents.terminal.theme = Theme::Nord;
        contents.terminal.font_size = FontSize::new(18).unwrap();
    });
    assert_eq!(chosen(&mut window, "choose-theme").as_deref(), Some("Nord"));
    assert_eq!(shown_size(&mut window), "18");
}

#[gpui_kit::test]
async fn keeps_the_name_of_a_font_that_is_not_installed(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let host = host("settings-font", port, Default::default());
    let mut window = Window::open_with(vec![host.clone()], cx).await;
    let missing = TerminalFont::Installed("Font of Another Device".to_owned());
    let font = missing.clone();
    window.change_elsewhere(|contents| contents.terminal.font = font);
    connect(&mut window, &host);
    assert_eq!(settings(&mut window, 1).font, cryterm_ui::TERMINAL_FONT);

    window.click_tab(0);
    open_settings(&mut window);
    let label = chosen(&mut window, "choose-font").unwrap();
    assert!(label.contains("Font of Another Device (not installed on this device)"));
    type_size(&mut window, "19");
    contents(&mut window, |contents| {
        assert!(contents.terminal.font == missing);
        assert_eq!(contents.terminal.font_size.get(), 19);
    });
    choose(&mut window, "choose-font", "jetbrains");
    contents(&mut window, |contents| {
        assert!(contents.terminal.font == TerminalFont::JetBrainsMono);
    });
}

#[gpui_kit::test]
async fn takes_only_sizes_that_a_font_can_have(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    let size = |window: &mut Window| contents(window, |contents| contents.terminal.font_size.get());
    // Otherwise a field does not notice when it loses the keyboard.
    window.activate();
    // As small as the window can be.
    window.resize(880., 540.);
    window.click_area("Settings");
    window.focus("choose-font");
    window.press("tab");
    let is_mac = cfg!(target_os = "macos");
    // What applies while it is typed, and when the keyboard is elsewhere.
    for (typed, at_first, at_last) in [("32", 32, 32), ("", 32, 32), ("2", 32, 8), ("99", 9, 9)] {
        window.press(if is_mac { "cmd-a" } else { "ctrl-a" });
        window.press("backspace");
        window.input(typed);
        window.advance_clock(Duration::ZERO);
        assert_eq!(size(&mut window), at_first, "{typed}");
        window.press("tab");
        window.draw();
        assert_eq!(size(&mut window), at_last, "{typed}");
        assert_eq!(shown_size(&mut window), at_last.to_string(), "{typed}");
        window.press("shift-tab");
    }
}

#[cfg(unix)]
#[gpui_kit::test]
async fn shows_the_old_value_again_if_it_cannot_be_saved(cx: &mut TestAppContext) {
    use std::{fs, os::unix::fs::PermissionsExt};
    let dir = data_dir_with_vault();
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    open_settings(&mut window);
    let set_mode = |mode| {
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(mode)).unwrap();
    };
    set_mode(0o500);
    choose(&mut window, "choose-theme", "dracula");
    type_size(&mut window, "30");
    set_mode(0o700);
    assert!(window.is_there("unsaved-notice"));
    assert_eq!(
        chosen(&mut window, "choose-theme").as_deref(),
        Some("CryTerm")
    );
    assert_eq!(shown_size(&mut window), "14");
}

#[gpui_kit::test]
async fn gives_a_host_values_of_its_own_and_takes_them_away(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let atlas = host("own-atlas", port, Default::default());
    let harbor = host("own-harbor", port, Default::default());
    let mut window = Window::open_with(vec![atlas.clone(), harbor.clone()], cx).await;
    window.change_elsewhere(|contents| contents.terminal.theme = Theme::Nord);
    connect(&mut window, &atlas);
    connect(&mut window, &harbor);
    window.resize(1200., 2000.);

    edit(&mut window, &atlas);
    let same = "Same as in settings";
    assert_eq!(window.label("own-terminal").as_deref(), Some(same));
    window.click("change-terminal");
    let title = "Terminal of “own-atlas”";
    assert_eq!(window.form_dialog().as_deref(), Some(title));
    let label = chosen(&mut window, "choose-theme").unwrap();
    assert_eq!(label, "Same as in settings (Nord)");
    // The same as the global one, but its own.
    window.click("choose-theme");
    window.input("nord");
    window.press("down");
    window.press("enter");
    let label = chosen(&mut window, "choose-theme").unwrap();
    assert_eq!(label, "Nord");
    choose(&mut window, "choose-theme", "dracula");
    window.click("own-font-size");
    type_size(&mut window, "16");
    window.click("Bar");
    window.click("Control-H (^H)");
    window.click("submit-form");
    assert_eq!(window.form_dialog(), None);
    let own = "Dracula, 16 px, cursor: Bar, Backspace: Control-H (^H)";
    assert_eq!(window.label("own-terminal").as_deref(), Some(own));
    // Not yet saved.
    assert_eq!(settings(&mut window, 1).colors, &terminal_themes::NORD);
    window.click("save-host");
    let expected = TerminalSettings {
        colors: &terminal_themes::DRACULA,
        font_size: px(16.),
        cursor: terminal::CursorStyle {
            shape: terminal::CursorShape::Bar,
            blinks: false,
        },
        backspace: terminal::Backspace::ControlH,
        ..Default::default()
    };
    assert_eq!(settings(&mut window, 1), expected);
    let global = TerminalSettings {
        colors: &terminal_themes::NORD,
        ..Default::default()
    };
    assert_eq!(settings(&mut window, 2), global);

    edit(&mut window, &atlas);
    window.click("change-terminal");
    choose(&mut window, "choose-theme", "same as");
    window.click("global-font-size");
    window.click("submit-form");
    window.click("save-host");
    assert_eq!(settings(&mut window, 1).colors, &terminal_themes::NORD);
    window.change_elsewhere(|contents| contents.terminal.theme = Theme::GruvboxLight);
    let settings = settings(&mut window, 1);
    assert_eq!(settings.colors, &terminal_themes::GRUVBOX_LIGHT);
    assert_eq!(settings.font_size, TerminalSettings::default().font_size);
    assert_eq!(settings.backspace, terminal::Backspace::ControlH);
}

#[gpui_kit::test]
async fn changes_a_host_only_when_the_form_is_saved(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let host = host("own-cancel", port, own_theme(Theme::Nord));
    let mut window = Window::open_with(vec![host.clone()], cx).await;
    window.resize(1200., 2000.);
    edit(&mut window, &host);
    window.click("change-terminal");
    choose(&mut window, "choose-theme", "dracula");
    window.click("cancel-form");
    assert_eq!(window.label("own-terminal").as_deref(), Some("Nord"));

    window.click("change-terminal");
    choose(&mut window, "choose-theme", "dracula");
    window.click("submit-form");
    assert_eq!(window.label("own-terminal").as_deref(), Some("Dracula"));
    window.press_quit();
    assert_eq!(window.dialogs().len(), 1, "the form is not saved");
    window.press("escape");
    window.click("cancel-host");
    assert!(stored(&mut window, "own-cancel") == own_theme(Theme::Nord));

    // Neither does a lock save anything.
    edit(&mut window, &host);
    window.click("change-terminal");
    choose(&mut window, "choose-theme", "dracula");
    window.vault(|vault, cx| vault.lock(cx));
    window.assert_only_the_lock_screen_is_there();
    window.unlock();
    assert_eq!(window.form_dialog(), None);
    assert!(stored(&mut window, "own-cancel") == own_theme(Theme::Nord));
}

/// Each value is a detail of its own, for other devices as well as for the History.
#[gpui_kit::test]
async fn keeps_what_another_device_changes_meanwhile(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let host = host("own-merge", port, own_theme(Theme::Nord));
    let mut window = Window::open_with(vec![host.clone()], cx).await;
    window.resize(1200., 2000.);
    edit(&mut window, &host);
    window.click("change-terminal");
    window.change_elsewhere(|contents| contents.hosts[0].terminal.font_size = FontSize::new(30));
    window.click("Control-H (^H)");
    window.click("submit-form");
    window.click("save-host");
    let expected = OwnTerminalSettings {
        font_size: FontSize::new(30),
        backspace: Some(Backspace::ControlH),
        ..own_theme(Theme::Nord)
    };
    assert!(stored(&mut window, "own-merge") == expected);

    edit(&mut window, &host);
    window.click("change-terminal");
    window.click("Underline");
    window.click("submit-form");
    window.click("save-host");
    let underline = CursorStyle {
        shape: CursorShape::Underline,
        blinks: false,
    };
    assert_eq!(stored(&mut window, "own-merge").cursor, Some(underline));
    let row = window.elements(Role::ListItem)[0].clone();
    let before = "Cursor: Same as in settings, Just now";
    assert_eq!(row.label(), Some(before));
    window.update(|window, cx| {
        let row = row.path().last().unwrap().clone();
        window.within(row).click("bring-back", cx);
    });
    window.advance_clock(Duration::ZERO);
    assert!(stored(&mut window, "own-merge") == expected);
}

#[gpui_kit::test]
async fn treats_a_host_that_changes_behind_the_dialog_like_the_form_does(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let host = host("own-behind", port, own_theme(Theme::Nord));
    let mut window = Window::open_with(vec![host.clone()], cx).await;
    window.resize(1200., 2000.);
    let choose_dracula = |window: &mut Window| {
        choose(window, "choose-theme", "dracula");
        window.click("submit-form");
        window.click("save-host");
        window.advance_clock(Duration::ZERO);
    };
    edit(&mut window, &host);
    window.click("change-terminal");
    window.change_elsewhere(|contents| contents.hosts[0].terminal.theme = Some(Theme::OneDark));
    choose_dracula(&mut window);
    contents(&mut window, |contents| {
        assert_eq!(contents.hosts[0].terminal, own_theme(Theme::Dracula));
        assert_eq!(contents.conflicts.len(), 1);
    });

    edit(&mut window, &host);
    window.click("change-terminal");
    window.change_elsewhere(|contents| {
        contents.hosts[0].deleted_at = Some(SystemTime::now());
        contents.hosts[0].terminal = OwnTerminalSettings::default();
    });
    window.click("Bar");
    choose_dracula(&mut window);
    contents(&mut window, |contents| {
        let [deleted, added] = &contents.hosts[..] else {
            panic!("the host is not added again");
        };
        assert!(deleted.deleted_at.is_some() && added.deleted_at.is_none());
        assert_eq!(added.terminal.theme, Some(Theme::Dracula));
        assert_eq!(added.terminal.cursor.unwrap().shape, CursorShape::Bar);
    });
}

/// All of it with the keyboard, in the smallest window.
#[gpui_kit::test]
async fn lets_the_keyboard_reach_the_whole_dialog(cx: &mut TestAppContext) {
    let (_listener, port) = silent_host();
    let host = host("own-keyboard", port, Default::default());
    let mut window = Window::open_with(vec![host.clone()], cx).await;
    window.resize(880., 540.);
    edit(&mut window, &host);
    window.focus("change-terminal");
    window.press("enter");
    window.focus("choose-theme");
    window.press("enter");
    window.input("dracula");
    window.press("enter");
    window.focus("submit-form");
    window.press("enter");
    assert_eq!(window.label("own-terminal").as_deref(), Some("Dracula"));
}
