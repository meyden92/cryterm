//! What the Vault keeps of the past, and bringing it back.

mod support;

use std::{
    thread::sleep,
    time::{Duration, SystemTime},
};

use cryterm_vault::{
    AutoLock, Backspace, CHANGES_PER_ENTRY, ChangeId, Contents, EntryId, EntryValue, HostLogin,
    HostValue, IdentityValue, KeyValue, Layout, Login, MissingReference, PortForwardValue,
    SavedTerminal, SecretText, SnippetValue, Theme, Vault, WorkspaceValue, WorkspaceView,
};
use support::{
    HOST_PASSWORD, IDENTITY_PASSWORD, OTHER_PASSWORD, PAST_PASSWORD, SYNCED_PASSWORD, contents,
    create, fill_with_sync, password, passwords_beside_the_entries,
};

fn filled(dir: &std::path::Path) -> Vault {
    let (mut vault, _) = create(dir);
    let filled = contents(&vault);
    vault.change(|contents| *contents = filled).unwrap();
    vault
}

/// What applied before each change of an entry, the newest first.
fn past(vault: &Vault, entry: EntryId) -> Vec<EntryValue> {
    let changes = vault.contents().history_of(entry);
    changes.map(|change| change.before.clone()).collect()
}

fn login(user: &str) -> Login {
    Login {
        user: user.to_owned(),
        key: None,
        password: None,
    }
}

/// What changes a detail, and the value before.
type Step = (fn(&mut Contents), EntryValue);

/// Makes one change after the other and brings back what was before each.
fn assert_kept_and_brought_back(vault: &mut Vault, steps: impl IntoIterator<Item = Step>) {
    let before = vault.contents().clone();
    let deleted_at = before.keys[0].deleted_at;
    for (step, (change, value)) in steps.into_iter().enumerate() {
        let history = vault.contents().history.clone();
        let start = SystemTime::now();
        vault.change(change).unwrap();
        let newest = vault.contents().history.last().unwrap().clone();
        assert!(newest.before == value, "step {step}");
        assert_eq!(newest.device, None);
        assert!((start..=SystemTime::now()).contains(&newest.at));

        vault
            .change(|contents| contents.bring_back(newest.id))
            .unwrap()
            .unwrap();
        // That is a change as well.
        assert_eq!(vault.contents().history.len(), history.len() + 2);
        let mut after = vault.contents().clone();
        after.history.clear();
        // Is now the time of being brought back.
        assert!(after.keys[0].deleted_at.is_some());
        after.keys[0].deleted_at = deleted_at;
        assert!(after == before, "step {step}");
    }
}

#[test]
fn every_detail_of_an_entry_is_kept_and_can_be_brought_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = filled(dir.path());
    let before = vault.contents().clone();
    let (first, second) = (&before.hosts[0], &before.hosts[1]);
    let (identity, key) = (&before.identities[0], &before.keys[0]);
    let host = |value| EntryValue::Host(first.id, value);
    let of_second = |value| EntryValue::Host(second.id, value);
    let of_identity = |value| EntryValue::Identity(identity.id, value);
    let of_key = |value| EntryValue::Key(key.id, value);
    let steps: [Step; 15] = [
        (
            |contents| contents.hosts[0].name = "tower".to_owned(),
            host(HostValue::Name(first.name.clone())),
        ),
        (
            |contents| contents.hosts[0].address = "tower.example".to_owned(),
            host(HostValue::Address(first.address.clone())),
        ),
        (
            |contents| contents.hosts[0].port = 2200,
            host(HostValue::Port(first.port)),
        ),
        (
            |contents| contents.hosts[0].login = HostLogin::Own(login("stoker")),
            host(HostValue::Login(first.login.clone())),
        ),
        (
            |contents| contents.hosts[0].forwarded_keys.clear(),
            host(HostValue::ForwardedKeys(first.forwarded_keys.clone())),
        ),
        (
            |contents| contents.hosts[0].group = None,
            host(HostValue::Group(first.group.clone())),
        ),
        (
            |contents| contents.hosts[0].tags.push("tag".to_owned()),
            host(HostValue::Tags(first.tags.clone())),
        ),
        (
            |contents| contents.hosts[0].notes.clear(),
            host(HostValue::Notes(first.notes.clone())),
        ),
        (
            |contents| contents.hosts[0].deleted_at = Some(SystemTime::UNIX_EPOCH),
            host(HostValue::DeletedAt(None)),
        ),
        (
            |contents| contents.hosts[1].login = HostLogin::Own(login("stoker")),
            of_second(HostValue::Login(second.login.clone())),
        ),
        (
            |contents| contents.hosts[1].jump_host = None,
            of_second(HostValue::JumpHost(second.jump_host)),
        ),
        (
            |contents| contents.identities[0].name = "crew".to_owned(),
            of_identity(IdentityValue::Name(identity.name.clone())),
        ),
        (
            |contents| contents.identities[0].login = login("stoker"),
            of_identity(IdentityValue::Login(identity.login.clone())),
        ),
        (
            |contents| contents.keys[0].name = "tower key".to_owned(),
            of_key(KeyValue::Name(key.name.clone())),
        ),
        (
            |contents| contents.keys[0].deleted_at = None,
            of_key(KeyValue::DeletedAt(key.deleted_at)),
        ),
    ];
    assert_kept_and_brought_back(&mut vault, steps);
}

/// The same for what came with version 3.
#[test]
fn every_new_detail_is_kept_and_can_be_brought_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = filled(dir.path());
    let before = vault.contents().clone();
    let (first, second) = (&before.hosts[0], &before.hosts[1]);
    let host = |value| EntryValue::Host(first.id, value);
    let of_second = |value| EntryValue::Host(second.id, value);
    let own = &first.terminal;
    let (workspace, snippet) = (&before.workspaces[0], &before.snippets[0]);
    let port_forward = &before.port_forwards[0];
    let of_workspace = |value| EntryValue::Workspace(workspace.id, value);
    let of_port_forward = |value| EntryValue::PortForward(port_forward.id, value);
    let of_snippet = |value| EntryValue::Snippet(snippet.id, value);
    let steps: [Step; 21] = [
        (
            |contents| contents.hosts[0].is_production = false,
            host(HostValue::IsProduction(true)),
        ),
        (
            |contents| contents.hosts[0].terminal.theme = None,
            host(HostValue::Theme(own.theme)),
        ),
        (
            |contents| contents.hosts[0].terminal.font = None,
            host(HostValue::Font(own.font.clone())),
        ),
        (
            |contents| contents.hosts[0].terminal.font_size = None,
            host(HostValue::FontSize(own.font_size)),
        ),
        (
            |contents| contents.hosts[0].terminal.cursor = None,
            host(HostValue::Cursor(own.cursor)),
        ),
        (
            |contents| contents.hosts[0].terminal.backspace = Some(Backspace::ControlH),
            host(HostValue::Backspace(own.backspace)),
        ),
        (
            |contents| contents.hosts[1].terminal.theme = Some(Theme::Nord),
            of_second(HostValue::Theme(None)),
        ),
        (
            |contents| contents.workspaces[0].name.clear(),
            of_workspace(WorkspaceValue::Name(workspace.name.clone())),
        ),
        (
            |contents| {
                contents.workspaces[0].layout = Layout::Terminal(SavedTerminal::LocalShell);
            },
            of_workspace(WorkspaceValue::Layout(workspace.layout.clone())),
        ),
        (
            |contents| contents.workspaces[0].view = WorkspaceView::Split,
            of_workspace(WorkspaceValue::View(workspace.view)),
        ),
        (
            |contents| contents.workspaces[0].deleted_at = Some(SystemTime::UNIX_EPOCH),
            of_workspace(WorkspaceValue::DeletedAt(None)),
        ),
        (
            |contents| contents.port_forwards[0].name.clear(),
            of_port_forward(PortForwardValue::Name(port_forward.name.clone())),
        ),
        (
            |contents| contents.port_forwards[0].host = contents.hosts[0].id,
            of_port_forward(PortForwardValue::Host(port_forward.host)),
        ),
        (
            |contents| {
                contents.port_forwards[0].rule = contents.port_forwards[1].rule.clone();
            },
            of_port_forward(PortForwardValue::Rule(port_forward.rule.clone())),
        ),
        (
            |contents| contents.port_forwards[0].reconnects = false,
            of_port_forward(PortForwardValue::Reconnects(true)),
        ),
        (
            |contents| contents.port_forwards[0].deleted_at = Some(SystemTime::UNIX_EPOCH),
            of_port_forward(PortForwardValue::DeletedAt(None)),
        ),
        (
            |contents| contents.snippets[0].name.clear(),
            of_snippet(SnippetValue::Name(snippet.name.clone())),
        ),
        (
            |contents| contents.snippets[0].command.clear(),
            of_snippet(SnippetValue::Command(snippet.command.clone())),
        ),
        (
            |contents| contents.snippets[0].group = None,
            of_snippet(SnippetValue::Group(snippet.group.clone())),
        ),
        (
            |contents| contents.snippets[0].defaults.clear(),
            of_snippet(SnippetValue::Defaults(snippet.defaults.clone())),
        ),
        (
            |contents| contents.snippets[0].deleted_at = Some(SystemTime::UNIX_EPOCH),
            of_snippet(SnippetValue::DeletedAt(None)),
        ),
    ];
    assert_kept_and_brought_back(&mut vault, steps);
}

#[test]
fn what_changes_together_has_the_same_time() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = filled(dir.path());
    let key = vault.contents().keys[0].id;
    let rename = |contents: &mut Contents| {
        contents.hosts[0].name.push('x');
        contents.hosts[0].port += 1;
        contents.keys[0].name.push('x');
    };
    let mut change = || {
        vault.change(rename).unwrap();
        // Some systems have a coarse clock.
        sleep(Duration::from_millis(50));
    };
    change();
    change();
    let times: Vec<_> = vault.contents().history.iter().map(|c| c.at).collect();
    assert_eq!(times.len(), 6);
    assert_eq!([times[0]; 3], times[..3]);
    assert_eq!([times[3]; 3], times[3..]);
    assert!(times[0] < times[3]);
    // The newest comes first.
    let names = ["harbor keyx", "harbor key"];
    let names = names.map(|name| EntryValue::Key(key, KeyValue::Name(name.to_owned())));
    assert!(past(&vault, EntryId::Key(key)) == names);
}

#[test]
fn only_changes_of_details_are_kept() {
    let dir = tempfile::tempdir().unwrap();
    let (mut vault, _) = create(dir.path());
    let new = contents(&vault);
    // The same password, sealed again.
    let sealed = vault.seal(&SecretText::new(HOST_PASSWORD.to_owned()));
    vault.change(|contents| *contents = new).unwrap();
    vault
        .change(|contents| {
            contents.hosts[0].last_used = Some(SystemTime::now());
            contents.keys[0].last_used = Some(SystemTime::now());
            contents.known_hosts.clear();
            contents.settings.auto_lock = AutoLock::Never;
            let HostLogin::Own(login) = &mut contents.hosts[1].login else {
                panic!("the second host has a login of its own");
            };
            login.password = Some(sealed);
        })
        .unwrap();
    vault
        .change_password(&password("another password"))
        .unwrap();
    assert!(vault.contents().history.is_empty());

    let other = vault.seal(&SecretText::new(PAST_PASSWORD.to_owned()));
    vault
        .change(|contents| contents.identities[0].login.password = Some(other))
        .unwrap();
    assert_eq!(passwords_beside_the_entries(&vault), [IDENTITY_PASSWORD]);
}

#[test]
fn keeps_the_last_20_changes_of_every_entry() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = filled(dir.path());
    let [host, other] = [0, 1].map(|index| vault.contents().hosts[index].id);
    vault
        .change(|contents| contents.hosts[1].notes = "changed".to_owned())
        .unwrap();
    for port in 1..=25 {
        vault
            .change(|contents| contents.hosts[0].port = port)
            .unwrap();
    }
    assert_eq!(CHANGES_PER_ENTRY, 20);
    let kept = (5..=24).rev();
    let kept: Vec<_> = kept
        .map(|port| EntryValue::Host(host, HostValue::Port(port)))
        .collect();
    assert!(past(&vault, EntryId::Host(host)) == kept);
    assert_eq!(past(&vault, EntryId::Host(other)).len(), 1);
}

/// The last change of such a value.
fn last_change(contents: &Contents, value: fn(&EntryValue) -> bool) -> ChangeId {
    let mut newest_first = contents.history.iter().rev();
    newest_first.find(|c| value(&c.before)).unwrap().id
}

#[test]
fn nothing_is_brought_back_that_refers_to_what_is_gone() {
    type Case = (
        fn(&mut Contents),
        fn(&mut Contents),
        fn(&EntryValue) -> bool,
        MissingReference,
    );
    let purge_key: fn(&mut Contents) = |contents| contents.purge_key(contents.keys[0].id);
    let cases: [Case; 4] = [
        (
            |contents| contents.hosts[0].login = HostLogin::Own(login("stoker")),
            |contents| contents.purge_identity(contents.identities[0].id),
            |value| {
                matches!(
                    value,
                    EntryValue::Host(_, HostValue::Login(HostLogin::Identity(_)))
                )
            },
            MissingReference::Identity,
        ),
        (
            |contents| contents.hosts[0].forwarded_keys.clear(),
            purge_key,
            |value| matches!(value, EntryValue::Host(_, HostValue::ForwardedKeys(_))),
            MissingReference::Key,
        ),
        (
            |contents| contents.identities[0].login = login("stoker"),
            purge_key,
            |value| matches!(value, EntryValue::Identity(_, IdentityValue::Login(_))),
            MissingReference::Key,
        ),
        (
            |contents| {
                contents.workspaces[0].layout = Layout::Terminal(SavedTerminal::LocalShell);
            },
            |contents| contents.purge_host(contents.hosts[0].id),
            |value| matches!(value, EntryValue::Workspace(_, WorkspaceValue::Layout(_))),
            MissingReference::Host,
        ),
    ];
    for (change, purge, value, missing) in cases {
        let dir = tempfile::tempdir().unwrap();
        let mut vault = filled(dir.path());
        vault.change(change).unwrap();
        // It is in the Trash, but still there.
        let id = last_change(vault.contents(), value);
        let result = vault.change(|contents| contents.bring_back(id));
        assert_eq!(result, Ok(Ok(())));

        vault.change(change).unwrap();
        vault.change(purge).unwrap();
        let before = vault.contents().clone();
        let result = vault.change(|contents| contents.bring_back(id));
        assert_eq!(result, Ok(Err(missing)));
        assert!(*vault.contents() == before);
    }
}

/// It says which Host is missing until the user chooses another one.
#[test]
fn the_host_of_a_port_forward_is_brought_back_even_if_it_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = filled(dir.path());
    let host = vault.contents().port_forwards[0].host;
    vault
        .change(|contents| contents.port_forwards[0].host = contents.hosts[0].id)
        .unwrap();
    let id = vault.contents().history[0].id;
    vault.change(|contents| contents.purge_host(host)).unwrap();
    let result = vault.change(|contents| contents.bring_back(id));
    assert_eq!(result, Ok(Ok(())));
    assert_eq!(vault.contents().port_forwards[0].host, host);
}

/// A Host behind it keeps naming it, or it would be connected to directly.
#[test]
fn a_jump_host_is_brought_back_even_if_it_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = filled(dir.path());
    let jump_host = vault.contents().hosts[0].id;
    vault
        .change(|contents| contents.hosts[1].jump_host = None)
        .unwrap();
    let id = vault.contents().history[0].id;
    vault
        .change(|contents| contents.purge_host(jump_host))
        .unwrap();
    let result = vault.change(|contents| contents.bring_back(id));
    assert_eq!(result, Ok(Ok(())));
    assert_eq!(vault.contents().hosts[0].jump_host, Some(jump_host));
}

#[test]
fn a_change_that_does_not_exist_brings_nothing_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = filled(dir.path());
    let before = vault.contents().clone();
    let result = vault.change(|contents| contents.bring_back(ChangeId::random()));
    assert_eq!(result, Ok(Ok(())));
    assert!(*vault.contents() == before);
}

/// With its old time, it could be gone the next time the Trash is emptied.
#[test]
fn what_goes_back_to_the_trash_stays_there_for_30_days() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = filled(dir.path());
    let host = vault.contents().hosts[1].id;
    vault
        .change(|contents| contents.hosts[1].deleted_at = Some(SystemTime::UNIX_EPOCH))
        .unwrap();
    vault
        .change(|contents| contents.restore_host(host))
        .unwrap();
    let start = SystemTime::now();
    vault
        .change(|contents| contents.bring_back(contents.history.last().unwrap().id))
        .unwrap()
        .unwrap();
    let deleted_at = vault.contents().hosts[1].deleted_at.unwrap();
    assert!((start..=SystemTime::now()).contains(&deleted_at));
}

#[test]
fn nothing_is_left_of_what_is_purged() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = filled(dir.path());
    fill_with_sync(&mut vault);
    vault.change(|contents| contents.sync = None).unwrap();
    vault
        .change(|contents| {
            for host in &mut contents.hosts {
                host.name.push('x');
            }
            contents.keys[0].name.push('x');
        })
        .unwrap();
    let contents = vault.contents().clone();
    let entries = [
        EntryId::Host(contents.hosts[0].id),
        EntryId::Host(contents.hosts[1].id),
        EntryId::Identity(contents.identities[0].id),
        EntryId::Key(contents.keys[0].id),
    ];
    let new_kinds = [
        EntryId::Workspace(contents.workspaces[0].id),
        EntryId::PortForward(contents.port_forwards[0].id),
        EntryId::Snippet(contents.snippets[0].id),
    ];
    let left = |vault: &Vault| {
        entries.map(|entry| {
            let contents = vault.contents();
            let other = contents.conflicts.iter().map(|conflict| &conflict.other);
            let in_conflict = other.filter(|other| other.entry() == entry).count();
            (contents.history_of(entry).count() > 0, in_conflict)
        })
    };
    assert_eq!(left(&vault), [(true, 0), (true, 0), (true, 1), (true, 0)]);
    assert_eq!(
        passwords_beside_the_entries(&vault),
        [PAST_PASSWORD, OTHER_PASSWORD]
    );

    let key = contents.keys[0].id;
    vault.change(|contents| contents.purge_key(key)).unwrap();
    assert_eq!(left(&vault), [(true, 0), (true, 0), (true, 1), (false, 0)]);
    let host = contents.hosts[1].id;
    vault.change(|contents| contents.purge_host(host)).unwrap();
    assert_eq!(left(&vault), [(true, 0), (false, 0), (true, 1), (false, 0)]);
    let identity = contents.identities[0].id;
    vault
        .change(|contents| contents.purge_identity(identity))
        .unwrap();
    assert_eq!(
        left(&vault),
        [(true, 0), (false, 0), (false, 0), (false, 0)]
    );
    assert!(passwords_beside_the_entries(&vault).is_empty());

    for entry in new_kinds {
        let is_left = |vault: &Vault| {
            let contents = vault.contents();
            (
                contents.history_of(entry).count() > 0,
                contents.conflicts_of(entry).count() > 0,
            )
        };
        assert_eq!(is_left(&vault), (true, true), "{entry:?}");
        vault
            .change(|contents| match entry {
                EntryId::Workspace(id) => contents.purge_workspace(id),
                EntryId::PortForward(id) => contents.purge_port_forward(id),
                EntryId::Snippet(id) => contents.purge_snippet(id),
                _ => {}
            })
            .unwrap();
        assert_eq!(is_left(&vault), (false, false), "{entry:?}");
    }
}

#[test]
fn a_new_password_opens_the_past_as_well() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = filled(dir.path());
    fill_with_sync(&mut vault);
    let passwords = passwords_beside_the_entries(&vault);
    let synced = [SYNCED_PASSWORD, OTHER_PASSWORD];
    assert_eq!(
        passwords,
        [&[PAST_PASSWORD, OTHER_PASSWORD][..], &synced, &synced].concat()
    );
    let new_password = password("another password");
    let code = vault.change_password(&new_password).unwrap();
    assert_eq!(passwords_beside_the_entries(&vault), passwords);
    drop(vault);
    let (vault, _) = Vault::reset_password(dir.path(), &code, &new_password).unwrap();
    assert_eq!(passwords_beside_the_entries(&vault), passwords);
}

#[test]
fn a_change_tells_what_it_led_to() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = filled(dir.path());
    let id = vault.contents().hosts[0].id;
    let steps: [fn(&mut Contents); 3] = [
        |contents| contents.hosts[0].name = "tower".to_owned(),
        |contents| contents.hosts[0].port = 2200,
        |contents| contents.hosts[0].name = "mast".to_owned(),
    ];
    for step in steps {
        vault.change(step).unwrap();
    }
    let changes = vault.contents().history.clone();
    let after = |vault: &Vault| {
        let after = changes.iter().map(|c| vault.contents().value_after(c));
        after.collect::<Vec<_>>()
    };
    let expected = [
        HostValue::Name("tower".to_owned()),
        HostValue::Port(2200),
        HostValue::Name("mast".to_owned()),
    ];
    let expected = expected.map(|value| Some(EntryValue::Host(id, value)));
    assert!(after(&vault) == expected);

    vault.change(|contents| contents.purge_host(id)).unwrap();
    assert!(after(&vault) == [None, None, None]);
}
