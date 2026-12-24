//! What comes back after the app has started again. `just test-e2e` runs the test that needs
//! the test host.

mod support;

use std::{fs, time::Duration};

use cryterm_app::{Need, SessionState};
use cryterm_vault::Password;
use gpui_kit::{Role, TestAppContext};
use support::{
    login_host::LoginHost,
    session::{
        PASSWORD as MASTER_PASSWORD, Window, confirm_recovery_code, data_dir_with_hosts,
        shell_program,
    },
    splits::{
        FOCUS_MODE, PASSWORD, SPLIT_BELOW, SPLIT_RIGHT, log_in, log_in_once, split_known, start,
    },
    test_host::TestHost,
    vault_host::VaultHost,
};

/// Longer than the pause between two times the terminals are saved.
const A_WHILE: Duration = Duration::from_secs(31);

fn open(window: &mut Window, target: &VaultHost) {
    window.sessions(|sessions, window, cx| sessions.open_another(target, window, cx));
    window.look_at_shown();
    window.wait_for_state(SessionState::Connected);
}

/// Opens the Vault with these Hosts, and a tab for each of them.
async fn with_tabs<'a, const N: usize>(
    hosts: &[(LoginHost, VaultHost); N],
    cx: &'a mut TestAppContext,
) -> Window<'a> {
    let targets = hosts.iter().map(|(_, target)| target.clone());
    let mut window = Window::open_with(targets.collect(), cx).await;
    log_in_once(&mut window, hosts);
    for (_, target) in hosts {
        open(&mut window, target);
    }
    window
}

/// The Host writes this to its terminals, which show it afterwards.
fn write(window: &mut Window, host: &LoginHost, text: &str) {
    host.write(text);
    window.wait_until("the output is there", |window| {
        histories(window).iter().any(|it| it.contains(text))
    });
}

/// What is written in the terminals, with the sequences for colors.
fn histories(window: &mut Window) -> Vec<String> {
    window.sessions(|sessions, _, cx| {
        let terminals: Vec<_> = sessions.terminals(cx).map(|it| it.terminal(cx)).collect();
        let histories = terminals.iter();
        let histories = histories.map(|it| it.update(cx, |terminal, _| terminal.history()));
        histories.map(|it| String::from_utf8(it).unwrap()).collect()
    })
}

fn states(window: &mut Window) -> Vec<SessionState> {
    window.sessions(|sessions, _, cx| {
        let sessions = sessions.terminals(cx).filter_map(|it| it.session());
        sessions.map(|session| session.read(cx).state()).collect()
    })
}

#[track_caller]
fn wait_for_all(window: &mut Window, count: usize, state: SessionState) {
    window.wait_until("all sessions get there", |window| {
        states(window) == vec![state; count]
    });
}

/// The files with what is written in the terminals.
fn files(window: &Window) -> Vec<std::path::PathBuf> {
    let files = fs::read_dir(window.data_dir()).unwrap();
    let files = files.map(|file| file.unwrap().path());
    let mut files: Vec<_> = files
        .filter(|path| path.to_str().unwrap().contains("vault.cryterm.terminal-"))
        .collect();
    files.sort();
    files
}

/// Nobody has seen the tabs yet, so none has had a size.
#[gpui_kit::test]
async fn puts_tabs_together_that_were_not_shown_yet(cx: &mut TestAppContext) {
    let hosts = start("restart-together", ["atlas", "harbor"]);
    let mut window = with_tabs(&hosts, cx).await;
    window.click_tab(0);
    let mut window = window.restart().await;
    window.unlock();
    window.drag_tab_to(1, 2, 0.5);
    assert_eq!(window.titles(), ["Vault", "harbor · atlas"]);
    wait_for_all(&mut window, 2, SessionState::Connected);
}

#[gpui_kit::test]
async fn brings_back_the_tabs_with_what_was_in_them(cx: &mut TestAppContext) {
    let hosts = start("restart-tabs", ["atlas", "harbor", "delta"]);
    let mut window = with_tabs(&hosts, cx).await;
    split_known(&mut window, SPLIT_RIGHT, "atlas");
    split_known(&mut window, SPLIT_BELOW, "harbor");
    window.click_pane("atlas 2");
    hosts[0].0.write("\x1b[31mred\x1b[0m");
    hosts[0].0.write(" and plain");
    window.wait_until("both terminals show it", |window| {
        let histories = histories(window).into_iter();
        histories.filter(|it| it.contains(" and plain")).count() == 2
    });
    let (titles, shown, panes) = (window.titles(), window.shown_tab(), window.panes());
    let histories_before = histories(&mut window);
    assert!(histories_before[0].contains("31"), "{histories_before:?}");

    let mut window = window.restart().await;
    window.assert_only_the_lock_screen_is_there();
    window.unlock();
    assert_eq!(window.titles(), titles);
    assert_eq!(window.shown_tab(), shown);
    assert_eq!(window.panes(), panes);
    assert_eq!(window.active_pane(), "atlas 2");
    assert_eq!(histories(&mut window), histories_before);
    wait_for_all(&mut window, 5, SessionState::Connected);
    assert_eq!(histories(&mut window), histories_before);
    assert_eq!(window.form_dialog(), None);
    window.input("typed");
    window.wait_until("the host has it", |_| hosts[0].0.typed() == "typed");

    // Only once: what the user closes after that is gone.
    window.press_keys(FOCUS_MODE);
    window.click_tab(1);
    window.close_tab(1);
    window.press_lock();
    window.unlock();
    assert_eq!(window.titles().len(), 3);
    window.click_tab(2);
    assert!(window.is_there("terminal-list"));

    // The view comes back as well, and so does that the Vault was shown.
    window.click_tab(0);
    let mut window = window.restart().await;
    window.unlock();
    assert_eq!(window.shown_tab(), "Vault");
    assert_eq!(window.titles().len(), 3);
    window.click_tab(2);
    assert!(window.is_there("terminal-list"));
}

#[gpui_kit::test]
async fn saves_everything_when_the_system_quits_the_app(cx: &mut TestAppContext) {
    let hosts = start("restart-quit", ["atlas"]);
    let dir = data_dir_with_hosts(vec![hosts[0].1.clone()]);
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    log_in_once(&mut window, &hosts);
    open(&mut window, &hosts[0].1);
    write(&mut window, &hosts[0].0, "the last line");
    window.quit();

    cx.update(|cx| cx.clear_key_bindings());
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    assert!(histories(&mut window)[0].starts_with("the last line"));
    window.wait_for_state(SessionState::Connected);
}

#[gpui_kit::test]
async fn leaves_an_ended_session_ended_and_starts_local_shells_anew(cx: &mut TestAppContext) {
    let hosts = start("restart-ended", ["atlas"]);
    let mut window = with_tabs(&hosts, cx).await;
    write(&mut window, &hosts[0].0, "from before");
    window.disconnect(1);
    window.wait_until("the session is over", |window| {
        matches!(window.state(), SessionState::Ended(_))
    });
    let set_shell = |window: &mut Window| {
        window.sessions(|sessions, _, _| sessions.set_local_shell(shell_program()));
    };
    set_shell(&mut window);
    window.sessions(|sessions, window, cx| sessions.open_shell(window, cx));
    let is_running = |window: &mut Window| {
        window.sessions(|sessions, _, cx| sessions.shells(cx)[0].read(cx).is_running())
    };
    window.wait_until("the shell runs", is_running);
    window.run_command(match cfg!(windows) {
        true => "set /A 40000+2",
        false => "echo $((40000 + 2))",
    });
    window.wait_until("the shell has answered", |window| {
        window.active_screen().contains("40002")
    });
    window.run_command("exit");
    window.wait_until("the shell is over", |window| !is_running(window));
    let connections = hosts[0].0.connections();

    let mut window = window.restart().await;
    set_shell(&mut window);
    window.unlock();
    window.wait_until("the shell runs", is_running);
    let histories = histories(&mut window);
    assert!(histories[0].starts_with("from before"));
    assert!(histories[1].contains("40002"), "{histories:?}");
    window.click_tab(1);
    window.look_at_shown();
    assert_eq!(window.state(), SessionState::NotBegun);
    let notice = window.label("session-notice");
    assert_eq!(notice.as_deref(), Some("This host is not connected."));
    assert_eq!(hosts[0].0.connections(), connections);
    window.click("reconnect");
    window.wait_for_state(SessionState::Connected);
    assert!(window.screen().starts_with("from before"));
}

#[gpui_kit::test]
async fn asks_nothing_by_itself(cx: &mut TestAppContext) {
    let host = LoginHost::with_code("restart-code", PASSWORD, "246810");
    let mut window = Window::open_with(vec![host.target("atlas")], cx).await;
    window.sessions(|sessions, window, cx| {
        sessions.set_local_shell(vec!["cat".into()]);
        sessions.open_another(&host.target("atlas"), window, cx);
    });
    window.look_at_shown();
    window.wait_for_state(SessionState::AwaitingHostKey);
    window.click("accept-host-key");
    window.wait_for_state(SessionState::AwaitingLogin);
    // Locking would end it, but quitting does not.
    let mut window = window.restart().await;
    window.unlock();
    window.wait_for_state(SessionState::NeedsUser(Need::Password));
    assert_eq!(window.form_dialog(), None);
    assert!(window.dialogs().is_empty());
    assert_eq!(window.terminal_focused(), Some(true));
}

#[gpui_kit::test]
async fn connects_at_most_four_at_once(cx: &mut TestAppContext) {
    let hosts = start("restart-many", ["atlas"]);
    let mut window = with_tabs(&hosts, cx).await;
    for _ in 1..12 {
        open(&mut window, &hosts[0].1);
    }
    let titles = window.titles();
    let mut window = window.restart().await;
    let (host, _) = &hosts[0];
    host.set_answers(false);
    let connections = host.connections();
    window.unlock();
    window.wait_until("four of them reach the host", |_| {
        host.unfinished_logins() == 4
    });
    window.watch(Duration::from_millis(300));
    assert_eq!(host.connections(), connections + 4);
    host.set_answers(true);
    wait_for_all(&mut window, 12, SessionState::Connected);
    assert_eq!(window.titles(), titles);
    assert_eq!(host.most_unfinished_logins(), 4);
}

#[gpui_kit::test]
async fn loses_little_in_a_crash(cx: &mut TestAppContext) {
    let hosts = start("restart-crash", ["atlas", "harbor"]);
    let mut window = with_tabs(&hosts, cx).await;
    write(&mut window, &hosts[0].0, "long ago");
    window.advance_clock(A_WHILE);
    write(&mut window, &hosts[0].0, " just now");
    window.close_tab(2);
    let mut window = window.crash_and_restart().await;
    window.unlock();
    assert_eq!(window.titles(), ["Vault", "atlas"]);
    assert_eq!(histories(&mut window), ["long ago"]);
}

#[gpui_kit::test]
async fn keeps_what_was_written_while_the_vault_was_locked(cx: &mut TestAppContext) {
    let hosts = start("restart-locked", ["atlas"]);
    let mut window = with_tabs(&hosts, cx).await;
    write(&mut window, &hosts[0].0, "before");
    window.press_lock();
    write(&mut window, &hosts[0].0, " meanwhile");
    // Nobody can save that without the key.
    window.advance_clock(A_WHILE);
    let mut window = window.crash_and_restart().await;
    window.unlock();
    assert_eq!(histories(&mut window), ["before"]);

    window.wait_for_state(SessionState::Connected);
    window.press_lock();
    write(&mut window, &hosts[0].0, "later");
    window.unlock();
    let mut window = window.restart().await;
    window.unlock();
    assert!(histories(&mut window)[0].contains("later"));
}

#[gpui_kit::test]
async fn misses_only_what_is_damaged(cx: &mut TestAppContext) {
    let hosts = start("restart-damaged", ["atlas", "harbor", "delta"]);
    let mut window = with_tabs(&hosts, cx).await;
    for (host, target) in &hosts {
        write(&mut window, host, &format!("from {}", target.name));
    }
    window.press_lock();
    let saved = files(&window);
    assert_eq!(saved.len(), 3);
    fs::copy(&saved[0], &saved[1]).unwrap();
    let mut window = window.crash_and_restart().await;
    window.unlock();
    assert_eq!(window.titles().len(), 4);
    let texts = histories(&mut window);
    assert_eq!(
        texts.iter().filter(|text| text.is_empty()).count(),
        1,
        "{texts:?}"
    );
    wait_for_all(&mut window, 3, SessionState::Connected);

    window.press_lock();
    fs::write(window.data_dir().join("vault.cryterm.tabs"), "damaged").unwrap();
    let mut window = window.crash_and_restart().await;
    window.unlock();
    assert_eq!(window.titles(), ["Vault"]);
    // Nobody can tell to which tab they belong.
    window.wait_until("nothing is left of them", |window| files(window).is_empty());
    open(&mut window, &hosts[0].1);
}

#[gpui_kit::test]
async fn opens_everything_after_the_master_password_has_changed(cx: &mut TestAppContext) {
    let hosts = start("restart-password", ["atlas"]);
    let mut window = with_tabs(&hosts, cx).await;
    write(&mut window, &hosts[0].0, "under the old key");
    window.advance_clock(A_WHILE);
    let password = || Password::new(MASTER_PASSWORD).unwrap();
    window.vault(|vault, cx| vault.change_password(password(), password(), cx).detach());
    window.settle();
    confirm_recovery_code(&mut window);
    let mut window = window.crash_and_restart().await;
    window.unlock();
    assert_eq!(histories(&mut window), ["under the old key"]);
    window.wait_for_state(SessionState::Connected);
}

/// The tabs only come back when the user has written the new Recovery Code down.
#[gpui_kit::test]
async fn keeps_everything_while_the_recovery_code_is_shown(cx: &mut TestAppContext) {
    let hosts = start("restart-code", ["atlas"]);
    let mut window = with_tabs(&hosts, cx).await;
    write(&mut window, &hosts[0].0, "from the last time");
    window.advance_clock(A_WHILE);
    let password = || Password::new(MASTER_PASSWORD).unwrap();
    window.vault(|vault, cx| vault.change_password(password(), password(), cx).detach());
    window.settle();
    let code = confirm_recovery_code(&mut window);

    let mut window = window.crash_and_restart().await;
    window.click("forgot-password");
    window.click("password-proof");
    for text in [&code, MASTER_PASSWORD, MASTER_PASSWORD] {
        window.input(text);
        window.press("tab");
    }
    window.click("set-new-password");
    window.advance_clock(A_WHILE);
    window.press_lock();
    window.unlock();
    window.advance_clock(A_WHILE);
    confirm_recovery_code(&mut window);
    assert_eq!(histories(&mut window), ["from the last time"]);
    // It is still in the file as well.
    let mut window = window.crash_and_restart().await;
    window.unlock();
    assert_eq!(histories(&mut window), ["from the last time"]);
}

#[gpui_kit::test]
async fn goes_on_when_nothing_can_be_saved(cx: &mut TestAppContext) {
    let log = support::log::Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let hosts = start("restart-full", ["atlas"]);
    let targets = hosts.iter().map(|(_, target)| target.clone());
    let mut window = Window::open_with(targets.collect(), cx).await;
    // No file can take the place of a folder.
    let in_the_way = window.data_dir().join("vault.cryterm.tabs");
    window.wait_until("they are saved", |_| in_the_way.is_file());
    fs::remove_file(&in_the_way).unwrap();
    fs::create_dir(&in_the_way).unwrap();
    log_in_once(&mut window, &hosts);
    open(&mut window, &hosts[0].1);
    for _ in 0..3 {
        window.advance_clock(A_WHILE);
    }
    assert_eq!(window.state(), SessionState::Connected);
    assert_eq!(log.text().matches("the open tabs are not saved").count(), 1);
    window.change_elsewhere(|contents| contents.hosts[0].notes = "still written".to_owned());
    let notes = window.vault(|vault, _| vault.contents().unwrap().hosts[0].notes.clone());
    assert_eq!(notes, "still written");

    fs::remove_dir(&in_the_way).unwrap();
    window.advance_clock(A_WHILE);
    window.wait_until("the history is saved", |window| files(window).len() == 1);
    // The same for the file of one terminal.
    let in_the_way = files(&window).remove(0);
    fs::remove_file(&in_the_way).unwrap();
    fs::create_dir(&in_the_way).unwrap();
    for number in 0..3 {
        write(&mut window, &hosts[0].0, &format!("line {number}"));
        window.advance_clock(A_WHILE);
    }
    assert_eq!(log.text().matches("the open tabs are not saved").count(), 2);
    fs::remove_dir(&in_the_way).unwrap();
    let mut window = window.crash_and_restart().await;
    window.unlock();
    assert_eq!(window.titles(), ["Vault", "atlas"]);
}

#[gpui_kit::test]
async fn leaves_nothing_of_a_closed_tab(cx: &mut TestAppContext) {
    let hosts = start("restart-closed", ["atlas", "harbor"]);
    let mut window = with_tabs(&hosts, cx).await;
    for (host, _) in &hosts {
        write(&mut window, host, "something");
    }
    window.advance_clock(A_WHILE);
    window.wait_until("both are saved", |window| files(window).len() == 2);
    window.close_tab(1);
    window.wait_until("one is left", |window| files(window).len() == 1);
    window.close_tab(1);
    window.wait_until("none is left", |window| files(window).is_empty());
}

#[gpui_kit::test]
async fn knows_the_hosts_that_are_deleted_or_were_never_saved(cx: &mut TestAppContext) {
    let hosts = start("restart-hosts", ["atlas", "harbor"]);
    let mut window = with_tabs(&hosts, cx).await;
    let elsewhere = LoginHost::new("restart-hosts-quick", PASSWORD);
    window.toggle_palette();
    window.quick_connect(elsewhere.port());
    log_in(&mut window);
    write(&mut window, &hosts[0].0, "from atlas");
    write(&mut window, &elsewhere, "from bob");
    let [atlas, harbor] = hosts.each_ref().map(|(_, target)| target.id);
    window.change_elsewhere(move |contents| {
        contents.hosts[0].deleted_at = Some(std::time::SystemTime::now());
        contents.purge_host(harbor);
        assert_eq!(contents.hosts[0].id, atlas);
    });

    let mut window = window.restart().await;
    window.unlock();
    assert_eq!(window.titles().len(), 3, "{:?}", window.titles());
    // Its password was never saved.
    window.wait_for_state(SessionState::NeedsUser(Need::Password));
    let texts = histories(&mut window);
    assert_eq!(texts, ["from atlas", "from bob"]);
    window.click("reconnect");
    window.wait_for_state(SessionState::AwaitingLogin);
    window.input(PASSWORD);
    window.press("enter");
    window.wait_for_state(SessionState::Connected);

    window.click_tab(1);
    let notice = window.label("session-notice");
    assert_eq!(notice.as_deref(), Some("This host is in the trash."));
    // One that is gone for good is like one that was never saved.
    window.change_elsewhere(move |contents| contents.purge_host(atlas));
    window.look_at_shown();
    window.click("reconnect");
    window.wait_for_state(SessionState::Connected);
}

#[gpui_kit::test]
#[ignore = "needs Docker"]
async fn shows_a_real_shell_below_the_old_one(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::connected(&host, cx).await;
    window.run_command("printf '\\033[1;32mgreen\\033[0m\\n'");
    window.wait_until("the output is there", |window| {
        window.screen().contains("\ngreen")
    });
    window.wait_for_prompt();
    let before = histories(&mut window).remove(0);
    let mut window = window.restart().await;
    window.unlock();
    window.wait_for_state(SessionState::Connected);
    window.wait_for_prompt();
    window.wait_until("there are two prompts", |window| {
        histories(window)[0].len() > before.len()
    });
    let after = histories(&mut window).remove(0);
    assert!(
        after.starts_with(before.trim_end()),
        "{after:?}\n{before:?}"
    );
    assert!(window.elements(Role::AlertDialog).is_empty());
    window.run_command("echo still $((40 + 2))");
    window.wait_until("the shell answers", |window| {
        window.screen().contains("still 42")
    });
}
