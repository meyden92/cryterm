//! Keeping the Vault open across restarts, with a credential store that belongs to
//! the test. It answers on a thread of its own, so the tests wait for it.

mod support;

use std::{
    path::Path,
    thread,
    time::{Duration, Instant},
};

use cryterm_app::VaultPhase;
use cryterm_vault::{
    AutoLock, Backup, KdfCost, Password, Vault, VaultId, VaultKey, VaultStatus, status,
};
use gpui_kit::{Role, TestAppContext, test::TestWindowExt};
use support::{
    key_store::{Access, TestKeyStore},
    session::{PASSWORD, Window, confirm_recovery_code, data_dir_with_vault},
};
use tempfile::TempDir;

type Act = fn(&mut Window);

const OPENS_AFTER_RESTART: &str = "The key of the vault may still be in the credential store of \
                                   the system. If you restart CryTerm, the vault may open without \
                                   the master password. To prevent that, delete the entry of \
                                   CryTerm there.";
const NOT_STORED: &str = "The credential store of the system has not taken the key of the vault. \
                          After a restart, CryTerm asks for the master password.";
const LEFT_BEHIND: &str = "An old key of the vault may still be in the credential store of the \
                           system. Delete the entry of CryTerm there.";

const ANSWER_LIMIT: Duration = Duration::from_secs(30);
const SECOND: Duration = Duration::from_secs(1);

fn password() -> Password {
    Password::new(PASSWORD).unwrap()
}

fn id_of(dir: &Path) -> VaultId {
    let Ok(VaultStatus::Present { id, .. }) = status(dir) else {
        panic!("there is no vault");
    };
    id
}

/// A Vault whose user has chosen to keep it open. Its key is in the store.
fn kept_open() -> (TempDir, TestKeyStore) {
    let (dir, store) = (data_dir_with_vault(), TestKeyStore::default());
    let mut vault = Vault::unlock(dir.path(), &password()).unwrap();
    vault
        .change(|contents| contents.settings.auto_lock = AutoLock::Never)
        .unwrap();
    store.put(vault.id(), vault.key());
    (dir, store)
}

/// Whether the store has the key that opens the Vault of the closed window.
fn has_right_key(store: &TestKeyStore, dir: &Path) -> bool {
    let key = store.key(id_of(dir));
    key.is_some_and(|key| Vault::unlock_with_key(dir, &key).is_ok())
}

/// Like [`Window::settle`], also for the store.
#[track_caller]
fn settle(window: &mut Window, store: &TestKeyStore) {
    window.wait_until("the store has answered", |_| store.has_answered_all());
    window.settle();
    assert!(store.has_answered_all());
}

#[track_caller]
fn wait_until_open(window: &mut Window) {
    window.wait_until("the vault is open", |window| !window.is_locked());
}

#[track_caller]
fn wait_until_empty(window: &mut Window, store: &TestKeyStore) {
    window.wait_until("the key is gone", |_| store.is_empty());
}

fn auto_lock(window: &mut Window) -> AutoLock {
    window.vault(|vault, _| vault.contents().unwrap().settings.auto_lock)
}

fn chosen(window: &mut Window) -> Vec<String> {
    let mut choices = window.elements(Role::RadioButton);
    choices.retain(|choice| choice.path().contains(&"auto-lock".into()));
    choices.retain(|choice| choice.checked() == Some(true));
    let labels = choices.iter().map(|choice| choice.label().unwrap());
    labels.map(str::to_owned).collect()
}

fn can_be_kept_open(window: &mut Window) -> bool {
    window.draw();
    window.update(|window, _| window.find("only-by-hand").disabled() != Some(true))
}

/// Shows the settings of the open Vault and chooses to keep it open.
#[track_caller]
fn choose_to_keep_open(window: &mut Window) {
    window.click_area("Settings");
    window.wait_until("the choice is offered", can_be_kept_open);
    window.click("only-by-hand");
    assert_eq!(window.dialogs(), ["Keep the vault open?"]);
    window.click("answer-yes");
}

#[gpui_kit::test]
async fn keeps_the_vault_open_across_restarts_until_the_user_locks_it(cx: &mut TestAppContext) {
    let (dir, store) = (data_dir_with_vault(), TestKeyStore::default());
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    window.connect_screen_reader();
    window.unlock();
    window.click_area("Settings");
    window.wait_until("the choice is offered", can_be_kept_open);
    window.click("only-by-hand");
    let consequences = "From then on, the vault is only as safe as your user account and the disk \
                        encryption of this device.";
    assert!(window.accessibility_tree().contains(consequences));
    window.press("escape");
    settle(&mut window, &store);
    assert!(store.is_empty());
    assert_eq!(chosen(&mut window), ["After inactivity"]);

    choose_to_keep_open(&mut window);
    window.wait_until("it is saved", |window| auto_lock(window) == AutoLock::Never);
    assert_eq!(chosen(&mut window), ["Only when I lock it"]);
    let entered_at = window.vault(|vault, _| {
        let settings = &vault.contents().unwrap().settings;
        settings.password_entered_at
    });
    window.close();
    assert!(has_right_key(&store, dir.path()));

    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    wait_until_open(&mut window);
    window.advance_clock(Duration::from_secs(2 * 60 * 60));
    window.auto_locker(|locker, cx| locker.handle_sleep(cx));
    assert!(!window.is_locked());
    window.vault(|vault, _| {
        let settings = &vault.contents().unwrap().settings;
        assert_eq!(settings.password_entered_at, entered_at);
    });

    window.press_lock();
    window.assert_only_the_lock_screen_is_there();
    wait_until_empty(&mut window, &store);
    window.close();
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    settle(&mut window, &store);
    assert!(window.is_locked());
    assert_eq!(window.problem(), None);

    // Unlocking it means keeping it open again.
    window.unlock();
    window.wait_until("the key is there again", |_| !store.is_empty());
    window.close();
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    wait_until_open(&mut window);
}

#[gpui_kit::test]
async fn falls_back_to_the_password_if_the_store_refuses(cx: &mut TestAppContext) {
    let (dir, store) = kept_open();
    store.refuse(&[Access::Load]);
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    settle(&mut window, &store);
    assert!(window.is_locked());
    assert_eq!(window.label("vault-progress"), None);
    assert_eq!(window.problem(), None);
    window.unlock();
}

#[gpui_kit::test]
async fn can_be_unlocked_while_the_store_does_not_answer(cx: &mut TestAppContext) {
    let (dir, store) = kept_open();
    store.hang(true);
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    let looking = "Looking for the key in the credential store of the system…";
    assert_eq!(window.label("vault-progress").as_deref(), Some(looking));
    window.unlock();
    // The answer comes too late to change anything.
    store.hang(false);
    settle(&mut window, &store);
    assert!(!window.is_locked());
    window.close();
    assert!(has_right_key(&store, dir.path()));
    store.hang(true);

    // After a while it gives up, and an answer after that opens nothing.
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    window.advance_clock(ANSWER_LIMIT - SECOND);
    assert_eq!(window.label("vault-progress").as_deref(), Some(looking));
    window.advance_clock(SECOND);
    assert_eq!(window.label("vault-progress"), None);
    store.hang(false);
    settle(&mut window, &store);
    assert!(window.is_locked());
    window.unlock();
}

/// What the user does while the store still looks for the key.
#[gpui_kit::test]
async fn ignores_a_late_key_and_leaves_none_in_the_store(cx: &mut TestAppContext) {
    let ways: [(&str, Act); 3] = [
        ("lock", |window| window.press_lock()),
        ("unlock and lock", |window| {
            window.unlock();
            window.press_lock();
        }),
        ("start over", |window| {
            window.vault(|vault, cx| vault.start_over(cx).detach());
            window.advance_clock(Duration::ZERO);
        }),
    ];
    for (name, act) in ways {
        let (dir, store) = kept_open();
        store.hang(true);
        let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
        act(&mut window);
        store.hang(false);
        wait_until_empty(&mut window, &store);
        settle(&mut window, &store);
        assert!(store.is_empty(), "{name}: {:?}", store.calls());
        window.vault(|vault, _| match vault.phase() {
            VaultPhase::Missing => assert_eq!(name, "start over"),
            VaultPhase::Locked(None) => assert_ne!(name, "start over"),
            _ => panic!("{name}: not closed"),
        });
        window.close();
    }
}

/// The key has just come, and the Vault is being opened with it.
#[gpui_kit::test]
async fn stays_locked_if_the_user_locks_while_the_key_opens_it(cx: &mut TestAppContext) {
    let (dir, store) = kept_open();
    store.hang(true);
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    store.hang(false);
    // Lets the window do one thing at a time.
    while !window.vault(|vault, _| matches!(vault.phase(), VaultPhase::Busy)) {
        std::thread::sleep(Duration::from_millis(1));
        window.tick();
        assert!(window.vault(|vault, _| vault.contents().is_none()));
    }
    window.vault(|vault, cx| vault.lock(cx));
    wait_until_empty(&mut window, &store);
    settle(&mut window, &store);
    assert!(window.is_locked());
    assert!(store.is_empty());
    // The file is not in use any more.
    window.unlock();
}

#[gpui_kit::test]
async fn locks_even_if_the_key_cannot_be_deleted(cx: &mut TestAppContext) {
    let (dir, store) = kept_open();
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    wait_until_open(&mut window);
    store.refuse(&[Access::Delete]);
    window.press_lock();
    assert!(window.is_locked());
    window.wait_until("it warns", |window| window.is_there("key-notice"));
    assert_eq!(
        window.label("key-notice").as_deref(),
        Some(OPENS_AFTER_RESTART)
    );
    window.close();

    // The warning is right.
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    wait_until_open(&mut window);
    // One that hangs keeps nothing waiting either.
    store.refuse(&[]);
    store.hang(true);
    window.press_lock();
    assert!(window.is_locked());
    assert!(!window.is_there("key-notice"));
    // A wrong password meanwhile changes nothing about the warning.
    window.input("not the password");
    window.press("enter");
    window.advance_clock(Duration::from_secs(5));
    assert_eq!(
        window.label("key-notice").as_deref(),
        Some(OPENS_AFTER_RESTART)
    );
    store.hang(false);
    wait_until_empty(&mut window, &store);
    window.wait_until("the warning is gone", |window| {
        !window.is_there("key-notice")
    });
}

#[gpui_kit::test]
async fn deletes_the_key_before_it_quits(cx: &mut TestAppContext) {
    let (dir, store) = kept_open();
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    wait_until_open(&mut window);
    store.hang(true);
    window.press_lock();
    window.press_quit();
    assert!(window.is_open());
    store.hang(false);
    window.wait_until("the window closes", |window| !window.is_open());
    assert!(store.is_empty());

    // If it cannot, the user gets to see the warning before.
    let (dir, store) = kept_open();
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    wait_until_open(&mut window);
    store.hang(true);
    window.press_lock();
    window.advance_clock(SECOND);
    window.press_quit();
    window.advance_clock(Duration::from_secs(4));
    assert!(window.is_open());
    assert!(window.is_there("key-notice"));
    window.press_quit();
    assert!(!window.is_open());
}

/// Like quitting from the Dock, which waits for no window.
#[gpui_kit::test]
async fn waits_for_the_deletion_when_the_system_ends_the_app(cx: &mut TestAppContext) {
    let (dir, store) = kept_open();
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    wait_until_open(&mut window);
    store.hang(true);
    window.press_lock();
    let slow = store.clone();
    let answers = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        slow.hang(false);
    });
    window.quit();
    assert!(store.is_empty());
    answers.join().unwrap();
}

#[gpui_kit::test]
async fn replaces_the_key_with_the_master_password(cx: &mut TestAppContext) {
    let (dir, store) = kept_open();
    let old_key = store.key(id_of(dir.path())).unwrap();
    let is_replaced = |key: &VaultKey| {
        let stored = store.key(id_of(dir.path()));
        stored.is_some_and(|stored| stored.as_bytes() != key.as_bytes())
    };
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    wait_until_open(&mut window);
    window.vault(|vault, cx| drop(vault.change_password(password(), password(), cx)));
    window.wait_until("the key is replaced", |_| is_replaced(&old_key));
    window.close();
    assert!(has_right_key(&store, dir.path()));

    // The reset happens on the lock screen, while an old key is still there.
    let mut vault = Vault::unlock(dir.path(), &password()).unwrap();
    let code = vault.change_password(&password()).unwrap();
    drop(vault);
    let old_key = store.key(id_of(dir.path())).unwrap();
    store.refuse(&[Access::Load]);
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    settle(&mut window, &store);
    window.vault(|vault, cx| drop(vault.reset_password(code, password(), cx)));
    window.wait_until("the key is replaced", |_| is_replaced(&old_key));
    window.close();
    assert!(has_right_key(&store, dir.path()));
}

/// The Vault locks before the new password is set. Its key must not follow.
#[gpui_kit::test]
async fn stores_no_new_key_once_it_is_locked(cx: &mut TestAppContext) {
    let (dir, store) = kept_open();
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    wait_until_open(&mut window);
    window.vault(|vault, cx| {
        drop(vault.change_password(password(), password(), cx));
        vault.lock(cx);
    });
    wait_until_empty(&mut window, &store);
    settle(&mut window, &store);
    assert!(window.is_locked());
    assert!(store.is_empty());
}

#[gpui_kit::test]
async fn deletes_the_key_with_another_choice(cx: &mut TestAppContext) {
    let (dir, store) = kept_open();
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    wait_until_open(&mut window);
    window.click_area("Settings");
    window.wait_until("the choice is offered", can_be_kept_open);
    window.click("when-quitting");
    wait_until_empty(&mut window, &store);
    assert_eq!(auto_lock(&mut window), AutoLock::WhenQuitting);

    // If that fails, the key opens nothing after a restart all the same.
    choose_to_keep_open(&mut window);
    window.wait_until("it is saved", |window| auto_lock(window) == AutoLock::Never);
    store.refuse(&[Access::Delete]);
    window.click("after-inactivity");
    window.wait_until("it warns", |window| window.is_there("key-notice"));
    assert_eq!(window.label("key-notice").as_deref(), Some(LEFT_BEHIND));
    window.close();
    assert!(!store.is_empty());
    store.refuse(&[]);
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    wait_until_empty(&mut window, &store);
    settle(&mut window, &store);
    assert!(window.is_locked());
    assert_eq!(window.problem(), None);
    window.unlock();
}

/// Another CryTerm has set a new password, for example.
#[gpui_kit::test]
async fn deletes_a_key_that_does_not_fit(cx: &mut TestAppContext) {
    let (dir, store) = kept_open();
    store.put(id_of(dir.path()), &VaultKey::from_bytes(&[7; 32]));
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    wait_until_empty(&mut window, &store);
    settle(&mut window, &store);
    assert!(window.is_locked());
    assert_eq!(window.problem(), None);
    window.unlock();
}

/// On the lock screen, while the store refuses to hand out the key.
#[gpui_kit::test]
async fn deletes_the_key_with_its_vault(cx: &mut TestAppContext) {
    let backups = tempfile::tempdir().unwrap();
    let path = backups.path().join("backup");
    for restores in [false, true] {
        let (dir, store) = kept_open();
        let vault = Vault::unlock(dir.path(), &password()).unwrap();
        vault
            .write_backup(&path, &password(), KdfCost::MINIMUM)
            .unwrap();
        drop(vault);
        store.refuse(&[Access::Load]);
        let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
        settle(&mut window, &store);
        assert!(!store.is_empty());
        if restores {
            let backup = Backup::open(&path, &password()).unwrap();
            window.vault(|vault, cx| drop(vault.create_from_backup(backup, password(), cx)));
        } else {
            window.click("start-over");
            window.input("delete");
            window.press("enter");
        }
        wait_until_empty(&mut window, &store);
        settle(&mut window, &store);
        assert!(store.is_empty());
        window.close();
        std::fs::remove_file(&path).unwrap();
    }
}

#[gpui_kit::test]
async fn keeps_the_old_choice_if_the_store_does_not_take_the_key(cx: &mut TestAppContext) {
    let (dir, store) = (data_dir_with_vault(), TestKeyStore::default());
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    window.unlock();
    store.refuse(&[Access::Store]);
    choose_to_keep_open(&mut window);
    window.wait_until("it tells", |window| window.is_there("key-notice"));
    assert_eq!(window.label("key-notice").as_deref(), Some(NOT_STORED));
    assert_eq!(chosen(&mut window), ["After inactivity"]);
    window.click("dismiss-key-notice");
    assert!(!window.is_there("key-notice"));

    store.refuse(&[]);
    settle(&mut window, &store);
    store.hang(true);
    choose_to_keep_open(&mut window);
    assert_eq!(chosen(&mut window), ["Only when I lock it"]);
    assert!(window.is_there("vault-progress"));
    window.advance_clock(ANSWER_LIMIT);
    assert_eq!(window.label("key-notice").as_deref(), Some(NOT_STORED));
    assert_eq!(chosen(&mut window), ["After inactivity"]);
    // The late answer does not count, and the key does not stay.
    store.hang(false);
    settle(&mut window, &store);
    assert!(store.calls().ends_with(&[Access::Store, Access::Delete]));
    assert!(store.is_empty());
    assert_eq!(auto_lock(&mut window), AutoLock::AfterMinutes(10));
}

/// The user changes their mind before the store has taken the key.
#[gpui_kit::test]
async fn leaves_no_key_behind_when_it_is_not_wanted_any_more(cx: &mut TestAppContext) {
    let acts: [(&str, Act); 2] = [
        ("another choice", |window| window.click("when-quitting")),
        ("lock", |window| window.press_lock()),
    ];
    for (name, act) in acts {
        let (dir, store) = (data_dir_with_vault(), TestKeyStore::default());
        let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
        window.unlock();
        settle(&mut window, &store);
        store.hang(true);
        choose_to_keep_open(&mut window);
        window.wait_until("the store is asked", |_| {
            store.calls().ends_with(&[Access::Store])
        });
        act(&mut window);
        store.hang(false);
        wait_until_empty(&mut window, &store);
        settle(&mut window, &store);
        assert!(store.is_empty(), "{name}");
        if window.is_locked() {
            assert_eq!(name, "lock");
            window.unlock();
        } else {
            assert_eq!(auto_lock(&mut window), AutoLock::WhenQuitting);
        }
        assert_ne!(auto_lock(&mut window), AutoLock::Never, "{name}");
        window.close();
    }
}

/// The answer of the store and the new choice wait for their turn together. The
/// order is random, so one round alone would prove little.
#[gpui_kit::test]
async fn keeps_the_last_choice_even_if_the_store_answers_just_then(cx: &mut TestAppContext) {
    let (dir, store) = (data_dir_with_vault(), TestKeyStore::default());
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    window.unlock();
    for round in 0..10 {
        store.hang(true);
        choose_to_keep_open(&mut window);
        window.wait_until("the store is asked", |_| {
            store.calls().ends_with(&[Access::Store])
        });
        store.hang(false);
        while !store.has_answered_all() {
            thread::yield_now();
        }
        window.click_and_go_on("when-quitting");
        window.wait_until("the last choice counts", |window| {
            auto_lock(window) == AutoLock::WhenQuitting && store.is_empty()
        });
        settle(&mut window, &store);
        assert_eq!(auto_lock(&mut window), AutoLock::WhenQuitting, "{round}");
        assert!(store.is_empty(), "{round}");
    }
}

#[gpui_kit::test]
async fn explains_why_it_cannot_stay_open_without_a_store(cx: &mut TestAppContext) {
    let hint = "CryTerm cannot stay unlocked after a restart here: that needs a credential store \
                of the system for the key, and there is none it can use.";
    let dir = data_dir_with_vault();
    let store = TestKeyStore::missing();
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    window.unlock();
    window.click_area("Settings");
    window.wait_until("it is known", |window| {
        window.label("key-store-hint").as_deref() == Some(hint)
    });
    assert!(!can_be_kept_open(&mut window));
    window.click("only-by-hand");
    assert!(window.dialogs().is_empty());
    assert_eq!(chosen(&mut window), ["After inactivity"]);
}

/// The key opens the file, but another CryTerm has it open.
#[gpui_kit::test]
async fn tells_that_another_cryterm_keeps_the_vault_open(cx: &mut TestAppContext) {
    let (dir, store) = kept_open();
    let _other = Vault::unlock(dir.path(), &password()).unwrap();
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    window.wait_until("it tells", |window| window.problem().is_some());
    let problem = "The vault is already open in another CryTerm. Quit that one first.";
    assert_eq!(window.problem().as_deref(), Some(problem));
    settle(&mut window, &store);
    assert!(!store.is_empty());
}

/// CryTerm may end at any moment. The ID of the Vault is gone with its file.
#[gpui_kit::test]
async fn deletes_the_key_before_the_vault_goes(cx: &mut TestAppContext) {
    let backups = tempfile::tempdir().unwrap();
    let path = backups.path().join("backup");
    for restores in [false, true] {
        let (dir, store) = kept_open();
        let id = id_of(dir.path());
        let vault = Vault::unlock(dir.path(), &password()).unwrap();
        vault
            .write_backup(&path, &password(), KdfCost::MINIMUM)
            .unwrap();
        drop(vault);
        store.refuse(&[Access::Load]);
        let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
        settle(&mut window, &store);
        let backup = Backup::open(&path, &password()).unwrap();
        window.vault(|vault, cx| {
            drop(match restores {
                true => vault.create_from_backup(backup, password(), cx),
                false => vault.start_over(cx),
            });
        });
        // The store goes on by itself, unlike the window and the Vault.
        let started = Instant::now();
        while !store.is_empty() {
            assert!(started.elapsed() < ANSWER_LIMIT, "{restores}");
            thread::yield_now();
        }
        assert!(id_of(dir.path()) == id, "{restores}");
        window.close();
        std::fs::remove_file(&path).unwrap();
    }
}

/// The store refuses to delete a key, and to take one after that.
#[gpui_kit::test]
async fn does_not_forget_an_old_key_when_the_store_refuses_another(cx: &mut TestAppContext) {
    let both = format!("{NOT_STORED} {LEFT_BEHIND}");
    let acts: [(&str, Act); 2] = [
        ("another choice", |window| {
            window.click_area("Settings");
            window.click("when-quitting");
            window.wait_until("it warns", |window| window.is_there("key-notice"));
            window.click("dismiss-key-notice");
            choose_to_keep_open(window);
        }),
        ("change of password", |window| {
            window.vault(|vault, cx| drop(vault.change_password(password(), password(), cx)));
        }),
    ];
    for (name, act) in acts {
        let (dir, store) = kept_open();
        let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
        wait_until_open(&mut window);
        store.refuse(&[Access::Store, Access::Delete]);
        act(&mut window);
        window.wait_until(name, |window| {
            window.label("key-notice").as_ref() == Some(&both)
        });
        // Locking tries it again.
        store.refuse(&[]);
        window.press_lock();
        wait_until_empty(&mut window, &store);
        window.close();
    }
}

#[gpui_kit::test]
async fn quits_only_once_the_choice_to_keep_it_open_is_saved(cx: &mut TestAppContext) {
    for refuses in [false, true] {
        let (dir, store) = (data_dir_with_vault(), TestKeyStore::default());
        let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
        window.unlock();
        settle(&mut window, &store);
        store.hang(true);
        choose_to_keep_open(&mut window);
        window.press_quit();
        assert!(window.is_open());
        if refuses {
            store.refuse(&[Access::Store]);
            store.hang(false);
            window.wait_until("it tells", |window| window.is_there("key-notice"));
            assert!(window.is_open());
            assert_eq!(window.label("key-notice").as_deref(), Some(NOT_STORED));
            window.close();
        } else {
            store.hang(false);
            window.wait_until("the window closes", |window| !window.is_open());
            cx.run_until_parked();
            let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
            wait_until_open(&mut window);
            window.close();
        }
    }
}

#[gpui_kit::test]
async fn never_quits_without_the_warning_about_the_key(cx: &mut TestAppContext) {
    // Locking again does not start the wait anew.
    let (dir, store) = kept_open();
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    wait_until_open(&mut window);
    store.hang(true);
    window.press_lock();
    window.advance_clock(SECOND);
    window.press_quit();
    window.advance_clock(SECOND);
    window.press_lock();
    window.advance_clock(Duration::from_secs(3));
    assert!(window.is_there("key-notice"));
    window.advance_clock(Duration::from_secs(10));
    assert!(window.is_open());
    store.hang(false);
    settle(&mut window, &store);
    let deletions = |store: &TestKeyStore| {
        let calls = store.calls().into_iter();
        calls.filter(|call| *call == Access::Delete).count()
    };
    assert_eq!(deletions(&store), 1);
    window.close();

    // Quitting has already waited for something else.
    let (dir, store) = (data_dir_with_vault(), TestKeyStore::default());
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    window.unlock();
    settle(&mut window, &store);
    store.hang(true);
    choose_to_keep_open(&mut window);
    window.press_quit();
    window.advance_clock(3 * SECOND);
    window.press_lock();
    window.advance_clock(2 * SECOND);
    assert!(window.is_open());
    assert_eq!(
        window.label("key-notice").as_deref(),
        Some(OPENS_AFTER_RESTART)
    );
    // Who has read it can quit.
    window.press_quit();
    assert!(!window.is_open());
    store.hang(false);
}

#[gpui_kit::test]
async fn an_older_choice_does_not_cancel_the_one_to_keep_it_open(cx: &mut TestAppContext) {
    let (dir, store) = (data_dir_with_vault(), TestKeyStore::default());
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    window.unlock();
    window.click_area("Settings");
    window.wait_until("the choice is offered", can_be_kept_open);
    window.click_and_go_on("when-quitting");
    window.click_and_go_on("only-by-hand");
    window.click_and_go_on("answer-yes");
    window.wait_until("it is saved", |window| auto_lock(window) == AutoLock::Never);
    assert_eq!(chosen(&mut window), ["Only when I lock it"]);
    window.close();
    assert!(has_right_key(&store, dir.path()));
}

#[gpui_kit::test]
async fn locks_also_while_the_password_opens_it(cx: &mut TestAppContext) {
    let (dir, store) = kept_open();
    store.refuse(&[Access::Load]);
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    settle(&mut window, &store);
    window.vault(|vault, cx| {
        drop(vault.unlock(password(), cx));
        vault.lock(cx);
    });
    wait_until_empty(&mut window, &store);
    settle(&mut window, &store);
    assert!(window.is_locked());
    assert!(store.is_empty());
    // That was only for once.
    window.unlock();
    settle(&mut window, &store);
    assert!(!window.is_locked());
}

/// The key comes while the user is about to do something else on the lock screen.
#[gpui_kit::test]
async fn takes_the_lock_screen_away_with_its_forms(cx: &mut TestAppContext) {
    let (dir, store) = kept_open();
    let backups = tempfile::tempdir().unwrap();
    let path = backups.path().join("backup");
    let vault = Vault::unlock(dir.path(), &password()).unwrap();
    vault
        .write_backup(&path, &password(), KdfCost::MINIMUM)
        .unwrap();
    drop(vault);
    store.hang(true);
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    window.click("restore-backup");
    window.click("choose-backup");
    window.choose_file(Some(path));
    window.input(PASSWORD);
    window.press("enter");
    assert_eq!(window.dialogs(), ["Replace the vault on this device?"]);
    store.hang(false);
    wait_until_open(&mut window);
    assert_eq!(window.dialogs(), [""; 0]);
    window.close();

    // A form that is sent in the moment in which the key opens the Vault.
    let mut vault = Vault::unlock(dir.path(), &password()).unwrap();
    let code = vault.change_password(&password()).unwrap();
    store.put(vault.id(), vault.key());
    drop(vault);
    let key = store.key(id_of(dir.path())).unwrap();
    store.hang(true);
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    window.click("forgot-password");
    window.input(&code.groups().concat());
    for _ in 0..2 {
        window.press("enter");
        window.input("another invented password");
    }
    store.hang(false);
    while !window.vault(|vault, _| matches!(vault.phase(), VaultPhase::Busy)) {
        thread::sleep(Duration::from_millis(1));
        window.tick();
    }
    window.update(|window, cx| window.press("enter", cx));
    wait_until_open(&mut window);
    window.close();
    assert!(Vault::unlock_with_key(dir.path(), &key).is_ok());
}

/// There was never a key, but that turns out only after a while.
#[gpui_kit::test]
async fn takes_the_warning_back_if_there_is_no_store(cx: &mut TestAppContext) {
    let (dir, store) = (data_dir_with_vault(), TestKeyStore::missing());
    store.hang(true);
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    window.unlock();
    window.advance_clock(Duration::from_secs(5));
    assert_eq!(window.label("key-notice").as_deref(), Some(LEFT_BEHIND));
    store.hang(false);
    window.wait_until("it is taken back", |window| !window.is_there("key-notice"));
}

/// The store has the key of an earlier start, but is not there this time.
#[gpui_kit::test]
async fn warns_about_a_key_in_a_store_that_is_missing_now(cx: &mut TestAppContext) {
    let (dir, store) = kept_open();
    store.set_missing(true);
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    settle(&mut window, &store);
    window.unlock();
    window.wait_until("it tells", |window| window.is_there("key-notice"));
    assert_eq!(window.label("key-notice").as_deref(), Some(NOT_STORED));
    window.click("dismiss-key-notice");
    window.press_lock();
    window.wait_until("it warns", |window| window.is_there("key-notice"));
    assert_eq!(
        window.label("key-notice").as_deref(),
        Some(OPENS_AFTER_RESTART)
    );
    window.close();

    // The warning is right.
    store.set_missing(false);
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    wait_until_open(&mut window);
}

/// The store deletes the key only after the Vault has been opened and locked.
#[gpui_kit::test]
async fn stores_the_key_again_after_a_lock_while_it_opened_the_vault(cx: &mut TestAppContext) {
    let (dir, store) = kept_open();
    store.hang(true);
    let mut window = Window::start_with_key_store(dir.path(), &store, cx).await;
    store.hang(false);
    while !window.vault(|vault, _| matches!(vault.phase(), VaultPhase::Busy)) {
        thread::sleep(Duration::from_millis(1));
        window.tick();
    }
    store.hang(true);
    window.vault(|vault, cx| vault.lock(cx));
    window.advance_clock(Duration::ZERO);
    assert!(window.is_locked());
    store.hang(false);
    wait_until_empty(&mut window, &store);
    settle(&mut window, &store);
    window.unlock();
    window.wait_until("the key is there again", |_| !store.is_empty());
}

/// The form on the lock screen has already been sent.
#[gpui_kit::test]
async fn shows_the_lock_screen_again_after_a_lock_while_a_form_opened_the_vault(
    cx: &mut TestAppContext,
) {
    const NEW_PASSWORD: &str = "another invented password";
    let backups = tempfile::tempdir().unwrap();
    let path = backups.path().join("backup");
    for restores in [false, true] {
        let dir = data_dir_with_vault();
        let mut vault = Vault::unlock(dir.path(), &password()).unwrap();
        let code = vault.change_password(&password()).unwrap();
        vault
            .write_backup(&path, &password(), KdfCost::MINIMUM)
            .unwrap();
        drop(vault);
        let mut window = Window::start(dir.path(), cx).await;
        if restores {
            window.click("restore-backup");
            window.click("choose-backup");
            window.choose_file(Some(path.clone()));
            window.input(PASSWORD);
            window.press("enter");
            window.click("answer-yes");
        } else {
            window.click("forgot-password");
            window.input(&code.groups().concat());
            window.press("enter");
        }
        window.input(NEW_PASSWORD);
        window.press("enter");
        window.input(NEW_PASSWORD);
        window.update(|window, cx| window.press("enter", cx));
        window.vault(|vault, cx| {
            assert!(matches!(vault.phase(), VaultPhase::Busy));
            vault.lock(cx);
        });
        window.advance_clock(Duration::ZERO);

        assert!(window.is_locked());
        assert_eq!(window.form_title(), "CryTerm is locked");
        assert_eq!(
            window.label("vault-form-hint").as_deref(),
            Some(
                "The new master password is set. Unlock the vault with it to see the new recovery code."
            )
        );
        window.input(NEW_PASSWORD);
        window.press("enter");
        confirm_recovery_code(&mut window);
        assert!(!window.is_locked());
        window.press_lock();
        assert_eq!(window.label("vault-form-hint"), None);
        window.close();
        std::fs::remove_file(&path).unwrap();
    }
}
