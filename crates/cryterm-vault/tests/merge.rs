//! Bringing two states of a Vault together, and resolving what they disagree on.

mod support;

use std::{fs, time::SystemTime};

use cryterm_sync_protocol::{Blob, DeviceId};
use cryterm_vault::{
    Backspace, CHANGES_PER_ENTRY, Change, ChangeId, Conflict, ConflictId, Contents, CursorShape,
    CursorStyle, Device, DevicePrivateKey, EntryId, EntryValue, FontSize, ForwardRule, Host,
    HostId, HostLogin, HostValue, IdentityId, IdentityValue, KeyId, KeyValue, KnownHost, Layout,
    Login, Merged, MissingReference, OwnTerminalSettings, PortForwardValue, RecoveryRecord,
    Removal, RemovalKind, Resolution, SavedTerminal, SealedSecret, SecretText, Shared, Side,
    Snippet, SnippetId, SnippetValue, SplitAxis, TerminalFont, TerminalSettings, Theme, Vault,
    VaultError, VaultKey, WorkspaceValue, WorkspaceView,
};
use support::{create, endpoint, nested_layout, split, time};
use tempfile::TempDir;

const THIS_DEVICE: DeviceId = DeviceId([1; 16]);
const OTHER_DEVICE: DeviceId = DeviceId([2; 16]);

/// Two Hosts, an Identity and a key that refer to each other, none in the Trash.
fn setup() -> (TempDir, Vault, Contents) {
    let dir = tempfile::tempdir().unwrap();
    let (vault, _) = create(dir.path());
    let mut contents = support::contents(&vault);
    contents.hosts[1].deleted_at = None;
    contents.identities[0].deleted_at = None;
    contents.keys[0].deleted_at = None;
    (dir, vault, contents)
}

fn changed(base: &Contents, change: impl FnOnce(&mut Contents)) -> Contents {
    let mut contents = base.clone();
    change(&mut contents);
    contents
}

fn merge_shared(vault: &Vault, base: Option<&Shared>, own: &Shared, server: &Shared) -> Merged {
    let merged = Shared::merge(base, own, server, vault.key(), THIS_DEVICE).unwrap();
    assert_eq!(merged.differs_from_server, merged.shared != *server);
    merged
}

/// Merges, and checks what holds for every merge: without changes on this
/// device, everything is as on the Sync Server, and doing it again changes
/// nothing.
fn merge(vault: &Vault, base: &Contents, own: &Contents, server: &Contents) -> Contents {
    let (base, own, server) = (base.shared(), own.shared(), server.shared());
    let merged = merge_shared(vault, Some(&base), &own, &server).shared;
    let again = merge_shared(vault, Some(&server), &merged, &server).shared;
    assert!(again == merged, "merging again changes something");
    let unchanged = merge_shared(vault, Some(&base), &base, &server).shared;
    assert!(unchanged == server, "the state of the server is changed");
    let mut contents = changed(&Contents::clone(vault.contents()), |_| ());
    contents.set_shared(merged);
    contents
}

fn seal(vault: &Vault, text: &str) -> SealedSecret {
    vault.seal(&SecretText::new(text.to_owned()))
}

fn login(user: &str) -> Login {
    Login {
        user: user.to_owned(),
        key: None,
        password: None,
    }
}

fn others(contents: &Contents) -> Vec<EntryValue> {
    let conflicts = contents.conflicts.iter();
    conflicts.map(|conflict| conflict.other.clone()).collect()
}

fn a_host(address: &str, user: &str) -> Host {
    Host {
        id: HostId::random(),
        name: address.to_owned(),
        address: address.to_owned(),
        port: 22,
        login: HostLogin::Own(login(user)),
        forwarded_keys: Vec::new(),
        group: None,
        tags: Vec::new(),
        notes: String::new(),
        jump_host: None,
        is_production: false,
        terminal: OwnTerminalSettings::default(),
        last_used: None,
        deleted_at: None,
    }
}

#[test]
fn different_details_of_one_host_come_together() {
    let (_dir, vault, base) = setup();
    let own = changed(&base, |contents| contents.hosts[0].name = "own".to_owned());
    let server = changed(&base, |contents| {
        contents.hosts[0].notes = "server".to_owned();
        contents.keys[0].name = "server".to_owned();
    });
    let merged = merge(&vault, &base, &own, &server);
    assert_eq!(merged.hosts[0].name, "own");
    assert_eq!(merged.hosts[0].notes, "server");
    assert_eq!(merged.keys[0].name, "server");
    assert!(merged.conflicts.is_empty() && merged.history.is_empty());
}

/// Tags and forwarded keys are sets, and a deletion depends on more.
#[test]
fn every_other_detail_keeps_the_value_of_the_server_and_the_own_as_a_conflict() {
    let (_dir, vault, base) = setup();
    let host = base.hosts[0].id;
    let (identity, key) = (base.identities[0].id, base.keys[0].id);
    let in_host = |value| EntryValue::Host(host, value);
    type Case<'a> = (
        fn(&mut Contents, &str),
        Box<dyn Fn(&str) -> EntryValue + 'a>,
    );
    let (workspace, port_forward) = (base.workspaces[0].id, base.port_forwards[0].id);
    let snippet = base.snippets[0].id;
    let layout = |text: &str| nested_layout(base.hosts[usize::from(text == "own")].id, host);
    let font = |text: &str| TerminalFont::Installed(text.to_owned());
    let size = |text: &str| FontSize::new(text.len() as u8 + FontSize::MIN);
    let shape = |text: &str| CursorStyle {
        shape: match text {
            "own" => CursorShape::Block,
            _ => CursorShape::Bar,
        },
        blinks: true,
    };
    let cases: [Case; 21] = [
        (
            |contents, text| contents.hosts[0].name = text.to_owned(),
            Box::new(|text| in_host(HostValue::Name(text.to_owned()))),
        ),
        (
            |contents, text| contents.hosts[0].address = text.to_owned(),
            Box::new(|text| in_host(HostValue::Address(text.to_owned()))),
        ),
        (
            |contents, text| contents.hosts[0].port = text.len() as u16,
            Box::new(|text| in_host(HostValue::Port(text.len() as u16))),
        ),
        (
            |contents, text| contents.hosts[0].login = HostLogin::Own(login(text)),
            Box::new(|text| in_host(HostValue::Login(HostLogin::Own(login(text))))),
        ),
        (
            |contents, text| contents.hosts[0].group = Some(text.to_owned()),
            Box::new(|text| in_host(HostValue::Group(Some(text.to_owned())))),
        ),
        (
            |contents, text| contents.hosts[0].notes = text.to_owned(),
            Box::new(|text| in_host(HostValue::Notes(text.to_owned()))),
        ),
        (
            |contents, text| {
                let id = contents.hosts[usize::from(text == "own")].id;
                contents.hosts[0].jump_host = Some(id);
            },
            Box::new(|text| {
                let id = base.hosts[usize::from(text == "own")].id;
                in_host(HostValue::JumpHost(Some(id)))
            }),
        ),
        (
            |contents, text| contents.identities[0].name = text.to_owned(),
            Box::new(|text| EntryValue::Identity(identity, IdentityValue::Name(text.to_owned()))),
        ),
        (
            |contents, text| contents.identities[0].login = login(text),
            Box::new(|text| EntryValue::Identity(identity, IdentityValue::Login(login(text)))),
        ),
        (
            |contents, text| contents.keys[0].name = text.to_owned(),
            Box::new(|text| EntryValue::Key(key, KeyValue::Name(text.to_owned()))),
        ),
        (
            |contents, text| {
                contents.hosts[0].terminal.font = Some(TerminalFont::Installed(text.to_owned()));
            },
            Box::new(|text| in_host(HostValue::Font(Some(font(text))))),
        ),
        (
            |contents, text| {
                contents.hosts[0].terminal.font_size =
                    FontSize::new(text.len() as u8 + FontSize::MIN);
            },
            Box::new(|text| in_host(HostValue::FontSize(size(text)))),
        ),
        (
            |contents, text| {
                let shape = match text {
                    "own" => CursorShape::Block,
                    _ => CursorShape::Bar,
                };
                contents.hosts[0].terminal.cursor = Some(CursorStyle {
                    shape,
                    blinks: true,
                });
            },
            Box::new(|text| in_host(HostValue::Cursor(Some(shape(text))))),
        ),
        (
            |contents, text| {
                contents.hosts[0].terminal.theme = (text == "own").then_some(Theme::Dracula);
            },
            Box::new(|text| {
                let theme = (text == "own").then_some(Theme::Dracula);
                in_host(HostValue::Theme(theme))
            }),
        ),
        (
            |contents, text| contents.workspaces[0].name = text.to_owned(),
            Box::new(|text| {
                EntryValue::Workspace(workspace, WorkspaceValue::Name(text.to_owned()))
            }),
        ),
        (
            |contents, text| {
                let first = contents.hosts[usize::from(text == "own")].id;
                contents.workspaces[0].layout = nested_layout(first, contents.hosts[0].id);
            },
            Box::new(|text| EntryValue::Workspace(workspace, WorkspaceValue::Layout(layout(text)))),
        ),
        (
            |contents, text| contents.port_forwards[0].name = text.to_owned(),
            Box::new(|text| {
                EntryValue::PortForward(port_forward, PortForwardValue::Name(text.to_owned()))
            }),
        ),
        (
            |contents, text| {
                contents.port_forwards[0].rule = ForwardRule::Dynamic {
                    bind: endpoint(text, 1080),
                };
            },
            Box::new(|text| {
                let bind = endpoint(text, 1080);
                let rule = PortForwardValue::Rule(ForwardRule::Dynamic { bind });
                EntryValue::PortForward(port_forward, rule)
            }),
        ),
        (
            |contents, text| contents.snippets[0].command = text.to_owned(),
            Box::new(|text| EntryValue::Snippet(snippet, SnippetValue::Command(text.to_owned()))),
        ),
        (
            |contents, text| contents.snippets[0].group = Some(text.to_owned()),
            Box::new(|text| {
                EntryValue::Snippet(snippet, SnippetValue::Group(Some(text.to_owned())))
            }),
        ),
        (
            |contents, text| {
                contents.snippets[0].defaults = [(text.to_owned(), String::new())].into();
            },
            Box::new(|text| {
                let defaults = [(text.to_owned(), String::new())].into();
                EntryValue::Snippet(snippet, SnippetValue::Defaults(defaults))
            }),
        ),
    ];
    for (index, (change, value)) in cases.into_iter().enumerate() {
        let own = changed(&base, |contents| change(contents, "own"));
        let server = changed(&base, |contents| change(contents, "server"));
        let merged = merge(&vault, &base, &own, &base);
        assert!(merged.shared() == own.shared(), "case {index}: only here");
        let merged = merge(&vault, &base, &own, &own);
        assert!(merged.shared() == own.shared(), "case {index}: the same");

        let mut merged = merge(&vault, &base, &own, &server);
        assert!(others(&merged) == [value("own")], "case {index}: both");
        assert_eq!(merged.conflicts[0].device, Some(THIS_DEVICE));
        assert_eq!(merged.conflicts_of(value("own").entry()).count(), 1);
        merged.conflicts.clear();
        assert!(merged.shared() == server.shared(), "case {index}: both");
    }
}

#[test]
fn the_same_password_sealed_on_two_devices_is_no_conflict() {
    let (_dir, vault, base) = setup();
    let with = |password| {
        let password = Some(seal(&vault, password));
        changed(&base, |contents| {
            contents.identities[0].login.password = password;
        })
    };
    let (own, server) = (with("same"), with("same"));
    assert!(own != server);
    let merged = merge_shared(
        &vault,
        Some(&base.shared()),
        &own.shared(),
        &server.shared(),
    );
    assert!(merged.shared == server.shared());
    assert!(!merged.differs_from_server, "nobody has to send anything");

    let merged = merge(&vault, &base, &own, &with("other"));
    assert_eq!(merged.conflicts.len(), 1);
}

#[test]
fn what_another_key_has_sealed_is_damaged() {
    let (_dir, vault, base) = setup();
    let (_other_dir, other, _) = setup();
    let foreign = seal(&other, "foreign");
    let wrong = changed(&base, |contents| contents.keys[0].private_key = foreign);
    let [base, wrong] = [base, wrong].map(|contents| contents.shared());
    for own in [&base, &wrong] {
        let error = Shared::merge(Some(&base), own, &wrong, vault.key(), THIS_DEVICE);
        assert_eq!(error.err(), Some(VaultError::Damaged));
    }
}

#[test]
fn sets_take_and_lose_what_either_side_adds_and_removes() {
    let (_dir, vault, mut base) = setup();
    let texts = |texts: &[&str]| {
        texts
            .iter()
            .map(|text| (*text).to_owned())
            .collect::<Vec<_>>()
    };
    let mut more = base.keys[0].clone();
    more.id = KeyId::random();
    base.keys.push(more);
    let [first, second] = [0, 1].map(|index| base.keys[index].id);
    base.hosts[0].tags = texts(&["a", "b", "c"]);
    base.hosts[0].forwarded_keys = vec![first];
    base.known_hosts[0].keys = texts(&["a", "b"]);
    let known = |address: &str, jump_host, keys: &[&str]| KnownHost {
        address: address.to_owned(),
        port: 22,
        jump_host,
        keys: texts(keys),
    };
    base.known_hosts.push(known("gone.example", None, &["a"]));

    let jump_host = Some(base.hosts[0].id);
    let own = changed(&base, |contents| {
        contents.hosts[0].tags = texts(&["own", "c", "a", "both"]);
        contents.hosts[0].forwarded_keys = vec![first, second];
        contents.known_hosts[0].keys = texts(&["b", "own"]);
        contents.known_hosts.remove(1);
        contents
            .known_hosts
            .push(known("NEW.example", None, &["own", "both"]));
        contents
            .known_hosts
            .push(known("new.example", jump_host, &["own"]));
    });
    let server = changed(&base, |contents| {
        contents.hosts[0].tags = texts(&["both", "b", "c", "server"]);
        contents.hosts[0].forwarded_keys.clear();
        contents.known_hosts[0].keys = texts(&["server", "a", "b"]);
        contents
            .known_hosts
            .push(known("new.example", None, &["both", "server"]));
    });
    let merged = merge(&vault, &base, &own, &server);
    assert_eq!(merged.hosts[0].tags, ["both", "c", "server", "own"]);
    assert_eq!(merged.hosts[0].forwarded_keys, [second]);
    let mut first = base.known_hosts[0].clone();
    first.keys = texts(&["server", "b", "own"]);
    let expected = [
        first,
        known("new.example", None, &["both", "server", "own"]),
        known("new.example", jump_host, &["own"]),
    ];
    assert!(merged.known_hosts == expected);
    assert!(merged.conflicts.is_empty());
}

#[test]
fn new_entries_of_both_sides_stay() {
    let (_dir, vault, base) = setup();
    let [own_new, server_new] = ["own", "server"].map(|name| a_host(name, "bosun"));
    let own = changed(&base, |contents| contents.hosts.insert(0, own_new.clone()));
    let server = changed(&base, |contents| contents.hosts.push(server_new.clone()));
    let merged = merge(&vault, &base, &own, &server);
    let ids: Vec<_> = merged.hosts.iter().map(|host| host.id).collect();
    let [first, second] = [0, 1].map(|index| base.hosts[index].id);
    assert_eq!(ids, [first, second, server_new.id, own_new.id]);
}

/// What a device does with the first Host.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Nothing,
    Rename,
    /// The second Host is reached through it from now on.
    Use,
    Trash(u64),
    Restore,
    Purge,
}

#[test]
fn a_deletion_only_counts_if_the_other_side_leaves_the_entry_alone() {
    use Step::*;
    let (_dir, vault, mut in_use) = setup();
    in_use.hosts[1].jump_host = None;
    let in_trash = changed(&in_use, |contents| {
        contents.hosts[0].deleted_at = Some(time(100));
    });
    let host = in_use.hosts[0].id;
    let after = |base: &Contents, step| {
        changed(base, |contents| match step {
            Nothing => {}
            Rename => contents.hosts[0].name = "renamed".to_owned(),
            Use => contents.hosts[1].jump_host = Some(host),
            Trash(seconds) => contents.hosts[0].deleted_at = Some(time(seconds)),
            Restore => contents.restore_host(host),
            Purge => contents.purge_host(host),
        })
    };
    // What is left of the Host: nothing, or since when it is in the Trash.
    // Then whether there is a Conflict.
    type Left = (Option<Option<u64>>, bool);
    let gone: Left = (None, false);
    let trash = |seconds| -> Left { (Some(Some(seconds)), false) };
    let stays: Left = (Some(None), false);
    let conflict: Left = (Some(None), true);
    for (base, one, other, expected) in [
        (&in_use, Trash(1), Nothing, trash(1)),
        (&in_use, Trash(1), Rename, conflict),
        (&in_use, Trash(1), Use, conflict),
        (&in_use, Purge, Nothing, gone),
        (&in_use, Purge, Rename, conflict),
        (&in_use, Purge, Use, conflict),
        (&in_use, Purge, Trash(1), gone),
        (&in_use, Purge, Purge, gone),
        (&in_trash, Purge, Nothing, gone),
        (&in_trash, Purge, Restore, conflict),
        (&in_trash, Purge, Trash(1), gone),
        // Whoever brings back such a reference wants to have it in the Trash.
        (&in_trash, Purge, Use, trash(100)),
        (&in_trash, Restore, Nothing, stays),
        (&in_trash, Restore, Restore, stays),
        (&in_trash, Restore, Trash(1), conflict),
    ] {
        for (own, server) in [(one, other), (other, one)] {
            let case = format!("{own:?} here, {server:?} there");
            let merged = merge(&vault, base, &after(base, own), &after(base, server));
            let left = merged.hosts.iter().find(|left| left.id == host);
            let left = left.map(|left| left.deleted_at);
            let seconds = |at: SystemTime| at.duration_since(time(0)).unwrap().as_secs();
            assert_eq!(left.map(|at| at.map(seconds)), expected.0, "{case}");
            match others(&merged).as_slice() {
                [] => assert!(!expected.1, "{case}"),
                [EntryValue::Host(id, HostValue::DeletedAt(Some(_)))] => {
                    assert!(expected.1 && *id == host, "{case}");
                    let deleted_here = matches!(own, Trash(_) | Purge);
                    let device = merged.conflicts[0].device;
                    assert_eq!(device == Some(THIS_DEVICE), deleted_here, "{case}");
                }
                _ => panic!("another conflict: {case}"),
            }
            if [one, other].contains(&Rename) {
                assert!(
                    merged.hosts.iter().any(|host| host.name == "renamed"),
                    "{case}"
                );
            }
        }
    }
    let [own, server] = [1, 2].map(|seconds| after(&in_use, Trash(seconds)));
    let merged = merge(&vault, &in_use, &own, &server);
    assert_eq!(merged.hosts[0].deleted_at, Some(time(2)));
    assert!(merged.conflicts.is_empty());
}

#[test]
fn a_deletion_on_the_server_names_its_device() {
    let (_dir, vault, base) = setup();
    let own = changed(&base, |contents| contents.keys[0].name.push('x'));
    let server = changed(&base, |contents| {
        contents.keys[0].deleted_at = Some(time(1));
        contents.history.push(Change {
            id: ChangeId::random(),
            at: time(1),
            device: Some(OTHER_DEVICE),
            before: EntryValue::Key(contents.keys[0].id, KeyValue::DeletedAt(None)),
        });
    });
    let merged = merge(&vault, &base, &own, &server);
    assert_eq!(merged.conflicts[0].device, Some(OTHER_DEVICE));
}

#[test]
fn a_purged_key_stays_only_for_whoever_has_just_begun_to_use_it() {
    let (_dir, vault, base) = setup();
    let (key, identity) = (base.keys[0].id, base.identities[0].id);
    let purged = changed(&base, |contents| {
        contents.purge_key(key);
        contents.purge_identity(identity);
    });
    let renamed = changed(&base, |contents| {
        for host in &mut contents.hosts {
            host.name.push('x');
        }
    });
    let uses = changed(&base, |contents| {
        contents.hosts[1].forwarded_keys = vec![key];
        contents.hosts[1].login = HostLogin::Identity(identity);
    });
    for (one, other) in [(&purged, &renamed), (&renamed, &purged)] {
        let merged = merge(&vault, &base, one, other);
        assert!(merged.keys.is_empty() && merged.identities.is_empty());
        assert_eq!(merged.hosts[0].name, "gatehousex");
        assert!(merged.hosts[0].forwarded_keys.is_empty());
        assert!(merged.hosts[0].login == HostLogin::Own(login("bosun")));
        assert!(matches!(&merged.hosts[1].login, HostLogin::Own(login) if login.key.is_none()));
        assert!(merged.conflicts.is_empty());
    }
    for (one, other) in [(&purged, &uses), (&uses, &purged)] {
        let merged = merge(&vault, &base, one, other);
        assert_eq!((merged.keys.len(), merged.identities.len()), (1, 1));
        assert_eq!(merged.hosts[1].forwarded_keys, [key]);
        assert_eq!(merged.conflicts_of(EntryId::Key(key)).count(), 1);
        assert_eq!(merged.conflicts_of(EntryId::Identity(identity)).count(), 1);
    }
}

/// A Host that stays on its own would refer to what is gone.
#[test]
fn what_stays_refers_to_nothing_that_is_gone() {
    let (_dir, vault, base) = setup();
    let (host, key) = (base.hosts[1].id, base.keys[0].id);
    let purged = changed(&base, |contents| {
        contents.purge_host(host);
        contents.purge_key(key);
    });
    let renamed = changed(&base, |contents| contents.hosts[1].name.push('x'));
    for (one, other) in [(&purged, &renamed), (&renamed, &purged)] {
        let merged = merge(&vault, &base, one, other);
        assert!(merged.keys.is_empty());
        let HostLogin::Own(login) = &merged.hosts[1].login else {
            panic!("the second host has a login of its own");
        };
        assert!(login.key.is_none() && login.password.is_some());
    }
}

/// A third device has typed the value of the Conflict. The device that deletes the
/// Host for good has never seen it.
#[test]
fn a_purged_host_stays_with_a_new_conflict() {
    let (_dir, vault, base) = setup();
    let host = base.hosts[0].id;
    let purged = changed(&base, |contents| contents.purge_host(host));
    let disputed = changed(&base, |contents| {
        contents.conflicts.push(a_conflict(host, 2200));
    });
    for (one, other) in [(&purged, &disputed), (&disputed, &purged)] {
        let merged = merge(&vault, &base, one, other);
        let port = EntryValue::Host(host, HostValue::Port(2200));
        assert!(merged.hosts.iter().any(|left| left.id == host));
        assert!(others(&merged).contains(&port));
    }

    // Whoever has seen it may delete it.
    let purged = changed(&disputed, |contents| contents.purge_host(host));
    for (one, other) in [(&purged, &disputed), (&disputed, &purged)] {
        let merged = merge(&vault, &disputed, one, other);
        assert!(merged.hosts.iter().all(|left| left.id != host));
    }
}

/// Otherwise whoever poses as a Host behind it would only have to wait for the
/// question about an unknown host key.
#[test]
fn host_keys_behind_a_jump_host_stay_if_it_stays() {
    let (_dir, vault, base) = setup();
    let host = base.hosts[0].id;
    assert_eq!(base.known_hosts[0].jump_host, Some(host));
    let purged = changed(&base, |contents| contents.purge_host(host));
    let renamed = changed(&base, |contents| contents.hosts[0].name.push('x'));
    for (one, other) in [(&purged, &renamed), (&renamed, &purged)] {
        let merged = merge(&vault, &base, one, other);
        assert!(merged.known_hosts == base.known_hosts);
    }
    let replaced = changed(&renamed, |contents| {
        contents.known_hosts[0].keys = vec!["new".into()];
    });
    for (one, other) in [(&purged, &replaced), (&replaced, &purged)] {
        let merged = merge(&vault, &base, one, other);
        assert!(merged.known_hosts == replaced.known_hosts);
    }
    for (one, other) in [(&purged, &base), (&base, &purged)] {
        assert!(merge(&vault, &base, one, other).known_hosts.is_empty());
    }
}

fn a_change(entry: HostId, port: u16) -> Change {
    Change {
        id: ChangeId::random(),
        at: time(0),
        device: None,
        before: EntryValue::Host(entry, HostValue::Port(port)),
    }
}

fn a_conflict(entry: HostId, port: u16) -> Conflict {
    Conflict {
        id: ConflictId::random(),
        at: time(0),
        device: None,
        other: EntryValue::Host(entry, HostValue::Port(port)),
    }
}

#[test]
fn the_past_of_both_sides_comes_together() {
    let (_dir, vault, mut base) = setup();
    let host = base.hosts[0].id;
    base.history = vec![a_change(host, 1)];
    base.conflicts = vec![
        a_conflict(host, 1),
        a_conflict(host, 2),
        a_conflict(host, 3),
    ];
    let own = changed(&base, |contents| {
        contents.history.push(a_change(host, 2));
        // Resolved here.
        contents.conflicts.remove(0);
        contents.conflicts.push(a_conflict(host, 4));
        contents.conflicts.push(a_conflict(host, 5));
    });
    let server = changed(&base, |contents| {
        contents.history.push(a_change(host, 3));
        // Resolved there.
        contents.conflicts.remove(1);
        // The same as here.
        contents.conflicts.push(a_conflict(host, 4));
    });
    let merged = merge(&vault, &base, &own, &server);
    let changes: Vec<_> = [&base.history[0], &server.history[1], &own.history[1]].into();
    assert!(merged.history.iter().eq(changes));
    let conflicts = [&base.conflicts[2], &server.conflicts[2], &own.conflicts[3]];
    assert!(merged.conflicts.iter().eq(conflicts));

    // The same detail again, with a value that is known already.
    let own = changed(&own, |contents| contents.hosts[0].port = 5);
    let server = changed(&server, |contents| contents.hosts[0].port = 6);
    let merged = merge(&vault, &base, &own, &server);
    assert_eq!(merged.hosts[0].port, 6);
    assert!(merged.conflicts.iter().eq(conflicts));
}

#[test]
fn the_history_of_both_sides_has_the_last_20_changes() {
    let (_dir, vault, base) = setup();
    let host = base.hosts[0].id;
    let with = |ports: std::ops::Range<u16>| {
        changed(&base, |contents| {
            contents.history = ports.map(|port| a_change(host, port)).collect();
        })
    };
    let merged = merge(&vault, &base, &with(100..115), &with(0..15));
    let ports: Vec<_> = merged.history.iter().map(|change| &change.before).collect();
    let expected = (10..15).chain(100..115);
    let expected: Vec<_> = expected
        .map(|port| EntryValue::Host(host, HostValue::Port(port)))
        .collect();
    assert!(ports.into_iter().eq(&expected));
}

#[test]
fn an_entry_that_stays_keeps_its_past() {
    let (_dir, vault, mut base) = setup();
    let [host, other] = [0, 1].map(|index| base.hosts[index].id);
    base.history = vec![a_change(host, 1), a_change(other, 1)];
    base.conflicts = vec![a_conflict(host, 1), a_conflict(other, 1)];
    let purged = changed(&base, |contents| {
        contents.purge_host(host);
        contents.purge_host(other);
    });
    let renamed = changed(&base, |contents| {
        contents.hosts[0].name.push('x');
        // Was changed, and changed back.
        contents.history.push(a_change(other, 2));
    });
    for (one, other) in [(&purged, &renamed), (&renamed, &purged)] {
        let merged = merge(&vault, &base, one, other);
        assert!(merged.history == base.history[..1]);
        assert!(merged.conflicts[0] == base.conflicts[0]);
        // The other one is about the deletion.
        assert_eq!(merged.conflicts.len(), 2);
        assert_eq!(merged.conflicts_of(EntryId::Host(host)).count(), 2);
    }
}

#[test]
fn a_removed_device_can_turn_out_to_be_lost_but_not_the_other_way_round() {
    use RemovalKind::{Lost, Removed};
    let (_dir, _vault, mut contents) = setup();
    let id = DeviceId([1; 16]);
    contents.devices = vec![Device {
        id,
        name: "device".to_owned(),
        public_key: DevicePrivateKey::random().public_key(),
        added_at: time(0),
        pushes: 0,
        removed: None,
    }];
    contents.mark_removed(id, Removed);
    let removed = contents.devices[0].removed;
    assert_eq!(removed.map(|it| it.kind), Some(Removed));
    contents.mark_removed(id, Removed);
    assert_eq!(contents.devices[0].removed, removed);
    contents.mark_removed(id, Lost);
    let lost = contents.devices[0].removed;
    assert_eq!(lost.map(|it| it.kind), Some(Lost));
    contents.mark_removed(id, Removed);
    assert_eq!(contents.devices[0].removed, lost);
}

#[test]
fn devices_only_ever_become_more_and_stay_removed() {
    let (_dir, vault, mut base) = setup();
    let device = |number: u8| Device {
        id: DeviceId([number; 16]),
        name: format!("device {number}"),
        public_key: DevicePrivateKey::random().public_key(),
        added_at: time(0),
        pushes: 5,
        removed: None,
    };
    let removed = |kind, seconds| {
        Some(Removal {
            at: time(seconds),
            kind,
        })
    };
    use RemovalKind::{Lost, Removed};
    base.devices = (0..6).map(device).collect();
    let own = changed(&base, |contents| {
        let devices = &mut contents.devices;
        devices[0].name = "own".to_owned();
        devices[0].pushes = 7;
        devices[1].name = "own".to_owned();
        devices[1].removed = removed(Removed, 1);
        devices[2].removed = removed(Lost, 1);
        devices[3].removed = removed(Removed, 1);
        devices[4].removed = removed(Lost, 1);
        devices.push(device(10));
    });
    let server = changed(&base, |contents| {
        let devices = &mut contents.devices;
        devices[0].name = "server".to_owned();
        devices[0].pushes = 6;
        devices[2].removed = removed(Removed, 2);
        devices[3].removed = removed(Lost, 2);
        devices[4].removed = removed(Lost, 2);
        devices[5].removed = removed(Removed, 2);
        devices.push(device(11));
    });
    let merged = merge(&vault, &base, &own, &server);
    assert!(merged.conflicts.is_empty());
    let found: Vec<_> = merged
        .devices
        .iter()
        .map(|device| {
            (
                device.id.0[0],
                device.name.as_str(),
                device.pushes,
                device.removed,
            )
        })
        .collect();
    let expected = [
        (0, "server", 7, None),
        (1, "own", 5, removed(Removed, 1)),
        (2, "device 2", 5, removed(Lost, 1)),
        (3, "device 3", 5, removed(Lost, 2)),
        (4, "device 4", 5, removed(Lost, 2)),
        (5, "device 5", 5, removed(Removed, 2)),
        (11, "device 11", 5, None),
        (10, "device 10", 5, None),
    ];
    assert!(found == expected);
}

#[test]
fn a_new_way_back_with_the_recovery_code_wins_over_the_old_one() {
    let (_dir, vault, base) = setup();
    let with = |number| {
        changed(&base, |contents| {
            contents.recovery = Some(RecoveryRecord {
                envelope: Blob(vec![number]),
                proof_hash: [number; 32],
            });
        })
    };
    let (old, own, server) = (with(1), with(2), with(3));
    assert!(merge(&vault, &old, &own, &old).recovery == own.recovery);
    assert!(merge(&vault, &old, &old, &server).recovery == server.recovery);
    assert!(merge(&vault, &old, &own, &server).recovery == server.recovery);
}

/// Each device adds one half.
#[test]
fn jump_hosts_in_a_circle_stay() {
    let (_dir, vault, mut base) = setup();
    base.hosts[1].jump_host = None;
    let [first, second] = [0, 1].map(|index| base.hosts[index].id);
    let own = changed(&base, |contents| contents.hosts[0].jump_host = Some(second));
    let server = changed(&base, |contents| contents.hosts[1].jump_host = Some(first));
    let merged = merge(&vault, &base, &own, &server);
    assert_eq!(merged.hosts[0].jump_host, Some(second));
    assert_eq!(merged.hosts[1].jump_host, Some(first));
    for host in &merged.hosts {
        assert!(merged.login(host).is_some());
    }
}

/// The same entries, typed in on two devices.
#[test]
fn without_a_common_state_the_same_entries_become_one() {
    let (_dir, vault, own) = setup();
    let mut server = support::contents(&vault);
    // The own one is in use.
    server.hosts[0].address = "GATEHOUSE.example".to_owned();
    server.hosts[0].notes = "other notes".to_owned();
    server.hosts[0].deleted_at = Some(time(1));
    server.identities[0].deleted_at = None;
    server.keys[0].deleted_at = None;
    let mut own = own;
    let (own_host, own_key) = (own.hosts[0].id, own.keys[0].id);
    own.hosts[1].deleted_at = Some(time(1));
    server.hosts[1].deleted_at = None;
    own.history = vec![
        a_change(own_host, 1),
        Change {
            before: EntryValue::Host(own_host, HostValue::ForwardedKeys(vec![own_key])),
            ..a_change(own_host, 1)
        },
    ];
    let behind_own = |port, jump_host| Host {
        port,
        jump_host,
        ..a_host("behind.example", "bosun")
    };
    let only_own = [
        behind_own(1, None),
        Host {
            login: HostLogin::Own(login("stoker")),
            ..own.hosts[1].clone()
        },
    ];
    own.hosts.extend(only_own.clone().map(|host| Host {
        id: HostId::random(),
        ..host
    }));
    let both = [server.shared(), own.shared()];
    let merged = merge_shared(&vault, None, &both[1], &both[0]).shared;
    let again = merge_shared(&vault, Some(&both[0]), &merged, &both[0]).shared;
    assert!(again == merged, "merging again changes something");

    assert_eq!((merged.identities.len(), merged.keys.len()), (1, 1));
    assert_eq!(merged.hosts.len(), 4);
    let ids = [0, 1].map(|index| merged.hosts[index].id);
    assert_eq!(ids, [0, 1].map(|index| server.hosts[index].id));
    assert!(
        merged
            .hosts
            .iter()
            .take(3)
            .all(|host| host.deleted_at.is_none())
    );
    assert_eq!(merged.known_hosts.len(), 1);
    // All references followed.
    let (identity, key) = (server.identities[0].id, server.keys[0].id);
    assert!(merged.hosts[0].login == HostLogin::Identity(identity));
    assert_eq!(merged.hosts[0].forwarded_keys, [key]);
    assert_eq!(merged.hosts[3].jump_host, Some(server.hosts[0].id));
    assert!(matches!(&merged.hosts[3].login, HostLogin::Own(login) if login.key.is_none()));
    let past: Vec<_> = merged.history.iter().map(|change| &change.before).collect();
    let host = server.hosts[0].id;
    let expected = [
        EntryValue::Host(host, HostValue::Port(1)),
        EntryValue::Host(host, HostValue::ForwardedKeys(vec![key])),
    ];
    assert!(past.into_iter().eq(&expected));
    let mut contents = own.clone();
    contents.set_shared(merged);
    let notes = HostValue::Notes(own.hosts[0].notes.clone());
    let address = HostValue::Address("gatehouse.example".to_owned());
    let expected = [address, notes].map(|value| EntryValue::Host(host, value));
    assert!(others(&contents) == expected);
}

#[test]
fn each_entry_is_paired_once_and_with_one_in_use_first() {
    let (_dir, vault, _) = setup();
    let empty = vault.contents().clone();
    let deleted = |host: Host| Host {
        deleted_at: Some(time(1)),
        ..host
    };
    let same = || a_host("same.example", "bosun");
    let own = changed(&empty, |contents| {
        contents.hosts = vec![deleted(same()), same(), same()];
    });
    let server = changed(&empty, |contents| {
        contents.hosts = vec![deleted(same()), same()];
    });
    let merged = merge_shared(&vault, None, &own.shared(), &server.shared()).shared;
    // The third is paired with nobody.
    let expected = [
        &Host {
            deleted_at: None,
            ..server.hosts[0].clone()
        },
        &server.hosts[1],
        &own.hosts[0],
    ];
    assert!(merged.hosts.iter().eq(expected));
}

#[test]
fn a_chain_of_jump_hosts_is_recognized_from_its_beginning() {
    let (_dir, vault, _) = setup();
    let chain = || {
        let mut hosts: Vec<Host> = Vec::new();
        for number in 0..5 {
            let mut host = a_host(&format!("host-{number}.example"), "bosun");
            host.jump_host = hosts.first().map(|host| host.id);
            hosts.insert(0, host);
        }
        changed(vault.contents(), |contents| contents.hosts = hosts).shared()
    };
    let (own, server) = (chain(), chain());
    let merged = merge_shared(&vault, None, &own, &server);
    assert!(merged.shared == server);
}

#[test]
fn an_identity_and_a_key_need_more_than_the_same_name() {
    let (_dir, vault, own) = setup();
    let mut server = own.clone();
    server.identities[0].id = IdentityId::random();
    server.identities[0].login.user = "stoker".to_owned();
    server.keys[0].id = KeyId::random();
    server.keys[0].fingerprint = "SHA256:another".to_owned();
    let merged = merge_shared(&vault, None, &own.shared(), &server.shared()).shared;
    assert_eq!((merged.identities.len(), merged.keys.len()), (2, 2));
}

#[test]
fn a_conflict_ends_with_either_value() {
    let (_dir, _vault, base) = setup();
    let host = base.hosts[0].id;
    let with = changed(&base, |contents| {
        contents.conflicts = vec![a_conflict(host, 1), a_conflict(host, 2)];
    });
    let first = with.conflicts[0].id;
    let mut kept = with.clone();
    assert_eq!(kept.resolve(first, Resolution::KeepCurrent), Ok(()));
    assert!(kept.hosts == base.hosts && kept.conflicts == with.conflicts[1..]);
    let mut used = with.clone();
    assert_eq!(used.resolve(first, Resolution::UseOther), Ok(()));
    assert_eq!(used.hosts[0].port, 1);
    assert!(used.conflicts == with.conflicts[1..]);
    let mut unknown = with.clone();
    let result = unknown.resolve(ConflictId::random(), Resolution::UseOther);
    assert_eq!(result, Ok(()));
    assert!(unknown == with);
}

/// Such as after the user has typed the other value, here or on another device.
#[test]
fn a_conflict_ends_when_its_other_value_applies_anyway() {
    let (_dir, mut vault, base) = setup();
    let host = base.hosts[0].id;
    let with = changed(&base, |contents| {
        let own = HostLogin::Own(Login {
            password: Some(seal(&vault, "invented")),
            ..login("bosun")
        });
        let login = EntryValue::Host(host, HostValue::Login(own));
        let deletion = EntryValue::Host(host, HostValue::DeletedAt(Some(time(1))));
        contents.conflicts = [login, deletion]
            .map(|other| Conflict {
                other,
                ..a_conflict(host, 1)
            })
            .into();
        contents.conflicts.push(a_conflict(host, 1));
        contents.conflicts.push(a_conflict(host, 2));
    });
    let own_login = HostLogin::Own(Login {
        // Sealed anew, as when it is typed.
        password: Some(seal(&vault, "invented")),
        ..login("bosun")
    });
    let settle = |contents: &mut Contents| {
        contents.hosts[0].login = own_login.clone();
        contents.hosts[0].deleted_at = Some(time(5));
        contents.hosts[0].port = 1;
    };
    let left = &with.conflicts[3..];

    let merged = merge(&vault, &base, &changed(&base, settle), &with);
    assert!(merged.conflicts == left);

    vault.change(|contents| *contents = with.clone()).unwrap();
    assert!(vault.contents().conflicts == with.conflicts);
    vault.change(settle).unwrap();
    assert!(vault.contents().conflicts == left);
}

#[test]
fn a_value_that_refers_to_what_is_gone_leaves_the_conflict() {
    let (_dir, _vault, base) = setup();
    let host = base.hosts[0].id;
    let mut contents = changed(&base, |contents| {
        contents.conflicts = vec![Conflict {
            other: EntryValue::Host(host, HostValue::ForwardedKeys(vec![KeyId::random()])),
            ..a_conflict(host, 1)
        }];
    });
    let before = contents.clone();
    let conflict = contents.conflicts[0].id;
    let result = contents.resolve(conflict, Resolution::UseOther);
    assert_eq!(result, Err(MissingReference::Key));
    assert!(contents == before);
    assert_eq!(contents.resolve(conflict, Resolution::KeepCurrent), Ok(()));
    assert!(contents.conflicts.is_empty());
}

/// With the time of the old deletion, it could be gone at once.
#[test]
fn using_a_deletion_begins_its_30_days_anew() {
    let (_dir, _vault, mut contents) = setup();
    let host = contents.hosts[0].id;
    contents.conflicts = vec![Conflict {
        other: EntryValue::Host(host, HostValue::DeletedAt(Some(SystemTime::UNIX_EPOCH))),
        ..a_conflict(host, 1)
    }];
    let start = SystemTime::now();
    let conflict = contents.conflicts[0].id;
    contents.resolve(conflict, Resolution::UseOther).unwrap();
    assert!(contents.hosts[0].deleted_at.unwrap() >= start);
}

#[test]
fn what_the_user_types_wins_over_what_arrived_meanwhile() {
    let (_dir, _vault, shown) = setup();
    let host = shown.hosts[0].id;
    let mut contents = changed(&shown, |contents| {
        contents.hosts[0].name = "arrived".to_owned();
        contents.hosts[0].notes = "arrived".to_owned();
        contents.hosts[0].tags.push("arrived".to_owned());
        contents.hosts[0].port = 2222;
        contents.history.push(Change {
            device: Some(OTHER_DEVICE),
            before: EntryValue::Host(host, HostValue::Name("gatehouse".to_owned())),
            ..a_change(host, 1)
        });
    });
    let mut edited = shown.hosts[0].clone();
    edited.name = "typed".to_owned();
    edited.port = 2222;
    edited.group = None;
    edited.tags = vec!["typed".to_owned()];
    let before = contents.clone();
    contents.apply_edit(&shown.hosts[0], edited.clone());
    let expected = Host {
        notes: "arrived".to_owned(),
        tags: vec!["typed".to_owned(), "arrived".to_owned()],
        ..edited.clone()
    };
    assert!(contents.hosts[0] == expected);
    assert!(contents.hosts[1..] == before.hosts[1..] && contents.history == before.history);
    let name = HostValue::Name("arrived".to_owned());
    assert!(others(&contents) == [EntryValue::Host(host, name)]);
    assert_eq!(contents.conflicts[0].device, Some(OTHER_DEVICE));

    // Nothing has arrived for these.
    let mut identity = shown.identities[0].clone();
    identity.name = "typed".to_owned();
    contents.apply_edit(&shown.identities[0], identity.clone());
    let mut key = shown.keys[0].clone();
    key.name = "typed".to_owned();
    contents.apply_edit(&shown.keys[0], key.clone());
    assert!(contents.identities == [identity] && contents.keys == [key]);
    assert_eq!(contents.conflicts.len(), 1);
}

#[test]
fn an_entry_that_was_deleted_meanwhile_stays_only_with_an_edit() {
    let (_dir, _vault, shown) = setup();
    let host = shown.hosts[0].id;
    let deleted = changed(&shown, |contents| {
        contents.hosts[0].deleted_at = Some(time(1));
    });
    let purged = changed(&shown, |contents| contents.purge_host(host));
    let mut edited = shown.hosts[0].clone();
    edited.name = "typed".to_owned();
    for before in [deleted, purged] {
        let mut contents = before.clone();
        contents.apply_edit(&shown.hosts[0], shown.hosts[0].clone());
        assert!(contents == before, "nothing was typed");
        contents.apply_edit(&shown.hosts[0], edited.clone());
        assert!(contents.hosts.contains(&edited));
        let [EntryValue::Host(id, HostValue::DeletedAt(Some(_)))] = others(&contents)[..] else {
            panic!("there is a conflict about the deletion");
        };
        assert_eq!(id, host);
    }
}

#[test]
fn an_edit_leaves_what_the_form_does_not_show() {
    let (_dir, vault, shown) = setup();
    let contents = changed(&shown, |contents| {
        contents.hosts[0].last_used = Some(time(9));
        contents.keys[0].last_used = Some(time(9));
        // Another key of the Vault has arrived.
        contents.keys[0].private_key = seal(&vault, "sealed anew");
    });
    let mut edited = contents.clone();
    let mut host = shown.hosts[0].clone();
    host.name = "typed".to_owned();
    edited.apply_edit(&shown.hosts[0], host);
    let mut key = shown.keys[0].clone();
    key.name = "typed".to_owned();
    edited.apply_edit(&shown.keys[0], key);
    let mut expected = contents;
    expected.hosts[0].name = "typed".to_owned();
    expected.keys[0].name = "typed".to_owned();
    assert!(edited == expected);
}

#[test]
fn an_edit_does_not_bring_back_a_key_that_was_deleted_for_good() {
    let (_dir, _vault, shown) = setup();
    let (host, key) = (shown.hosts[0].id, shown.keys[0].id);
    let login = Login {
        user: "typed".to_owned(),
        key: Some(key),
        password: None,
    };
    let mut edited = shown.hosts[0].clone();
    edited.login = HostLogin::Own(login.clone());
    edited.forwarded_keys = vec![key];
    let mut identity = shown.identities[0].clone();
    identity.login = login;
    let without_key = changed(&shown, |contents| contents.purge_key(key));
    let without_both = changed(&without_key, |contents| contents.purge_host(host));
    for mut contents in [without_key, without_both] {
        contents.apply_edit(&shown.hosts[0], edited.clone());
        contents.apply_edit(&shown.identities[0], identity.clone());
        let host = contents
            .hosts
            .iter()
            .find(|known| known.id == host)
            .unwrap();
        assert!(host.forwarded_keys.is_empty());
        let HostLogin::Own(login) = &host.login else {
            panic!("the host has a login of its own");
        };
        for login in [login, &contents.identities[0].login] {
            assert_eq!((login.user.as_str(), login.key), ("typed", None));
        }
    }
}

/// The same numbers in every run.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        // SplitMix64.
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((mixed ^ (mixed >> 31)) % limit as u64) as usize
    }
}

/// One of several devices with the same Vault.
struct Synced {
    id: DeviceId,
    vault: Vault,
    base: Shared,
}

impl Synced {
    /// Gives the Sync Server what this device has, and takes what it has.
    fn sync(&mut self, server: &mut Shared) {
        let own = self.vault.contents().shared();
        let key = self.vault.key();
        let merged = Shared::merge(Some(&self.base), &own, server, key, self.id).unwrap();
        let again = Shared::merge(Some(server), &merged.shared, server, key, self.id).unwrap();
        assert!(
            again.shared == merged.shared,
            "merging again changes something"
        );
        *server = merged.shared;
        self.base = server.clone();
        if own != *server {
            // Merging writes no History, unlike the user.
            let change = |contents: &mut Contents| contents.set_shared(server.clone());
            self.vault.change(change).unwrap();
            self.vault.change(change).unwrap();
        }
    }

    /// Does something to an entry. `text` is what the user types, if it needs
    /// something typed.
    fn step(&mut self, random: &mut Random, text: &str) -> (Option<EntryId>, Typed) {
        let host = random.below(self.vault.contents().hosts.len().max(1));
        let what = random.below(17);
        let sealed = seal(&self.vault, "the same password");
        let vault = &mut self.vault;
        vault
            .change(|contents| {
                let key = contents.keys.first().map(|key| key.id);
                let other = contents.hosts.first().map(|host| host.id);
                let text = text.to_owned();
                let Some(entry) = contents.hosts.get_mut(host) else {
                    return (None, Typed::No);
                };
                let id = entry.id;
                match what {
                    0 => entry.name = text,
                    1 => entry.notes = text,
                    2 => entry.tags.push(text),
                    3 => {
                        entry.login = HostLogin::Own(Login {
                            user: text,
                            key,
                            password: Some(sealed),
                        });
                    }
                    4 => {
                        let Some(identity) = contents.identities.first_mut() else {
                            return (None, Typed::No);
                        };
                        identity.name = text;
                        return (Some(EntryId::Identity(identity.id)), Typed::Yes);
                    }
                    12 => {
                        contents.workspaces[0].name = text;
                        let id = contents.workspaces[0].id;
                        return (Some(EntryId::Workspace(id)), Typed::Yes);
                    }
                    13 => {
                        contents.snippets[0].command = text;
                        let id = contents.snippets[0].id;
                        return (Some(EntryId::Snippet(id)), Typed::Yes);
                    }
                    14 => {
                        let new = Layout::Terminal(SavedTerminal::Host(id));
                        let is_shell = |terminal: &_| *terminal == SavedTerminal::LocalShell;
                        contents.workspaces[0]
                            .layout
                            .insert(is_shell, Side::Left, new);
                        return (None, Typed::No);
                    }
                    15 => {
                        contents.port_forwards[0].host = id;
                        return (None, Typed::No);
                    }
                    16 => {
                        contents.terminal.font = TerminalFont::Installed(text);
                        return (None, Typed::No);
                    }
                    5 => {
                        let new = a_host(&text, "bosun");
                        let id = EntryId::Host(new.id);
                        contents.hosts.push(new);
                        return (Some(id), Typed::Yes);
                    }
                    _ => {
                        match what {
                            6 => entry.deleted_at = Some(SystemTime::now()),
                            7 => entry.deleted_at = None,
                            8 => entry.jump_host = other,
                            9 => entry.forwarded_keys = key.into_iter().collect(),
                            10 => {
                                contents.purge_host(id);
                                return (Some(EntryId::Host(id)), Typed::Purged);
                            }
                            _ => {
                                if let Some(key) = key {
                                    contents.purge_key(key);
                                }
                            }
                        }
                        return (None, Typed::No);
                    }
                }
                (Some(EntryId::Host(id)), Typed::Yes)
            })
            .unwrap()
    }
}

fn deletion(shared: &Shared, entry: EntryId) -> Option<Option<SystemTime>> {
    let (hosts, identities, keys) = (&shared.hosts, &shared.identities, &shared.keys);
    match entry {
        EntryId::Host(id) => hosts.iter().find(|e| e.id == id).map(|e| e.deleted_at),
        EntryId::Identity(id) => identities.iter().find(|e| e.id == id).map(|e| e.deleted_at),
        EntryId::Key(id) => keys.iter().find(|e| e.id == id).map(|e| e.deleted_at),
        EntryId::Workspace(id) => {
            let mut workspaces = shared.workspaces.iter();
            workspaces.find(|e| e.id == id).map(|e| e.deleted_at)
        }
        EntryId::PortForward(id) => {
            let mut port_forwards = shared.port_forwards.iter();
            port_forwards.find(|e| e.id == id).map(|e| e.deleted_at)
        }
        EntryId::Snippet(id) => {
            let mut snippets = shared.snippets.iter();
            snippets.find(|e| e.id == id).map(|e| e.deleted_at)
        }
    }
}

fn exists(shared: &Shared, entry: EntryId) -> bool {
    deletion(shared, entry).is_some()
}

fn is_in_trash(shared: &Shared, entry: EntryId) -> bool {
    deletion(shared, entry).flatten().is_some()
}

enum Typed {
    Yes,
    No,
    /// With everything that was typed on this device before.
    Purged,
}

/// Three devices change, delete and sync in any order.
#[test]
fn all_devices_end_up_the_same_and_nothing_typed_is_lost() {
    let (dir, mut vault, contents) = setup();
    vault.change(|own| *own = contents).unwrap();
    let start = vault.contents().shared();
    let key = VaultKey::from_bytes(vault.key().as_bytes());
    drop(vault);
    let file = fs::read(dir.path().join("vault.cryterm")).unwrap();
    for seed in 0..20 {
        let mut random = Random(seed);
        let dirs = [(); 3].map(|()| tempfile::tempdir().unwrap());
        let mut devices = [0, 1, 2].map(|index: usize| {
            let dir = dirs[index].path();
            fs::write(dir.join("vault.cryterm"), &file).unwrap();
            Synced {
                id: DeviceId([index as u8; 16]),
                vault: Vault::unlock_with_key(dir, &key).unwrap(),
                base: start.clone(),
            }
        });
        let mut server = start.clone();
        // About which entry, and what.
        let mut typed: Vec<(EntryId, String)> = Vec::new();
        let mut sync = |device: &mut Synced, typed: &mut Vec<(EntryId, String)>| {
            let before = [device.vault.contents().shared(), server.clone()];
            device.sync(&mut server);
            // One side had it in the Trash, the other one has deleted it for good.
            // A third one may still keep it.
            typed.retain(|(about, text)| {
                exists(&server, *about)
                    || !before.iter().any(|side| {
                        is_in_trash(side, *about)
                            && serde_json::to_string(side).unwrap().contains(text)
                    })
            });
        };
        for step in 0..30 {
            let index = random.below(3);
            if random.below(4) == 0 {
                sync(&mut devices[index], &mut typed);
                continue;
            }
            let text = format!("typed-{step}.");
            let known = serde_json::to_string(&devices[index].vault.contents().shared()).unwrap();
            match devices[index].step(&mut random, &text) {
                (Some(entry), Typed::Yes) => typed.push((entry, text)),
                (Some(entry), Typed::Purged) => {
                    typed.retain(|(about, text)| *about != entry || !known.contains(text));
                }
                _ => {}
            }
        }
        for _ in 0..2 {
            for device in &mut devices {
                sync(device, &mut typed);
            }
        }
        for device in &devices {
            assert!(device.vault.contents().shared() == server, "seed {seed}");
        }
        for terminal in server.workspaces.iter().flat_map(|w| w.layout.terminals()) {
            if let SavedTerminal::Host(id) = terminal {
                assert!(exists(&server, EntryId::Host(*id)), "seed {seed}");
            }
        }
        let json = serde_json::to_string(&server).unwrap();
        let contents = devices[0].vault.contents();
        for (entry, text) in typed {
            let is_history_full = contents.history_of(entry).count() == CHANGES_PER_ENTRY;
            assert!(
                is_history_full || json.contains(&text),
                "seed {seed}: {text} is lost"
            );
        }
    }
}

#[test]
fn global_values_come_together_one_by_one_without_a_conflict() {
    let (_dir, vault, mut base) = setup();
    base.terminal = TerminalSettings::default();
    let own = changed(&base, |contents| {
        contents.terminal.theme = Theme::Nord;
        contents.terminal.font_size = FontSize::new(20).unwrap();
        contents.terminal.backspace = Backspace::ControlH;
    });
    let blinking = CursorStyle {
        shape: CursorShape::Bar,
        blinks: true,
    };
    let server = changed(&base, |contents| {
        contents.terminal.font_size = FontSize::new(9).unwrap();
        contents.terminal.cursor = blinking;
        contents.terminal.backspace = Backspace::ControlH;
    });
    let merged = merge(&vault, &base, &own, &server);
    let expected = TerminalSettings {
        theme: Theme::Nord,
        font_size: FontSize::new(9).unwrap(),
        cursor: blinking,
        backspace: Backspace::ControlH,
        ..TerminalSettings::default()
    };
    assert_eq!(merged.terminal, expected);
    assert!(merged.conflicts.is_empty() && merged.history.is_empty());

    // Without a common state, whatever is not the default has been chosen.
    let merged = merge_shared(&vault, None, &own.shared(), &server.shared()).shared;
    assert_eq!(merged.terminal, expected);
}

#[test]
fn shortcuts_come_together_command_by_command() {
    let (_dir, vault, mut base) = setup();
    let shortcuts = |all: &[(&str, Option<&str>)]| {
        let all = all.iter();
        all.map(|(id, keys)| ((*id).to_owned(), keys.map(str::to_owned)))
            .collect()
    };
    base.shortcuts.mac = shortcuts(&[
        ("reset here", Some("f1")),
        ("reset there", Some("f2")),
        ("both", Some("f3")),
    ]);
    base.shortcuts.other = shortcuts(&[]);
    let own = changed(&base, |contents| {
        contents.shortcuts.mac = shortcuts(&[
            ("reset there", Some("f2")),
            ("both", None),
            ("new here", Some("f5")),
        ]);
        contents.shortcuts.other = shortcuts(&[("only on the others", None)]);
    });
    let server = changed(&base, |contents| {
        contents.shortcuts.mac = shortcuts(&[
            ("reset here", Some("f1")),
            ("both", Some("f4")),
            // The same keys for something else.
            ("new there", Some("f5")),
        ]);
    });
    let merged = merge(&vault, &base, &own, &server);
    let expected = [
        ("both", Some("f4")),
        ("new here", Some("f5")),
        ("new there", Some("f5")),
    ];
    assert!(merged.shortcuts.mac == shortcuts(&expected));
    assert!(merged.shortcuts.other == own.shortcuts.other);
    assert!(merged.conflicts.is_empty());
}

#[test]
fn risky_patterns_take_and_lose_what_either_side_adds_and_removes() {
    let (_dir, vault, mut base) = setup();
    let texts = |texts: &[&str]| texts.iter().map(|text| (*text).to_owned()).collect();
    base.risky_patterns = texts(&["a", "b", "c"]);
    let own = changed(&base, |contents| {
        contents.risky_patterns = texts(&["b", "c", "own"]);
    });
    let server = changed(&base, |contents| {
        contents.risky_patterns = texts(&["a", "b", "server"]);
    });
    let merged = merge(&vault, &base, &own, &server);
    assert_eq!(merged.risky_patterns, ["b", "server", "own"]);
}

#[test]
fn different_details_of_the_new_kinds_come_together() {
    let (_dir, vault, base) = setup();
    let first = base.hosts[0].id;
    let own = changed(&base, |contents| {
        contents.workspaces[0].name = "own".to_owned();
        contents.port_forwards[0].name = "own".to_owned();
        contents.snippets[0].command = "own".to_owned();
        contents.hosts[0].is_production = false;
    });
    let server = changed(&base, |contents| {
        contents.workspaces[0].layout = nested_layout(first, first);
        contents.workspaces[0].view = WorkspaceView::Split;
        contents.port_forwards[0].host = first;
        contents.port_forwards[0].reconnects = false;
        contents.snippets[0].defaults.clear();
        contents.hosts[0].terminal.backspace = None;
    });
    let merged = merge(&vault, &base, &own, &server);
    let mut expected = server;
    expected.workspaces[0].name = "own".to_owned();
    expected.port_forwards[0].name = "own".to_owned();
    expected.snippets[0].command = "own".to_owned();
    expected.hosts[0].is_production = false;
    assert!(merged.shared() == expected.shared());
}

/// Typed in on two devices, whose Hosts have other IDs.
#[test]
fn without_a_common_state_the_same_entries_of_the_new_kinds_become_one() {
    let (_dir, vault, mut own) = setup();
    let (_other_dir, _, mut server) = setup();
    server.keys[0].private_key = seal(&vault, "the same");
    for contents in [&mut own, &mut server] {
        contents.identities[0].login.password = None;
        contents.hosts[1].login = HostLogin::Own(login("ferryman"));
    }
    let [host, other] = [0, 1].map(|index| own.hosts[index].id);
    let (workspace, port_forward) = (own.workspaces[0].id, own.port_forwards[0].id);
    let past = [
        EntryValue::Workspace(
            workspace,
            WorkspaceValue::Layout(nested_layout(other, host)),
        ),
        EntryValue::PortForward(port_forward, PortForwardValue::Host(host)),
        EntryValue::Snippet(own.snippets[0].id, SnippetValue::Command("past".to_owned())),
    ];
    own.history = Vec::from(past.clone().map(|before| Change {
        before,
        ..a_change(host, 1)
    }));
    own.conflicts = Vec::from(past.map(|other| Conflict {
        other,
        ..a_conflict(host, 1)
    }));
    // The same name is not enough.
    own.snippets.push(Snippet {
        id: SnippetId::random(),
        command: "another command".to_owned(),
        ..own.snippets[0].clone()
    });
    let merged = merge_shared(&vault, None, &own.shared(), &server.shared()).shared;

    assert!(merged.workspaces == server.workspaces);
    assert!(merged.port_forwards == server.port_forwards);
    assert!(merged.snippets[..2] == server.snippets[..]);
    assert!(merged.snippets[2..] == own.snippets[2..]);
    let [host, other] = [0, 1].map(|index| server.hosts[index].id);
    let (workspace, port_forward) = (server.workspaces[0].id, server.port_forwards[0].id);
    let past = [
        EntryValue::Workspace(
            workspace,
            WorkspaceValue::Layout(nested_layout(other, host)),
        ),
        EntryValue::PortForward(port_forward, PortForwardValue::Host(host)),
        EntryValue::Snippet(
            server.snippets[0].id,
            SnippetValue::Command("past".to_owned()),
        ),
    ];
    assert!(merged.history.iter().map(|change| &change.before).eq(&past));
    let conflicts = merged.conflicts.iter();
    assert!(conflicts.map(|conflict| &conflict.other).eq(&past));
}

/// Used anew by a Workspace or a Port Forward.
#[test]
fn a_purged_host_stays_only_for_whoever_has_just_begun_to_use_it() {
    let (_dir, vault, mut base) = setup();
    let host = a_host("new.example", "bosun");
    let id = host.id;
    base.hosts.push(host);
    let purged = changed(&base, |contents| contents.purge_host(id));
    let uses: [fn(&mut Contents, HostId); 2] = [
        |contents, id| {
            contents.workspaces[0].layout = nested_layout(id, contents.hosts[0].id);
        },
        |contents, id| contents.port_forwards[0].host = id,
    ];
    for used in uses {
        let used = changed(&base, |contents| used(contents, id));
        for (own, server) in [(&purged, &used), (&used, &purged)] {
            let merged = merge(&vault, &base, own, server);
            assert!(merged.hosts.iter().any(|host| host.id == id));
            assert!(merged.workspaces == used.workspaces);
            assert!(merged.port_forwards == used.port_forwards);
        }
        // Whoever has used it for long loses it.
        let renamed = changed(&used, |contents| {
            contents.workspaces[0].name = "renamed".to_owned();
            contents.port_forwards[0].name = "renamed".to_owned();
        });
        let purged = changed(&used, |contents| contents.purge_host(id));
        for (own, server) in [(&purged, &renamed), (&renamed, &purged)] {
            let merged = merge(&vault, &used, own, server);
            assert!(merged.hosts.iter().all(|host| host.id != id));
            assert_eq!(merged.workspaces[0].name, "renamed");
            assert!(merged.workspaces[0].layout == purged.workspaces[0].layout);
            // It keeps saying which one is missing.
            assert!(merged.port_forwards == renamed.port_forwards);
        }
    }
}

/// What the Host was in is not lost with it on the other device.
#[test]
fn a_purged_host_that_stays_keeps_its_place_in_workspaces() {
    let (_dir, vault, mut base) = setup();
    let [kept, other] = [0, 1].map(|index| base.hosts[index].id);
    let only = |id| Layout::Terminal(SavedTerminal::Host(id));
    base.workspaces[0].layout = split(SplitAxis::Vertical, [(300, only(kept)), (700, only(other))]);
    base.workspaces[1].layout = only(kept);
    let purged = changed(&base, |contents| contents.purge_host(kept));
    assert_eq!(purged.workspaces.len(), 1);
    let edited = changed(&base, |contents| {
        contents.hosts[0].notes = "still needed".to_owned();
    });
    for (own, server) in [(&purged, &edited), (&edited, &purged)] {
        let merged = merge(&vault, &base, own, server);
        assert!(merged.hosts.iter().any(|host| host.id == kept));
        assert_eq!(merged.workspaces.len(), 2);
        for workspace in &base.workspaces {
            assert!(merged.workspaces.contains(workspace));
        }
    }

    // A layout that was changed after that stays as it is.
    let rearranged = changed(&purged, |contents| {
        contents.workspaces[0].layout = Layout::Terminal(SavedTerminal::LocalShell);
    });
    let merged = merge(&vault, &base, &rearranged, &edited);
    assert_eq!(merged.workspaces[0].layout, rearranged.workspaces[0].layout);
}

/// One Host stays for each device, and nobody needs the third one.
#[test]
fn only_the_hosts_that_stay_come_back_into_a_workspace() {
    let (_dir, vault, mut base) = setup();
    base.hosts.push(a_host("new.example", "bosun"));
    let [first, both, last] = [0, 1, 2].map(|index| base.hosts[index].id);
    let only = |id| Layout::Terminal(SavedTerminal::Host(id));
    let (shell, wall) = (
        Layout::Terminal(SavedTerminal::LocalShell),
        split(
            SplitAxis::Vertical,
            [
                (500, only(last)),
                (500, Layout::Terminal(SavedTerminal::LocalShell)),
            ],
        ),
    );
    base.workspaces[0].layout = split(
        SplitAxis::Horizontal,
        [
            (250, only(first)),
            (500, only(both)),
            (100, shell),
            (150, wall),
        ],
    );
    let device = |purged: [HostId; 2], needed: HostId| {
        changed(&base, |contents| {
            for id in purged {
                contents.purge_host(id);
            }
            let mut hosts = contents.hosts.iter_mut();
            let needed = hosts.find(|host| host.id == needed).unwrap();
            needed.notes = "still needed".to_owned();
        })
    };
    let one = device([first, both], last);
    let other = device([both, last], first);
    let expected = base.workspaces[0].layout.clone();
    let expected = expected.without(|terminal| *terminal == SavedTerminal::Host(both));
    for (own, server) in [(&one, &other), (&other, &one)] {
        let merged = merge(&vault, &base, own, server);
        assert_eq!(Some(&merged.workspaces[0].layout), expected.as_ref());
    }
}

#[test]
fn an_edited_layout_loses_the_hosts_that_were_deleted_for_good() {
    let (_dir, _vault, mut shown) = setup();
    let [first, second] = [0, 1].map(|index| shown.hosts[index].id);
    let only = |id| Layout::Terminal(SavedTerminal::Host(id));
    shown.workspaces[0].layout = only(first);
    let mut contents = changed(&shown, |contents| contents.purge_host(second));
    let mut edited = shown.workspaces[0].clone();
    edited.layout = split(
        SplitAxis::Vertical,
        [(500, only(first)), (500, only(second))],
    );
    contents.apply_edit(&shown.workspaces[0], edited.clone());
    assert_eq!(contents.workspaces[0].layout, only(first));

    // Nothing is left of it.
    let mut contents = changed(&shown, |contents| contents.purge_host(first));
    let before = contents.clone();
    edited.layout = only(first);
    edited.name = "typed".to_owned();
    contents.apply_edit(&shown.workspaces[0], edited);
    assert!(contents == before);
}
