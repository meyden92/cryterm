//! Restoring what is in the Trash, and deleting it for good.

mod support;

use std::time::{Duration, SystemTime};

use cryterm_vault::{
    Contents, HostId, HostLogin, IdentityId, KeyId, KnownHost, Layout, Login, SavedTerminal,
    SplitAxis, Vault, days_left_in_trash,
};
use support::{PASSWORD, create, password, split};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Two Hosts, an Identity and a key that refer to each other, and one entry of every other
/// kind. Every one of them is in the Trash since `deleted_at`, and what comes after them
/// since later.
fn all_deleted(vault: &Vault, deleted_at: SystemTime) -> Contents {
    let mut contents = support::contents(vault);
    contents.hosts[0].deleted_at = Some(deleted_at);
    contents.hosts[1].deleted_at = Some(deleted_at);
    contents.identities[0].deleted_at = Some(deleted_at);
    contents.keys[0].deleted_at = Some(deleted_at);
    contents.workspaces[0].deleted_at = Some(deleted_at);
    contents.port_forwards[0].deleted_at = Some(deleted_at);
    contents.snippets[0].deleted_at = Some(deleted_at);
    contents
}

#[test]
fn restoring_changes_nothing_but_the_time() {
    let dir = tempfile::tempdir().unwrap();
    let (vault, _) = create(dir.path());
    let mut contents = all_deleted(&vault, SystemTime::now());
    let mut expected = contents.clone();

    contents.restore_host(contents.hosts[1].id);
    expected.hosts[1].deleted_at = None;
    assert!(contents == expected, "only this host is restored");

    contents.restore_identity(contents.identities[0].id);
    expected.identities[0].deleted_at = None;
    assert!(contents == expected, "only this identity is restored");

    contents.restore_key(contents.keys[0].id);
    expected.keys[0].deleted_at = None;
    assert!(contents == expected, "only this key is restored");

    contents.restore_workspace(contents.workspaces[0].id);
    expected.workspaces[0].deleted_at = None;
    assert!(contents == expected, "only this workspace is restored");

    contents.restore_port_forward(contents.port_forwards[0].id);
    expected.port_forwards[0].deleted_at = None;
    assert!(contents == expected, "only this port forward is restored");

    contents.restore_snippet(contents.snippets[0].id);
    expected.snippets[0].deleted_at = None;
    assert!(contents == expected, "only this snippet is restored");
}

#[test]
fn nothing_refers_to_a_purged_key() {
    let dir = tempfile::tempdir().unwrap();
    let (vault, _) = create(dir.path());
    let mut contents = all_deleted(&vault, SystemTime::now());
    let mut other_key = contents.keys[0].clone();
    other_key.id = KeyId::random();
    contents.hosts[0].forwarded_keys.push(other_key.id);
    let mut other_identity = contents.identities[0].clone();
    other_identity.id = IdentityId::random();
    other_identity.login.key = Some(other_key.id);
    contents.identities.push(other_identity);
    contents.keys.push(other_key.clone());

    let mut expected = contents.clone();
    expected.keys = vec![other_key.clone()];
    expected.hosts[0].forwarded_keys = vec![other_key.id];
    let HostLogin::Own(login) = &mut expected.hosts[1].login else {
        panic!("the second host has a login of its own");
    };
    login.key = None;
    expected.identities[0].login.key = None;

    contents.purge_key(contents.keys[0].id);
    assert!(contents == expected);
}

#[test]
fn hosts_keep_the_user_of_a_purged_identity() {
    let dir = tempfile::tempdir().unwrap();
    let (vault, _) = create(dir.path());
    let mut contents = all_deleted(&vault, SystemTime::now());
    let mut other_identity = contents.identities[0].clone();
    other_identity.id = IdentityId::random();
    let mut other_host = contents.hosts[0].clone();
    other_host.login = HostLogin::Identity(other_identity.id);
    contents.identities.push(other_identity.clone());
    contents.hosts.push(other_host);

    let mut expected = contents.clone();
    expected.identities = vec![other_identity];
    expected.hosts[0].login = HostLogin::Own(Login {
        user: "bosun".to_owned(),
        key: None,
        password: None,
    });

    contents.purge_identity(contents.identities[0].id);
    assert!(contents == expected);
}

/// A Host behind a purged Jump Host must not be connected to directly, so it
/// keeps saying which Host is missing.
#[test]
fn purging_a_host_removes_only_this_host() {
    let dir = tempfile::tempdir().unwrap();
    let (vault, _) = create(dir.path());
    let mut contents = all_deleted(&vault, SystemTime::now());
    let mut expected = contents.clone();
    expected.hosts.remove(0);
    // The only host key belongs to a Host behind this one.
    expected.known_hosts.clear();
    let second = Layout::Terminal(SavedTerminal::Host(contents.hosts[1].id));
    let shell = Layout::Terminal(SavedTerminal::LocalShell);
    expected.workspaces[0].layout = split(SplitAxis::Vertical, [(700, second), (300, shell)]);
    contents.purge_host(contents.hosts[0].id);
    assert!(contents == expected);
}

/// The same address behind another Jump Host is another machine, and one that belongs
/// to the purged Host itself may belong to others too.
#[test]
fn host_keys_behind_a_jump_host_go_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let (vault, _) = create(dir.path());
    let deleted_at = SystemTime::UNIX_EPOCH + 20_000 * DAY;
    let mut contents = all_deleted(&vault, deleted_at);
    let id = contents.hosts[0].id;
    let entry = contents.known_hosts[0].clone();
    let over = |jump_host| KnownHost {
        jump_host,
        ..entry.clone()
    };
    let itself = KnownHost {
        address: contents.hosts[0].address.clone(),
        port: contents.hosts[0].port,
        ..over(None)
    };
    let others = [over(None), over(Some(HostId::random())), itself];
    contents.known_hosts = others.to_vec();
    contents.known_hosts.insert(1, over(Some(id)));
    contents.known_hosts.push(KnownHost {
        port: 22,
        ..over(Some(id))
    });

    let mut purged = contents.clone();
    purged.purge_host(id);
    assert!(purged.known_hosts == others);

    contents.purge_expired(deleted_at + 30 * DAY);
    assert_eq!(contents.known_hosts.len(), 5);
    contents.purge_expired(deleted_at + 31 * DAY);
    assert!(contents.known_hosts == others);
}

#[test]
fn the_trash_keeps_everything_for_30_days() {
    let dir = tempfile::tempdir().unwrap();
    let (mut vault, _) = create(dir.path());
    let deleted_at = SystemTime::UNIX_EPOCH + 20_000 * DAY;
    let mut deleted = all_deleted(&vault, deleted_at);
    // Not in the Trash, and a user of what is purged.
    deleted.hosts[0].deleted_at = None;
    vault
        .change(|contents| *contents = deleted.clone())
        .unwrap();

    for time in [Duration::ZERO, 29 * DAY, 30 * DAY] {
        vault
            .change(|contents| contents.purge_expired(deleted_at + time))
            .unwrap();
        assert!(vault.contents() == &deleted, "{time:?}");
    }

    vault
        .change(|contents| contents.purge_expired(deleted_at + 31 * DAY))
        .unwrap();
    drop(vault);
    let vault = Vault::unlock(dir.path(), &password(PASSWORD)).unwrap();
    let contents = vault.contents();
    assert!(contents.identities.is_empty() && contents.keys.is_empty());
    assert!(contents.workspaces == deleted.workspaces[1..]);
    assert!(contents.port_forwards == deleted.port_forwards[1..]);
    assert!(contents.snippets == deleted.snippets[1..]);
    let [host] = contents.hosts.as_slice() else {
        panic!("{} hosts", contents.hosts.len());
    };
    assert_eq!(host.id, deleted.hosts[0].id);
    assert_eq!(contents.login(host).unwrap().user, "bosun");
    assert!(host.forwarded_keys.is_empty());
}

#[test]
fn a_clock_that_is_wrong_for_a_while_purges_nothing_too_early() {
    let dir = tempfile::tempdir().unwrap();
    let (vault, _) = create(dir.path());
    let deleted_at = SystemTime::UNIX_EPOCH + 20_000 * DAY;
    let mut contents = all_deleted(&vault, deleted_at);
    let before = contents.clone();

    contents.purge_expired(deleted_at - 400 * DAY);
    assert!(contents == before, "with the clock set back");
    contents.purge_expired(deleted_at + 29 * DAY);
    assert!(contents == before, "with the right clock again");

    contents.purge_expired(deleted_at + 31 * DAY);
    assert!(contents.hosts.is_empty());
    assert!(contents.identities.is_empty());
    assert!(contents.keys.is_empty());
}

#[test]
fn a_workspace_goes_with_its_last_host() {
    let dir = tempfile::tempdir().unwrap();
    let (vault, _) = create(dir.path());
    let mut contents = support::contents(&vault);
    let host = contents.hosts[0].id;
    contents.workspaces[0].layout = Layout::Terminal(SavedTerminal::Host(host));
    let mut expected = contents.clone();
    contents.purge_host(host);
    expected.workspaces.remove(0);
    assert!(contents.workspaces == expected.workspaces);
}

#[test]
fn counts_the_days_that_are_left() {
    let deleted_at = SystemTime::UNIX_EPOCH + 20_000 * DAY;
    let second = Duration::from_secs(1);
    let left = |now| days_left_in_trash(deleted_at, now);
    assert_eq!(left(deleted_at), 30);
    assert_eq!(left(deleted_at + second), 30);
    assert_eq!(left(deleted_at + DAY), 29);
    assert_eq!(left(deleted_at + 30 * DAY - second), 1);
    assert_eq!(left(deleted_at + 30 * DAY), 0);
    assert_eq!(left(deleted_at + 400 * DAY), 0);
    // The clock was set back since then.
    assert_eq!(left(deleted_at - 400 * DAY), 30);
}
