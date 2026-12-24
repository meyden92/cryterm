//! What is kept beside the Vault for the next start of the app.

mod support;

use std::{fs, path::Path};

use cryterm_vault::{
    Backup, KdfCost, Layout, OpenTab, OpenTabs, OpenTarget, OpenTerminal, OpenTerminalId,
    RecoveryCode, Side, SplitAxis, Vault, VaultError, WorkspaceView, delete,
};
use support::{PASSWORD, contents, create, fill_with_sync, join_sync, password};

const TABS: &str = "vault.cryterm.tabs";
const HISTORY: &[u8] = b"$ cat .env\r\nHARBOR_TOKEN=invented\r\n\x1b[31mred\x1b[0m \xff";

/// A shell beside a Host that is not in the Vault, and a tab with a saved Host.
fn open_tabs(vault: &Vault) -> OpenTabs {
    let terminal = |target, goes_on| OpenTerminal {
        id: OpenTerminalId::random(),
        target,
        goes_on,
    };
    let filled = contents(vault);
    let shell = terminal(OpenTarget::LocalShell, true);
    let unsaved = OpenTarget::Unsaved(Box::new(filled.hosts[1].clone()));
    let saved = terminal(OpenTarget::Host(filled.hosts[0].id), true);
    let active = shell.id;
    let mut layout = Layout::Terminal(shell);
    let beside = Layout::Terminal(terminal(unsaved, false));
    layout.insert(|_| true, Side::Below, beside);
    assert!(matches!(
        layout,
        Layout::Split {
            axis: SplitAxis::Vertical,
            ..
        }
    ));
    OpenTabs {
        tabs: vec![
            OpenTab {
                layout,
                view: WorkspaceView::Focus,
                active,
                saved_as: Some(filled.workspaces[0].id),
            },
            OpenTab {
                active: saved.id,
                layout: Layout::Terminal(saved),
                view: WorkspaceView::Split,
                saved_as: None,
            },
        ],
        shown: Some(1),
    }
}

fn unlock(dir: &Path) -> Vault {
    Vault::unlock(dir, &password(PASSWORD)).unwrap()
}

/// The names of all files but the Vault itself and its lock.
fn files_beside(dir: &Path) -> Vec<String> {
    let entries = fs::read_dir(dir).unwrap();
    let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<_> = names
        .filter(|name| !["vault.cryterm", "vault.cryterm.lock"].contains(&name.as_str()))
        .collect();
    names.sort();
    names
}

/// The file with the history of this terminal, which has to be the only one so far.
fn write_history(vault: &Vault, dir: &Path) -> (OpenTerminalId, String) {
    let id = OpenTerminalId::random();
    vault.write_terminal_history(id, HISTORY).unwrap();
    let names = files_beside(dir);
    let name = names.into_iter().find(|name| name.contains("terminal-"));
    (id, name.unwrap())
}

#[test]
fn what_was_written_comes_back_after_opening_the_vault_again() {
    let dir = tempfile::tempdir().unwrap();
    let (vault, _) = create(dir.path());
    assert_eq!(vault.read_open_tabs(), Ok(None));
    let id = OpenTerminalId::random();
    assert_eq!(vault.read_terminal_history(id), Ok(None));

    let tabs = open_tabs(&vault);
    vault.write_open_tabs(&tabs).unwrap();
    vault.write_terminal_history(id, b"before").unwrap();
    vault.write_terminal_history(id, HISTORY).unwrap();
    let empty = OpenTerminalId::random();
    vault.write_terminal_history(empty, b"").unwrap();
    drop(vault);

    let vault = unlock(dir.path());
    assert_eq!(vault.read_open_tabs(), Ok(Some(tabs)));
    let history = |id| vault.read_terminal_history(id).unwrap().unwrap();
    assert_eq!(*history(id), HISTORY);
    assert!(history(empty).is_empty());
}

#[test]
fn nothing_in_the_files_is_readable() {
    let dir = tempfile::tempdir().unwrap();
    let (vault, _) = create(dir.path());
    vault.write_open_tabs(&open_tabs(&vault)).unwrap();
    write_history(&vault, dir.path());
    let names = files_beside(dir.path());
    assert_eq!(names.len(), 2);
    for name in names {
        let file = fs::read(dir.path().join(name)).unwrap();
        for text in ["HARBOR", "invented", "boathouse", "192.0.2.17", "ferryman"] {
            let mut parts = file.windows(text.len());
            assert!(!parts.any(|part| part == text.as_bytes()), "{text}");
        }
    }
}

#[test]
fn a_file_that_was_changed_counts_as_none() {
    let dir = tempfile::tempdir().unwrap();
    let (vault, _) = create(dir.path());
    vault.write_open_tabs(&open_tabs(&vault)).unwrap();
    let (id, history) = write_history(&vault, dir.path());
    let read = |name: &str| fs::read(dir.path().join(name)).unwrap();
    let write = |name: &str, bytes: &[u8]| fs::write(dir.path().join(name), bytes).unwrap();
    let whole = [(TABS, read(TABS)), (&history, read(&history))];
    let assert_none = |what: &str| {
        assert_eq!(vault.read_open_tabs(), Ok(None), "{what}");
        assert_eq!(vault.read_terminal_history(id), Ok(None), "{what}");
    };

    for part in 0..=8 {
        for (name, bytes) in &whole {
            let mut changed = bytes.clone();
            changed[(bytes.len() - 1) * part / 8] ^= 1;
            write(name, &changed);
        }
        assert_none("changed");
        for (name, bytes) in &whole {
            write(name, &bytes[..(bytes.len() - 1) * part / 8]);
        }
        assert_none("cut off");
    }
    write(TABS, &whole[1].1);
    write(&history, &whole[0].1);
    assert_none("swapped");

    // The history of one terminal in the place of another.
    write(&history, &whole[1].1);
    let (other, other_history) = (OpenTerminalId::random(), whole[1].1.clone());
    vault.write_terminal_history(other, b"other").unwrap();
    let names = files_beside(dir.path());
    let other_name = names.iter().find(|name| *name != TABS && **name != history);
    write(other_name.unwrap(), &other_history);
    assert_eq!(vault.read_terminal_history(other), Ok(None));
    assert_eq!(*vault.read_terminal_history(id).unwrap().unwrap(), HISTORY);

    drop(vault);
    unlock(dir.path());
}

#[test]
fn another_vault_opens_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (vault, _) = create(dir.path());
    vault.write_open_tabs(&open_tabs(&vault)).unwrap();
    let (id, history) = write_history(&vault, dir.path());

    let other_dir = tempfile::tempdir().unwrap();
    let (other, _) = create(other_dir.path());
    for name in [TABS, &history] {
        fs::copy(dir.path().join(name), other_dir.path().join(name)).unwrap();
    }
    assert_eq!(other.read_open_tabs(), Ok(None));
    assert_eq!(other.read_terminal_history(id), Ok(None));
}

#[test]
fn everything_gets_the_new_key_of_the_vault() {
    let dir = tempfile::tempdir().unwrap();
    let (mut vault, _) = create(dir.path());
    let tabs = open_tabs(&vault);
    vault.write_open_tabs(&tabs).unwrap();
    let (id, history) = write_history(&vault, dir.path());
    let text = vault.read_terminal_history(id).unwrap().unwrap();
    let former = [TABS, &history].map(|name| (name, fs::read(dir.path().join(name)).unwrap()));

    vault
        .change_password(&password("another password"))
        .unwrap();
    assert_eq!(vault.read_open_tabs(), Ok(Some(tabs)));
    assert_eq!(vault.read_terminal_history(id), Ok(Some(text)));

    // What somebody has copied before does not open in the place of what is there now.
    for (name, bytes) in former {
        fs::write(dir.path().join(name), bytes).unwrap();
    }
    assert_eq!(vault.read_open_tabs(), Ok(None));
    assert_eq!(vault.read_terminal_history(id), Ok(None));
}

/// Root may write everywhere, and Windows ignores that a folder is read-only.
#[cfg(unix)]
#[test]
fn what_was_there_stays_if_writing_fails() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (vault, _) = create(dir.path());
    let tabs = open_tabs(&vault);
    vault.write_open_tabs(&tabs).unwrap();
    let (id, _) = write_history(&vault, dir.path());

    let set_mode = |mode| fs::set_permissions(dir.path(), fs::Permissions::from_mode(mode));
    set_mode(0o500).unwrap();
    let nothing = OpenTabs {
        tabs: Vec::new(),
        shown: None,
    };
    let results = [
        vault.write_open_tabs(&nothing),
        vault.write_terminal_history(id, b"new"),
        vault.keep_terminal_histories(&[]),
    ];
    set_mode(0o700).unwrap();
    for result in results {
        assert!(matches!(result, Err(VaultError::NotWritten(_))));
    }
    assert_eq!(vault.read_open_tabs(), Ok(Some(tabs)));
    assert_eq!(*vault.read_terminal_history(id).unwrap().unwrap(), HISTORY);
}

#[test]
fn keeps_only_the_histories_that_are_asked_for() {
    let dir = tempfile::tempdir().unwrap();
    let (vault, _) = create(dir.path());
    let tabs = open_tabs(&vault);
    vault.write_open_tabs(&tabs).unwrap();
    let ids = [(); 3].map(|()| OpenTerminalId::random());
    for id in ids {
        vault.write_terminal_history(id, HISTORY).unwrap();
    }
    vault.keep_terminal_histories(&[ids[1]]).unwrap();
    let is_there = ids.map(|id| vault.read_terminal_history(id).unwrap().is_some());
    assert_eq!(is_there, [false, true, false]);
    vault.keep_terminal_histories(&[]).unwrap();
    assert_eq!(files_beside(dir.path()), [TABS]);
    assert_eq!(vault.read_open_tabs(), Ok(Some(tabs)));
}

#[test]
fn nothing_stays_of_a_vault_that_is_deleted_or_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let path = elsewhere.path().join("my.cryterm-backup");
    let backup_password = password("password of the backup");
    let write = |vault: &Vault| {
        vault.write_open_tabs(&open_tabs(vault)).unwrap();
        write_history(vault, dir.path());
    };
    let (mut vault, _) = create(dir.path());
    vault
        .write_backup(&path, &backup_password, KdfCost::MINIMUM)
        .unwrap();
    write(&vault);

    let backup = || Backup::open(&path, &backup_password).unwrap();
    vault.restore(backup()).unwrap();
    assert_eq!(files_beside(dir.path()).len(), 2, "the open Vault goes on");
    drop(vault);

    let (vault, _) =
        Vault::replace_with_backup(dir.path(), backup(), &password(PASSWORD), KdfCost::MINIMUM)
            .unwrap();
    assert_eq!(files_beside(dir.path()), ["vault.cryterm.1.old"]);
    write(&vault);
    drop(vault);
    delete(dir.path()).unwrap();
    assert!(files_beside(dir.path()).is_empty());
}

#[test]
fn neither_a_backup_nor_the_sync_takes_any_of_it() {
    const LENGTH: usize = 1024 * 1024;
    let dir = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let path = elsewhere.path().join("my.cryterm-backup");
    let (mut vault, _) = create(dir.path());
    fill_with_sync(&mut vault);
    vault
        .enable_sync(join_sync("harbor computer"), &RecoveryCode::random())
        .unwrap();
    let before = vault.contents().clone();
    vault.write_open_tabs(&open_tabs(&vault)).unwrap();
    vault
        .write_terminal_history(OpenTerminalId::random(), &[b'x'; LENGTH])
        .unwrap();

    assert_eq!(vault.contents(), &before);
    let backup_password = password("password of the backup");
    vault
        .write_backup(&path, &backup_password, KdfCost::MINIMUM)
        .unwrap();
    assert!(fs::metadata(&path).unwrap().len() < LENGTH as u64);
    assert!(vault.new_upload().unwrap().sealed.0.len() < LENGTH);
}
