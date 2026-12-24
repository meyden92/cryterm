//! A new device gets the key of the Vault, and a removed one learns of it, with
//! only a Sync Server in between that may do as it likes.

mod support;

use std::path::Path;

use cryterm_sync_protocol::{Blob, DeviceId, RemovalNotice};
use cryterm_vault::{
    ApprovalError, Approver, DeviceKeys, JoinedKey, Newcomer, RecoveryCode, Removal, RemovalKind,
    Vault, VaultError, VaultKey,
};
use support::{create, join_sync, time};

const NAME: &str = "computer in the harbor";

fn synced(dir: &Path) -> Vault {
    let join = join_sync("first computer");
    Vault::create_synced(dir, join, &RecoveryCode::random()).unwrap()
}

/// An approval in which the server may replace each message, which it gets with
/// its number. Returns all five as they were sent.
fn approve(
    vault: &Vault,
    keys: &DeviceKeys,
    mut server: impl FnMut(u8, Blob) -> Blob,
) -> Result<(JoinedKey, Vec<Blob>), ApprovalError> {
    let mut sent = Vec::new();
    let mut pass_on = |message: Blob| {
        sent.push(message.clone());
        server(sent.len() as u8, message)
    };
    let (newcomer, message) = Newcomer::start(keys.id, &keys.private_key, NAME);
    let (approver, message) = Approver::start(vault, keys.id, &pass_on(message))?;
    let (newcomer, message) = newcomer.commitment(&pass_on(message))?;
    let (approver, message) = approver.nonce(&pass_on(message))?;
    let newcomer = newcomer.reveal(&pass_on(message))?;
    assert_eq!(approver.device_name(), NAME);
    assert_eq!(newcomer.vault_id(), vault.id());
    assert!(newcomer.number() == approver.number());
    let message = approver.confirm(vault)?;
    let joined = newcomer.confirm().finish(&pass_on(message))?;
    Ok((joined, sent))
}

#[test]
fn two_honest_devices_show_the_same_number_and_share_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let vault = synced(dir.path());
    let keys = DeviceKeys::random();
    let (joined, sent) = approve(&vault, &keys, |_, message| message).unwrap();
    let upload = vault.new_upload().unwrap();
    assert_eq!(joined.vault_id, vault.id());
    assert_eq!(joined.generation, upload.generation);
    assert_eq!(joined.key.as_bytes(), vault.key().as_bytes());

    for text in [NAME.as_bytes(), vault.key().as_bytes()] {
        for message in &sent {
            let found = message.0.windows(text.len()).any(|part| part == text);
            assert!(!found, "the server learns something");
        }
    }
    let numbers: Vec<_> = sent.iter().map(|message| message.0[0]).collect();
    assert_eq!(numbers, [1, 2, 3, 4, 5]);
}

#[test]
fn the_name_of_a_new_device_leaves_room_for_the_number() {
    let dir = tempfile::tempdir().unwrap();
    let vault = synced(dir.path());
    let keys = DeviceKeys::random();
    let name = format!("computer\n\n{}", "x".repeat(1000));
    let (newcomer, message) = Newcomer::start(keys.id, &keys.private_key, &name);
    let (approver, message) = Approver::start(&vault, keys.id, &message).unwrap();
    let (_, message) = newcomer.commitment(&message).unwrap();
    let (approver, _) = approver.nonce(&message).unwrap();
    assert_eq!(
        approver.device_name(),
        format!("computer{}", "x".repeat(56))
    );
}

#[test]
fn whoever_puts_itself_in_between_changes_the_numbers() {
    let dir = tempfile::tempdir().unwrap();
    let vault = synced(&dir.path().join("own"));
    let keys = DeviceKeys::random();
    let evil_vault = synced(&dir.path().join("evil"));
    let evil_keys = DeviceKeys::random();

    let (newcomer, message) = Newcomer::start(keys.id, &keys.private_key, NAME);
    let (evil_approver, message) = Approver::start(&evil_vault, keys.id, &message).unwrap();
    let (newcomer, message) = newcomer.commitment(&message).unwrap();
    let (evil_approver, message) = evil_approver.nonce(&message).unwrap();
    let newcomer = newcomer.reveal(&message).unwrap();

    let (evil_newcomer, message) = Newcomer::start(keys.id, &evil_keys.private_key, NAME);
    let (approver, message) = Approver::start(&vault, keys.id, &message).unwrap();
    let (evil_newcomer, message) = evil_newcomer.commitment(&message).unwrap();
    let (approver, message) = approver.nonce(&message).unwrap();
    let evil_newcomer = evil_newcomer.reveal(&message).unwrap();

    // Each time, they are the same only by a chance of one in a million.
    assert!(newcomer.number() != approver.number());
    assert!(newcomer.number() == evil_approver.number());
    assert!(approver.number() == evil_newcomer.number());
    // Even a user who confirms anyway does not mix up the two.
    let message = approver.confirm(&vault).unwrap();
    let result = newcomer.confirm().finish(&message);
    assert_eq!(result.err(), Some(ApprovalError::Tampered));
}

/// Otherwise the server could try out what it sends until the numbers of both
/// devices are the same.
#[test]
fn the_number_depends_on_what_the_new_device_adds() {
    let dir = tempfile::tempdir().unwrap();
    let vault = synced(dir.path());
    let keys = DeviceKeys::random();
    let start = || Newcomer::start(keys.id, &keys.private_key, NAME);
    let ((one, message), (other, same_message)) = (start(), start());
    assert!(message == same_message);
    let (approver, second) = Approver::start(&vault, keys.id, &message).unwrap();
    let (one, message) = one.commitment(&second).unwrap();
    let (other, _) = other.commitment(&second).unwrap();
    let (_, fourth) = approver.nonce(&message).unwrap();
    let number = one.reveal(&fourth).unwrap().number();
    assert!(number != other.reveal(&fourth).unwrap().number());
}

/// Anybody can work out what is exchanged with such a key.
#[test]
fn a_key_without_a_secret_ends_the_approval() {
    let dir = tempfile::tempdir().unwrap();
    let vault = synced(dir.path());
    let keys = DeviceKeys::random();
    let one = [&[1][..], &[0; 31]].concat();
    for unusable in [vec![0; 32], one] {
        for (number, position) in [(1, 1), (2, 33)] {
            let result = approve(&vault, &keys, |sent, mut message| {
                if sent == number {
                    message.0[position..position + 32].copy_from_slice(&unusable);
                }
                message
            });
            assert_eq!(result.err(), Some(ApprovalError::Tampered), "{number}");
        }
        let (newcomer, _) = Newcomer::start(keys.id, &keys.private_key, NAME);
        // The new device notices it before the server has to reveal anything.
        let message = [&[2][..], &[0; 32], &unusable, &[3; 16], &[4; 16]].concat();
        let result = newcomer.commitment(&Blob(message));
        assert_eq!(result.err(), Some(ApprovalError::Tampered));
    }
}

#[test]
fn any_changed_message_ends_the_approval() {
    let dir = tempfile::tempdir().unwrap();
    let vault = synced(dir.path());
    let keys = DeviceKeys::random();
    let (_, sent) = approve(&vault, &keys, |_, message| message).unwrap();
    for (changed, message) in (1..).zip(&sent) {
        let error = |change: &dyn Fn(&mut Vec<u8>)| {
            let server = |number, mut message: Blob| {
                if number == changed {
                    change(&mut message.0);
                }
                message
            };
            approve(&vault, &keys, server).err()
        };
        let length = message.0.len();
        assert_eq!(
            error(&|message| message[0] ^= 1),
            Some(ApprovalError::OutOfOrder)
        );
        let tampered = Some(ApprovalError::Tampered);
        for position in 1..length {
            // X25519 ignores the highest bit of a public key.
            let result = error(&|message| message[position] ^= 0x80);
            assert_eq!(result, tampered, "message {changed}, byte {position}");
        }
        for length in [0, 1, 2, length - 1] {
            let result = error(&|message| message.truncate(length));
            assert_eq!(result, tampered, "message {changed}, {length} bytes");
        }
        assert_eq!(error(&|message| message.push(0)), tampered, "{changed}");
    }
}

#[test]
fn a_message_from_elsewhere_ends_the_approval() {
    let dir = tempfile::tempdir().unwrap();
    let vault = synced(dir.path());
    let keys = DeviceKeys::random();
    let (_, earlier) = approve(&vault, &keys, |_, message| message).unwrap();
    // The first one is always the same.
    for replaced in 2..=5 {
        let server = |number, message| match number == replaced {
            true => earlier[usize::from(number) - 1].clone(),
            false => message,
        };
        let error = approve(&vault, &keys, server).err();
        assert_eq!(error, Some(ApprovalError::Tampered), "message {replaced}");
    }
    for (replaced, other) in [(1, 2), (2, 1), (3, 2), (4, 3), (5, 3)] {
        let server = |number, message| match number == replaced {
            true => earlier[other - 1].clone(),
            false => message,
        };
        let error = approve(&vault, &keys, server).err();
        assert_eq!(error, Some(ApprovalError::OutOfOrder), "message {replaced}");
    }

    // The server says that another device waits.
    let (_, message) = Newcomer::start(keys.id, &keys.private_key, NAME);
    let error = Approver::start(&vault, DeviceId([1; 16]), &message).err();
    assert_eq!(error, Some(ApprovalError::Tampered));
}

#[test]
fn only_the_open_synced_vault_gives_its_key() {
    let dir = tempfile::tempdir().unwrap();
    let vault = synced(&dir.path().join("synced"));
    let (unsynced, _) = create(&dir.path().join("unsynced"));
    let other = synced(&dir.path().join("other"));
    let keys = DeviceKeys::random();
    let locked = Some(ApprovalError::Locked);

    let (_, message) = Newcomer::start(keys.id, &keys.private_key, NAME);
    let error = Approver::start(&unsynced, keys.id, &message).err();
    assert_eq!(error, locked);

    let compared = || {
        let (newcomer, message) = Newcomer::start(keys.id, &keys.private_key, NAME);
        let (approver, message) = Approver::start(&vault, keys.id, &message).unwrap();
        let (_, message) = newcomer.commitment(&message).unwrap();
        approver.nonce(&message).unwrap().0
    };
    for vault in [&unsynced, &other] {
        assert_eq!(compared().confirm(vault).err(), locked);
    }
    let approver = compared();
    let key = VaultKey::from_bytes(vault.key().as_bytes());
    drop(vault);
    let vault = Vault::unlock_with_key(&dir.path().join("synced"), &key).unwrap();
    approver.confirm(&vault).unwrap();
}

#[test]
fn only_a_known_device_that_is_still_there_can_remove_another() {
    let dir = tempfile::tempdir().unwrap();
    let mut first = synced(&dir.path().join("first"));
    let join = join_sync("second computer");
    let (joined, _) = approve(&first, &join.keys, |_, message| message).unwrap();
    let (id, public_key) = (join.keys.id, join.keys.private_key.public_key());
    let folder = dir.path().join("second");
    let mut second = Vault::create_joined(&folder, join, joined).unwrap();
    let sender = first.contents().devices[0].clone();
    let own = second.contents().devices[0].clone();
    assert_eq!(own.id, id);

    let missing = first.removal_notice(id).err();
    assert_eq!(missing, Some(VaultError::Missing));
    first
        .change(|contents| {
            contents.devices.push(own.clone());
            let mut other = own.clone();
            other.id = DeviceId([1; 16]);
            contents.devices.push(other);
        })
        .unwrap();
    let notice = first.removal_notice(id).unwrap();
    assert_eq!(notice.sender, sender.id);

    assert!(!second.accepts_removal(&notice), "an unknown device");
    second
        .change(|contents| contents.devices.push(sender.clone()))
        .unwrap();
    assert!(second.accepts_removal(&notice));
    assert!(!first.accepts_removal(&notice), "the sender itself");

    let for_other = first.removal_notice(DeviceId([1; 16])).unwrap();
    assert!(!second.accepts_removal(&for_other), "for another device");
    let passed_off = RemovalNotice {
        sender: id,
        ..notice.clone()
    };
    assert!(!second.accepts_removal(&passed_off), "another sender");
    for position in 0..notice.sealed.0.len() {
        let mut changed = notice.clone();
        changed.sealed.0[position] ^= 1;
        assert!(!second.accepts_removal(&changed), "byte {position}");
    }
    // Something else that the same device has sealed for this one.
    let sync = first.contents().sync.as_ref().unwrap();
    let sealed = sync
        .private_key
        .seal_to(&public_key, "else", &id.0)
        .unwrap();
    let other_purpose = RemovalNotice {
        sender: sender.id,
        sealed,
    };
    assert!(!second.accepts_removal(&other_purpose));

    for kind in [RemovalKind::Removed, RemovalKind::Lost] {
        second
            .change(|contents| {
                contents.devices[1].removed = Some(Removal { at: time(1), kind });
            })
            .unwrap();
        assert!(!second.accepts_removal(&notice), "{kind:?}");
    }

    let (unsynced, _) = create(&dir.path().join("unsynced"));
    assert_eq!(
        unsynced.removal_notice(id).err(),
        Some(VaultError::WrongKind)
    );
    assert!(!unsynced.accepts_removal(&notice));
}
