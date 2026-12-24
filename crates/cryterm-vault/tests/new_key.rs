//! A new key for a synced Vault, and how the other devices get it.

mod support;

use std::{mem, path::Path};

use cryterm_sync_protocol::{
    Blob, KeyChange, KeyGeneration, KeyWrap, NewVault, StateId, StoredVault, UnlockSecret,
};
use cryterm_vault::{
    Backup, Contents, DeviceId, EntryValue, HostValue, JoinedKey, KdfCost, OlderState, Protection,
    RecoveryCode, RemovalKind, SealedError, Vault, VaultError, VaultKey,
};
use support::{create, fill_with_sync, join_sync};

struct Device {
    vault: Vault,
    secret: UnlockSecret,
}

impl Device {
    fn id(&self) -> DeviceId {
        id(&self.vault)
    }

    fn change(&mut self, change: impl FnOnce(&mut Contents)) {
        self.vault.change(change).unwrap();
    }

    fn reports_lost(&mut self, device: DeviceId) {
        self.change(|contents| contents.mark_removed(device, RemovalKind::Lost));
    }

    /// `None` if it has nothing to change.
    fn new_key(&mut self) -> Option<KeyChange> {
        self.vault.prepare_key_change(None).unwrap()
    }

    fn key_changed(&mut self, change: &KeyChange, state: u8) {
        let state = StateId([state; 16]);
        self.vault.key_changed(change.generation, state).unwrap();
    }

    fn take_over(&mut self, stored: &StoredVault) -> Result<Option<OlderState>, SealedError> {
        self.vault.take_over(stored).unwrap()
    }
}

fn id(vault: &Vault) -> DeviceId {
    match vault.protection() {
        Protection::SignIn { device, .. } => device,
        Protection::Password => panic!("the vault is synced"),
    }
}

fn uploaded(upload: NewVault) -> StoredVault {
    StoredVault {
        state: StateId([1; 16]),
        vault_id: upload.vault_id,
        generation: upload.generation,
        sealed: upload.sealed,
        wrap: None,
    }
}

/// What the Sync Server then has for this device.
fn accepted(change: &KeyChange, state: u8, vault: &Vault) -> StoredVault {
    let mut wraps = change.wraps.iter();
    let wrap = wraps.find(|(device, _)| *device == id(vault));
    StoredVault {
        state: StateId([state; 16]),
        vault_id: vault.id(),
        generation: change.generation,
        sealed: change.sealed.clone(),
        wrap: wrap.map(|(_, wrap)| wrap.clone()),
    }
}

/// So many devices have the same Vault, whose first one has something in every field.
fn devices<const N: usize>(dir: &Path) -> ([Device; N], RecoveryCode, StoredVault) {
    let (mut first, _) = create(&dir.join("0"));
    fill_with_sync(&mut first);
    let (code, join) = (RecoveryCode::random(), join_sync("device 0"));
    let secret = join.keys.unlock_secret.clone();
    first.enable_sync(join, &code).unwrap();
    let mut stored = uploaded(first.prepare_upload().unwrap());
    let mut devices = vec![Device {
        vault: first,
        secret,
    }];
    assert_eq!(devices[0].take_over(&stored), Ok(None));
    for number in 1..N {
        let join = join_sync(&format!("device {number}"));
        let secret = join.keys.unlock_secret.clone();
        let first = &devices[0].vault;
        let joined = JoinedKey {
            vault_id: first.id(),
            generation: first.generation().unwrap(),
            key: VaultKey::from_bytes(first.key().as_bytes()),
        };
        let vault = Vault::create_joined(&dir.join(number.to_string()), join, joined);
        let mut device = Device {
            vault: vault.unwrap(),
            secret,
        };
        assert_eq!(device.take_over(&stored), Ok(None));
        let push = device.vault.prepare_push(None).unwrap().unwrap();
        stored.state = StateId([number as u8 + 1; 16]);
        stored.sealed = push.sealed;
        device.vault.pushed(stored.state).unwrap();
        devices.push(device);
    }
    for device in &mut devices {
        assert_eq!(device.take_over(&stored), Ok(None));
    }
    let Ok(devices) = devices.try_into() else {
        panic!("there are as many as asked for");
    };
    (devices, code, stored)
}

/// Another device that has this key has let it in once more.
fn joins_again(device: &mut Device, generation: KeyGeneration, key: &VaultKey) {
    let vault = &mut device.vault;
    let join = vault.contents().join_again(&vault.protection()).unwrap();
    let joined = JoinedKey {
        vault_id: vault.id(),
        generation,
        key: VaultKey::from_bytes(key.as_bytes()),
    };
    vault.join_sync(join, joined).unwrap();
}

fn port(vault: &Vault) -> u16 {
    vault.contents().hosts[0].port
}

/// Every secret in the Vault is sealed with the key it has now.
fn assert_secrets_open(vault: &Vault) {
    support::passwords_beside_the_entries(vault);
    for key in &vault.contents().keys {
        vault.private_key(key.id).unwrap();
    }
}

fn lost(vault: &Vault) -> Vec<DeviceId> {
    let is_lost = |kind| kind == RemovalKind::Lost;
    let devices = vault.contents().devices.iter();
    let lost = devices.filter(|device| device.removed.is_some_and(|it| is_lost(it.kind)));
    lost.map(|device| device.id).collect()
}

#[test]
fn a_new_key_reaches_every_device_but_the_lost_one() {
    let dir = tempfile::tempdir().unwrap();
    let ([mut own, mut other, mut thief], old_code, _) = devices(dir.path());
    assert!(own.new_key().is_none());
    let old_key = own.vault.key().clone();
    other.change(|contents| contents.hosts[0].port = 2022);

    own.reports_lost(thief.id());
    let change = own.new_key().unwrap();
    let removed: Vec<_> = change.removed.iter().map(|(device, _)| *device).collect();
    assert!(removed.contains(&thief.id()));
    own.key_changed(&change, 9);
    let new_code = own.vault.contents().unconfirmed_recovery_code.clone();
    let new_code = new_code.unwrap();
    assert!(own.new_key().is_none());

    let stored = accepted(&change, 9, &thief.vault);
    assert!(stored.wrap.is_none());
    assert_eq!(thief.take_over(&stored), Err(SealedError::OtherKey));
    let mut with_old_number = stored.clone();
    with_old_number.generation = thief.vault.generation().unwrap();
    let error = thief.vault.open_shared(&with_old_number).unwrap_err();
    assert_eq!(error, SealedError::Damaged);

    let stored = accepted(&change, 9, &other.vault);
    assert_eq!(other.take_over(&stored), Ok(None));
    assert!(other.vault.contents().unconfirmed_recovery_code.is_none());
    assert_eq!(port(&other.vault), 2022);
    assert_eq!(lost(&own.vault), lost(&other.vault));
    let folders = [dir.path().join("0"), dir.path().join("1")];
    for (Device { vault, secret }, folder) in [own, other].into_iter().zip(&folders) {
        assert_secrets_open(&vault);
        assert_ne!(vault.key().as_bytes(), old_key.as_bytes());
        assert_eq!(vault.generation(), Some(change.generation));
        let contents = vault.contents().clone();
        drop(vault);
        let wrong = |opened: Result<Vault, VaultError>| {
            assert_eq!(opened.unwrap_err(), VaultError::WrongSecret);
        };
        wrong(Vault::unlock_with_recovery_code(folder, &old_code));
        wrong(Vault::unlock_with_key(folder, &old_key));
        let vault = Vault::unlock_with_recovery_code(folder, &new_code).unwrap();
        assert_eq!(*vault.contents(), contents);
        drop(vault);
        Vault::unlock_with_secret(folder, &secret).unwrap();
    }
}

/// The app of whoever has it is a changed one. The others give a device that is marked as lost
/// no access any more, but it still knows the key.
#[test]
fn a_device_that_reports_itself_as_lost_costs_a_new_key_too() {
    for (is_reported, has_made_the_key) in [(false, false), (true, false), (false, true)] {
        let dir = tempfile::tempdir().unwrap();
        let ([mut own, mut other, mut thief], _, stored) = devices(dir.path());
        if is_reported {
            own.reports_lost(thief.id());
        }
        thief.reports_lost(thief.id());
        let forged = if has_made_the_key {
            accepted(&thief.new_key().unwrap(), 8, &own.vault)
        } else {
            StoredVault {
                state: StateId([8; 16]),
                sealed: thief.vault.prepare_push(None).unwrap().unwrap().sealed,
                ..stored
            }
        };
        assert_eq!(own.take_over(&forged), Ok(None));

        let change = own.new_key().unwrap();
        assert!(change.generation.number > forged.generation.number);
        assert!(accepted(&change, 9, &thief.vault).wrap.is_none());
        own.key_changed(&change, 9);
        assert_eq!(own.vault.generation(), Some(change.generation));
        assert!(own.vault.contents().unconfirmed_recovery_code.is_some());
        let stored = accepted(&change, 9, &other.vault);
        assert_eq!(other.take_over(&stored), Ok(None));
        for device in [&mut own, &mut other] {
            assert!(lost(&device.vault).contains(&thief.id()));
            assert!(device.new_key().is_none());
        }
    }
}

/// It got the key that somebody else has made, and whoever takes that over only later finds it
/// among the lost ones already.
#[test]
fn a_loss_after_the_new_key_costs_another_one() {
    let dir = tempfile::tempdir().unwrap();
    let ([mut own, mut other, mut thief], _, _) = devices(dir.path());
    own.vault.request_new_key().unwrap();
    // The answer to this gets lost.
    let change = own.new_key().unwrap();
    let stored = accepted(&change, 8, &thief.vault);
    assert_eq!(thief.take_over(&stored), Ok(None));
    thief.reports_lost(thief.id());
    let sealed = thief.vault.prepare_push(None).unwrap().unwrap().sealed;
    for device in [&mut own, &mut other] {
        let forged = StoredVault {
            sealed: sealed.clone(),
            ..accepted(&change, 9, &device.vault)
        };
        assert_eq!(device.take_over(&forged), Ok(None));
        let next = device.new_key().unwrap();
        assert!(next.generation.number > change.generation.number);
    }
}

/// The next state, in which every device has the public key of this one.
fn with_the_key_of(thief: &mut Device, stored: StoredVault) -> StoredVault {
    let id = thief.id();
    thief.change(|contents| {
        let mut devices = contents.devices.iter();
        let its_key = devices.find(|it| it.id == id).unwrap().public_key;
        for device in &mut contents.devices {
            device.public_key = its_key;
        }
    });
    let forged = StoredVault {
        state: StateId([8; 16]),
        sealed: thief.vault.prepare_push(None).unwrap().unwrap().sealed,
        ..stored
    };
    thief.vault.pushed(forged.state).unwrap();
    forged
}

#[test]
fn a_device_cannot_take_the_place_of_another_one() {
    for has_changed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let ([mut own, mut other, mut thief], _, stored) = devices(dir.path());
        let (own_id, thief_id) = (own.id(), thief.id());
        thief.vault.request_new_key().unwrap();
        let mut made_by_thief = accepted(&thief.new_key().unwrap(), 9, &own.vault);
        made_by_thief.wrap.as_mut().unwrap().sender = own_id;
        let forged = with_the_key_of(&mut thief, stored);
        if has_changed {
            own.change(|contents| contents.hosts[0].port = 2022);
        }
        assert_eq!(own.take_over(&forged), Ok(None));

        // Neither as the one who has made a key.
        assert_eq!(own.take_over(&made_by_thief), Err(SealedError::OtherKey));

        // Nor as one who gets it.
        own.reports_lost(thief_id);
        let change = own.new_key().unwrap();
        let stored = accepted(&change, 9, &other.vault);
        assert_eq!(other.take_over(&stored), Ok(None));
    }
}

/// Without its record, a device would seem to have joined again, which may well read of losses
/// that it did not know.
#[test]
fn a_state_without_a_recovery_code_is_damaged() {
    for has_new_key in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let ([mut own, mut thief], _, mut stored) = devices(dir.path());
        if has_new_key {
            thief.vault.request_new_key().unwrap();
            let change = thief.new_key().unwrap();
            thief.key_changed(&change, 8);
            stored = accepted(&change, 8, &own.vault);
        }
        thief.change(|contents| contents.recovery = None);
        stored.state = StateId([9; 16]);
        stored.sealed = thief.vault.prepare_push(None).unwrap().unwrap().sealed;
        let before = own.vault.contents().clone();
        assert_eq!(own.take_over(&stored), Err(SealedError::Damaged));
        assert_eq!(*own.vault.contents(), before);
    }
}

/// Otherwise the user could not report it any more.
#[test]
fn a_device_cannot_take_itself_off_the_list() {
    for has_changed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let ([mut own, mut thief], _, stored) = devices(dir.path());
        let id = thief.id();
        thief.change(|contents| {
            contents.devices.retain(|device| device.id != id);
            // Otherwise it would count as an older state.
            contents.devices.last_mut().unwrap().pushes += 1;
        });
        let forged = StoredVault {
            state: StateId([8; 16]),
            sealed: thief.vault.prepare_push(None).unwrap().unwrap().sealed,
            ..stored
        };
        if has_changed {
            own.change(|contents| contents.hosts[0].port = 2022);
        }
        assert_eq!(own.take_over(&forged), Ok(None));
        own.reports_lost(id);
        assert!(lost(&own.vault).contains(&id));
        assert!(own.new_key().is_some());
    }
}

/// One entry could be the lost one, and the other one get the new key.
#[test]
fn a_state_with_a_device_listed_twice_is_damaged() {
    let dir = tempfile::tempdir().unwrap();
    let ([mut own, mut thief], _, stored) = devices(dir.path());
    thief.change(|contents| {
        let again = contents.devices.last().unwrap().clone();
        contents.devices.push(again);
    });
    let forged = StoredVault {
        state: StateId([8; 16]),
        sealed: thief.vault.prepare_push(None).unwrap().unwrap().sealed,
        ..stored
    };
    assert_eq!(own.take_over(&forged), Err(SealedError::Damaged));
}

/// After the last number, there would be no next key, or no newer state.
#[test]
fn a_lost_device_cannot_use_up_the_numbers() {
    let dir = tempfile::tempdir().unwrap();
    let ([mut own, mut thief, other], _, stored) = devices(dir.path());
    let result = |is_accepted| match is_accepted {
        true => Ok(None),
        false => Err(SealedError::Damaged),
    };
    // Every device has sent only a few times.
    for (id, pushes, is_accepted) in [
        (own.id(), u64::MAX, false),
        (other.id(), 1 << 40, false),
        (other.id(), 1_000_000, true),
    ] {
        let sealed = with_pushes(&mut thief, id, pushes);
        let state = StateId([8; 16]);
        let forged = StoredVault {
            state,
            sealed,
            ..stored.clone()
        };
        assert_eq!(own.take_over(&forged), result(is_accepted));
    }

    let number = own.vault.generation().unwrap().number;
    for (new_keys, is_accepted) in [(u32::MAX - number, false), (100_000, false), (10_000, true)] {
        thief.vault.request_new_key().unwrap();
        thief.change(|contents| {
            let pending = contents.sync.as_mut().unwrap().pending_key.as_mut();
            pending.unwrap().generation.number = number + new_keys - 1;
        });
        let forged = accepted(&thief.new_key().unwrap(), 9, &own.vault);
        assert_eq!(forged.generation.number, number + new_keys);
        assert_eq!(own.take_over(&forged), result(is_accepted));
    }
}

/// The server then has the lower count, but the devices still know the higher one.
#[test]
fn a_lost_device_cannot_part_the_others_with_a_lower_count() {
    let dir = tempfile::tempdir().unwrap();
    let ([mut own, mut thief, mut other], _, stored) = devices(dir.path());
    let id = own.id();
    let devices = &own.vault.contents().devices;
    let known = devices.iter().find(|it| it.id == id).unwrap().pushes;
    let arrives = |sealed, state| StoredVault {
        state: StateId([state; 16]),
        sealed,
        ..stored.clone()
    };
    for (state, pushes) in [(7, known + (1 << 32)), (8, 0)] {
        let forged = arrives(with_pushes(&mut thief, id, pushes), state);
        assert_eq!(own.take_over(&forged), Ok(None));
        assert_eq!(other.take_over(&forged), Ok(None));
    }
    let push = other.vault.prepare_push(None).unwrap().unwrap();
    assert_eq!(own.take_over(&arrives(push.sealed, 9)), Ok(None));
}

/// It has nothing to compare with, and nobody else might be left to let it in.
#[test]
fn a_new_device_takes_high_numbers_as_they_are() {
    let dir = tempfile::tempdir().unwrap();
    let ([mut own, other], _, mut stored) = devices(dir.path());
    stored.sealed = with_pushes(&mut own, other.id(), 1 << 40);
    let joined = JoinedKey {
        vault_id: own.vault.id(),
        generation: own.vault.generation().unwrap(),
        key: VaultKey::from_bytes(own.vault.key().as_bytes()),
    };
    let join = join_sync("new device");
    let mut vault = Vault::create_joined(&dir.path().join("new"), join, joined).unwrap();
    assert_eq!(vault.take_over(&stored).unwrap(), Ok(None));
}

/// What the device sends while a changed app has another count there.
fn with_pushes(device: &mut Device, id: DeviceId, pushes: u64) -> Blob {
    let previous = replace_pushes(device, id, pushes);
    let push = device.vault.prepare_push(None).unwrap().unwrap();
    replace_pushes(device, id, previous);
    push.sealed
}

fn replace_pushes(device: &mut Device, id: DeviceId, pushes: u64) -> u64 {
    let mut previous = 0;
    device.change(|contents| {
        let mut devices = contents.devices.iter_mut();
        let known = devices.find(|it| it.id == id).unwrap();
        previous = mem::replace(&mut known.pushes, pushes);
    });
    previous
}

/// It has never seen the genuine keys.
#[test]
fn a_new_device_gives_nothing_to_whoever_poses_as_another_one() {
    let dir = tempfile::tempdir().unwrap();
    let ([mut own, mut thief], _, stored) = devices(dir.path());
    let forged = with_the_key_of(&mut thief, stored);
    let join = join_sync("new device");
    let secret = join.keys.unlock_secret.clone();
    let joined = JoinedKey {
        vault_id: own.vault.id(),
        generation: own.vault.generation().unwrap(),
        key: VaultKey::from_bytes(own.vault.key().as_bytes()),
    };
    let vault = Vault::create_joined(&dir.path().join("new"), join, joined).unwrap();
    let mut new = Device { vault, secret };
    assert_eq!(new.take_over(&forged), Ok(None));
    new.vault.request_new_key().unwrap();
    let gets_the_key = |change: &KeyChange, id| change.wraps.iter().any(|(to, _)| *to == id);
    assert!(!gets_the_key(&new.new_key().unwrap(), own.id()));

    let itself = new.vault.contents().devices.iter();
    let itself = itself.clone().find(|it| it.id == new.id()).unwrap().clone();
    thief.change(|contents| contents.devices.push(itself));
    let mut notice = thief.vault.removal_notice(new.id()).unwrap();
    assert!(new.vault.accepts_removal(&notice));
    notice.sender = own.id();
    assert!(!new.vault.accepts_removal(&notice));
    thief.vault.request_new_key().unwrap();
    let mut made_by_thief = accepted(&thief.new_key().unwrap(), 9, &new.vault);
    made_by_thief.wrap.as_mut().unwrap().sender = own.id();
    assert_eq!(new.take_over(&made_by_thief), Err(SealedError::OtherKey));

    // The others put it right.
    assert_eq!(own.take_over(&forged), Ok(None));
    own.vault.request_new_key().unwrap();
    let change = own.new_key().unwrap();
    own.key_changed(&change, 9);
    joins_again(&mut new, change.generation, own.vault.key());
    let mut stored = accepted(&change, 9, &new.vault);
    stored.wrap = None;
    assert_eq!(new.take_over(&stored), Ok(None));
    assert!(gets_the_key(&new.new_key().unwrap(), own.id()));
}

/// The Recovery Code that the user has just written down would be of no use any more.
#[test]
fn whoever_joins_again_after_a_loss_makes_no_other_key() {
    let dir = tempfile::tempdir().unwrap();
    let ([mut own, mut away, thief], _, _) = devices(dir.path());
    own.reports_lost(thief.id());
    let change = own.new_key().unwrap();
    own.key_changed(&change, 9);
    joins_again(&mut away, change.generation, own.vault.key());
    let mut stored = accepted(&change, 9, &away.vault);
    // The server does not know of that one any more.
    stored.wrap = None;
    assert_eq!(away.take_over(&stored), Ok(None));
    assert!(lost(&away.vault).contains(&thief.id()));
    assert!(away.new_key().is_none());
}

#[test]
fn the_new_key_applies_only_once_the_server_has_it() {
    let dir = tempfile::tempdir().unwrap();
    let ([mut own, mut other], old_code, stored) = devices(dir.path());
    let folder = dir.path().join("0");
    own.vault.request_new_key().unwrap();
    let first = own.new_key().unwrap();
    assert_eq!(own.vault.generation(), Some(stored.generation));

    // The app has crashed before the server got it.
    let Device { vault, secret } = own;
    drop(vault);
    let vault = Vault::unlock_with_recovery_code(&folder, &old_code).unwrap();
    assert!(vault.contents().unconfirmed_recovery_code.is_none());
    let mut own = Device { vault, secret };
    other.change(|contents| contents.hosts[0].port = 2022);
    let push = other.vault.prepare_push(None).unwrap().unwrap();
    let elsewhere = StoredVault {
        state: StateId([8; 16]),
        sealed: push.sealed,
        ..stored
    };
    assert_eq!(own.take_over(&elsewhere), Ok(None));
    // Somebody may have learned the first one.
    let second = own.new_key().unwrap();
    assert_ne!(second.generation, first.generation);
    assert_eq!(second.expected, elsewhere.state);

    // This time only the answer was lost.
    assert_eq!(own.take_over(&accepted(&second, 9, &own.vault)), Ok(None));
    assert_eq!(own.vault.generation(), Some(second.generation));
    assert_eq!(port(&own.vault), 2022);
    assert_secrets_open(&own.vault);
    assert!(own.new_key().is_none());
    assert_eq!(own.vault.prepare_push(None), Ok(None));
    let code = own.vault.contents().unconfirmed_recovery_code.clone();
    drop(own);
    Vault::unlock_with_recovery_code(&folder, &code.unwrap()).unwrap();
}

/// The user does not know what the app is sending at that moment.
#[test]
fn a_new_key_can_be_asked_for_at_any_time() {
    let dir = tempfile::tempdir().unwrap();
    let ([mut own, mut other], _, stored) = devices(dir.path());
    own.change(|contents| contents.hosts[0].port = 2022);
    own.vault.prepare_push(None).unwrap().unwrap();
    own.vault.request_new_key().unwrap();
    own.vault.pushed(StateId([8; 16])).unwrap();
    assert_eq!(own.vault.generation(), Some(stored.generation));

    let change = own.new_key().unwrap();
    assert_eq!(change.expected, StateId([8; 16]));
    own.vault.request_new_key().unwrap();
    own.key_changed(&change, 9);
    assert_eq!(own.vault.generation(), Some(change.generation));
    assert!(own.new_key().is_none());

    // The server has got an old backup, and what replaces it has the key that applies.
    let older = own.take_over(&stored).unwrap();
    let again = own.vault.prepare_key_change(older).unwrap().unwrap();
    own.vault.request_new_key().unwrap();
    let key = own.vault.key().clone();
    own.key_changed(&again, 10);
    assert_eq!(own.vault.generation(), Some(change.generation));
    assert_eq!(own.vault.key().as_bytes(), key.as_bytes());
    let next = own.new_key().unwrap();
    assert_ne!(next.generation, change.generation);
    assert_eq!(
        other.take_over(&accepted(&again, 10, &other.vault)),
        Ok(None)
    );
    assert_eq!(port(&other.vault), 2022);
}

#[test]
fn takes_a_key_only_from_a_device_it_knows() {
    let dir = tempfile::tempdir().unwrap();
    let ([mut own, mut other, stranger], _, _) = devices(dir.path());
    other.vault.request_new_key().unwrap();
    let change = other.new_key().unwrap();
    let good = accepted(&change, 9, &own.vault);
    let wrap = good.wrap.clone().unwrap();
    let mut refuses = |wrap: Option<KeyWrap>, generation| {
        let before = own.vault.contents().clone();
        let stored = StoredVault {
            wrap,
            generation,
            ..good.clone()
        };
        assert_eq!(own.take_over(&stored), Err(SealedError::OtherKey));
        assert_eq!(*own.vault.contents(), before);
    };

    let sent_by = |sender| KeyWrap {
        sender,
        sealed: wrap.sealed.clone(),
    };
    refuses(None, change.generation);
    refuses(Some(sent_by(stranger.id())), change.generation);
    refuses(Some(sent_by(DeviceId([0; 16]))), change.generation);
    let mut later = change.generation;
    later.number += 1;
    refuses(Some(wrap.clone()), later);
    let mut another = change.generation;
    another.id = [0; 16];
    refuses(Some(wrap.clone()), another);
    another.number -= 1;
    refuses(None, another);
    refuses(Some(wrap.clone()), another);

    own.change(|contents| contents.mark_removed(other.id(), RemovalKind::Removed));
    assert_eq!(own.take_over(&good), Err(SealedError::OtherKey));
}

/// The server got a backup from before the new key.
#[test]
fn an_earlier_key_is_replaced_by_the_own_one() {
    let dir = tempfile::tempdir().unwrap();
    let ([mut own, mut other], _, old) = devices(dir.path());
    own.vault.request_new_key().unwrap();
    let change = own.new_key().unwrap();
    own.key_changed(&change, 9);
    let envelope = own.vault.contents().recovery.clone().unwrap().envelope;
    other.change(|contents| contents.hosts[0].port = 2022);

    let mut backup = old.clone();
    backup.state = StateId([10; 16]);
    let older = own.take_over(&backup).unwrap().unwrap();
    assert!(older.has_older_key);
    let again = own.vault.prepare_key_change(Some(older)).unwrap().unwrap();
    assert_eq!(again.expected, backup.state);
    assert_eq!(again.generation, change.generation);
    assert_eq!(again.recovery_envelope, envelope);
    own.key_changed(&again, 11);
    assert!(own.new_key().is_none());

    assert_eq!(
        other.take_over(&accepted(&again, 11, &other.vault)),
        Ok(None)
    );
    assert_eq!(port(&other.vault), 2022);
}

/// A lost device may have got the key that the first attempt would have brought.
#[test]
fn a_former_attempt_does_not_come_back() {
    let dir = tempfile::tempdir().unwrap();
    let ([mut own, mut other, thief], _, _) = devices(dir.path());
    own.vault.request_new_key().unwrap();
    let former = own.new_key().unwrap();
    own.reports_lost(thief.id());
    let change = own.new_key().unwrap();
    own.key_changed(&change, 9);
    let code = own.vault.contents().unconfirmed_recovery_code.clone();
    assert_eq!(
        other.take_over(&accepted(&change, 9, &other.vault)),
        Ok(None)
    );

    for device in [&mut own, &mut other] {
        let stored = accepted(&former, 10, &device.vault);
        assert!(stored.wrap.is_some());
        let older = device.take_over(&stored).unwrap();
        assert!(older.unwrap().has_older_key);
        assert_eq!(device.vault.generation(), Some(change.generation));
        let again = device.vault.prepare_key_change(older).unwrap().unwrap();
        assert_eq!(again.generation, change.generation);
        assert_eq!(again.recovery_proof_hash, change.recovery_proof_hash);
    }
    assert!(own.vault.contents().unconfirmed_recovery_code == code);
}

/// The server got an old backup after the first change, which only the other device has.
#[test]
fn two_new_keys_of_which_none_is_later_end_in_a_third() {
    let dir = tempfile::tempdir().unwrap();
    let ([mut own, mut other], _, _) = devices(dir.path());
    let [_, theirs] = [&mut own, &mut other].map(|device| {
        device.vault.request_new_key().unwrap();
        let change = device.new_key().unwrap();
        device.key_changed(&change, 9);
        change
    });
    other.change(|contents| contents.hosts[0].port = 2022);
    let push = other.vault.prepare_push(None).unwrap().unwrap();
    other.vault.pushed(StateId([10; 16])).unwrap();
    let stored = StoredVault {
        sealed: push.sealed,
        ..accepted(&theirs, 10, &own.vault)
    };

    let older = own.take_over(&stored).unwrap();
    let third = own.vault.prepare_key_change(older).unwrap().unwrap();
    assert_eq!(third.expected, stored.state);
    assert!(third.generation.number > theirs.generation.number);
    own.key_changed(&third, 11);
    assert_eq!(
        other.take_over(&accepted(&third, 11, &other.vault)),
        Ok(None)
    );
    assert_eq!(other.vault.generation(), Some(third.generation));
    // Here the change has not been read, so the user has to choose.
    let conflicts = &other.vault.contents().conflicts;
    assert!(
        conflicts.iter().any(|conflict| {
            matches!(conflict.other, EntryValue::Host(_, HostValue::Port(2022)))
        })
    );
}

/// Another device that still has the former key has let this one in once more.
#[test]
fn joining_again_brings_no_earlier_key_back() {
    let dir = tempfile::tempdir().unwrap();
    let ([mut own, mut other, thief], old_code, old) = devices(dir.path());
    own.reports_lost(thief.id());
    let change = own.new_key().unwrap();
    own.key_changed(&change, 9);

    joins_again(&mut own, old.generation, other.vault.key());
    assert_eq!(own.vault.generation(), Some(change.generation));
    let older = own.take_over(&old).unwrap();
    let again = own.vault.prepare_key_change(older).unwrap().unwrap();
    assert!(again.wraps.iter().all(|(device, _)| *device != thief.id()));
    // No other code than the one the user has seen already.
    assert_eq!(again.generation, change.generation);
    own.key_changed(&again, 10);
    let code = own.vault.contents().unconfirmed_recovery_code.clone();
    assert_eq!(
        other.take_over(&accepted(&again, 10, &other.vault)),
        Ok(None)
    );
    assert!(lost(&other.vault).contains(&thief.id()));
    drop(other);
    let folder = dir.path().join("1");
    let error = Vault::unlock_with_recovery_code(&folder, &old_code).unwrap_err();
    assert_eq!(error, VaultError::WrongSecret);
    Vault::unlock_with_recovery_code(&folder, &code.unwrap()).unwrap();
}

/// The vault was deleted on the server, and both devices put theirs there again.
#[test]
fn whoever_uploads_second_takes_the_key_of_the_first() {
    let dir = tempfile::tempdir().unwrap();
    let ([mut own, mut other], _, _) = devices(dir.path());
    let code = RecoveryCode::random();
    let upload_again = |device: &mut Device, code: &RecoveryCode| {
        let join = device
            .vault
            .contents()
            .join_again(&device.vault.protection());
        device.vault.enable_sync(join.unwrap(), code).unwrap();
    };
    upload_again(&mut own, &code);
    let stored = uploaded(own.vault.prepare_upload().unwrap());
    assert_eq!(own.take_over(&stored), Ok(None));
    other.change(|contents| contents.hosts[0].port = 2022);
    upload_again(&mut other, &RecoveryCode::random());
    assert_eq!(
        own.vault.generation().unwrap().number,
        other.vault.generation().unwrap().number
    );

    joins_again(&mut other, stored.generation, own.vault.key());
    assert_eq!(other.take_over(&stored), Ok(None));
    assert_eq!(other.vault.generation(), own.vault.generation());
    assert!(other.new_key().is_none());
    drop(other);
    Vault::unlock_with_recovery_code(&dir.path().join("1"), &code).unwrap();
}

/// Meanwhile the other one has deleted the vault on the server.
#[test]
fn whoever_turns_the_sync_on_again_first_is_joined_by_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let ([mut own, mut other], _, _) = devices(dir.path());
    let password = support::password(support::PASSWORD);
    let backup = dir.path().join("my.cryterm-backup");
    let cost = KdfCost::MINIMUM;
    own.vault.write_backup(&backup, &password, cost).unwrap();
    // The answer to this one was lost, so the other one has it.
    own.vault.request_new_key().unwrap();
    let change = own.new_key().unwrap();
    let stored = accepted(&change, 9, &other.vault);
    assert_eq!(other.take_over(&stored), Ok(None));

    own.vault.disable_sync(&password, cost).unwrap();
    let backup = Backup::open(&backup, &password).unwrap();
    own.vault.restore(backup).unwrap();
    let (code, join) = (RecoveryCode::random(), join_sync("back again"));
    own.vault.enable_sync(join, &code).unwrap();
    let stored = uploaded(own.vault.prepare_upload().unwrap());
    assert_eq!(own.take_over(&stored), Ok(None));

    joins_again(&mut other, stored.generation, own.vault.key());
    assert_eq!(other.vault.generation(), own.vault.generation());
    assert_eq!(other.take_over(&stored), Ok(None));
}

/// Each has changed the key, and the server knows only that of the other one.
#[test]
fn a_third_key_follows_when_neither_is_later() {
    let dir = tempfile::tempdir().unwrap();
    let ([mut own, mut other], _, _) = devices(dir.path());
    let [_, theirs] = [&mut own, &mut other].map(|device| {
        device.vault.request_new_key().unwrap();
        let change = device.new_key().unwrap();
        device.key_changed(&change, 9);
        change
    });
    joins_again(&mut own, theirs.generation, other.vault.key());
    let mut stored = accepted(&theirs, 9, &own.vault);
    // It is new to the server.
    stored.wrap = None;
    let older = own.take_over(&stored).unwrap();
    let third = own.vault.prepare_key_change(older).unwrap().unwrap();
    assert!(third.generation.number > theirs.generation.number);
}

/// The server has given another device a former attempt, and that device lets this one in.
#[test]
fn the_user_knows_the_code_of_an_attempt_that_comes_back_by_joining() {
    let dir = tempfile::tempdir().unwrap();
    let ([mut own], _, _) = devices(dir.path());
    own.vault.request_new_key().unwrap();
    let former = own.new_key().unwrap();
    let pending = own.vault.contents().sync.clone().unwrap().pending_key;
    let pending = pending.unwrap();
    own.new_key().unwrap();
    joins_again(&mut own, former.generation, &pending.key);
    let mut stored = accepted(&former, 9, &own.vault);
    stored.wrap = None;
    assert_eq!(own.take_over(&stored), Ok(None));
    assert!(own.vault.contents().unconfirmed_recovery_code == Some(pending.recovery_code));
}

/// This device has not read anything from the server yet.
#[test]
fn replaces_another_key_right_after_joining() {
    let dir = tempfile::tempdir().unwrap();
    let ([own], _, mut stored) = devices(dir.path());
    let joined = JoinedKey {
        vault_id: own.vault.id(),
        generation: own.vault.generation().unwrap(),
        key: VaultKey::from_bytes(own.vault.key().as_bytes()),
    };
    let vault = Vault::create_joined(&dir.path().join("1"), join_sync("another"), joined);
    let mut other = Device {
        vault: vault.unwrap(),
        secret: UnlockSecret::new([0; 32]),
    };
    // Nobody but the user wants a new key here, and least of all the server.
    stored.generation.id = [0; 16];
    assert_eq!(other.take_over(&stored), Err(SealedError::OtherKey));
    assert!(other.new_key().is_none());
    other.vault.request_new_key().unwrap();
    let older = other.take_over(&stored).unwrap();
    let change = other.vault.prepare_key_change(older).unwrap().unwrap();
    assert_eq!(change.expected, stored.state);
}

/// The server has kept to itself that it got it, and gives nothing else afterwards.
#[test]
fn the_user_knows_the_code_of_every_attempt() {
    let dir = tempfile::tempdir().unwrap();
    let ([mut own], old_code, _) = devices(dir.path());
    own.vault.request_new_key().unwrap();
    let former = own.new_key().unwrap();
    let latest = own.new_key().unwrap();
    let stored = accepted(&former, 9, &own.vault);
    assert_eq!(own.take_over(&stored), Ok(None));
    assert_eq!(own.vault.generation(), Some(former.generation));
    let code = own.vault.contents().unconfirmed_recovery_code.clone();
    let code = code.unwrap();

    // The number of the latest one is taken, so there is another one with the same code.
    let next = own.new_key().unwrap();
    assert!(next.generation.number > latest.generation.number);
    assert_eq!(next.recovery_proof_hash, former.recovery_proof_hash);
    drop(own);
    let folder = dir.path().join("0");
    let error = Vault::unlock_with_recovery_code(&folder, &old_code).unwrap_err();
    assert_eq!(error, VaultError::WrongSecret);
    let vault = Vault::unlock_with_recovery_code(&folder, &code).unwrap();
    let mut own = Device {
        vault,
        secret: UnlockSecret::new([0; 32]),
    };
    own.key_changed(&next, 10);
    assert!(own.vault.contents().unconfirmed_recovery_code == Some(code));
    assert!(own.new_key().is_none());
}

/// The server has lost this device before it could get the new key.
#[test]
fn a_new_key_is_still_wanted_after_joining_again() {
    let dir = tempfile::tempdir().unwrap();
    let ([mut own], _, _) = devices(dir.path());
    let register_again = |own: &mut Device| {
        let join = join_sync("again");
        own.vault.register_again(join.keys, join.token).unwrap();
    };
    own.vault.request_new_key().unwrap();
    register_again(&mut own);
    let change = own.new_key().unwrap();

    // Here it had got it, and only the answer was lost.
    let pending = own.vault.contents().sync.clone().unwrap().pending_key;
    let pending = pending.unwrap();
    joins_again(&mut own, change.generation, &pending.key);
    assert_eq!(own.vault.generation(), Some(change.generation));
    let contents = own.vault.contents();
    assert!(contents.sync.as_ref().unwrap().pending_key.is_none());
    assert!(contents.unconfirmed_recovery_code == Some(pending.recovery_code.clone()));
    register_again(&mut own);
    let code = &own.vault.contents().unconfirmed_recovery_code;
    assert!(*code == Some(pending.recovery_code));
}

#[test]
fn two_reports_at_once_both_count() {
    let dir = tempfile::tempdir().unwrap();
    let ([mut first, mut second, one, two], _, _) = devices(dir.path());
    first.reports_lost(one.id());
    second.reports_lost(two.id());
    let faster = first.new_key().unwrap();
    second.new_key().unwrap();
    first.key_changed(&faster, 9);

    // The key that applies now was made for one of the lost devices as well.
    let stored = accepted(&faster, 9, &second.vault);
    assert!(faster.wraps.iter().any(|(device, _)| *device == two.id()));
    assert_eq!(second.take_over(&stored), Ok(None));
    // The code of its own key does not belong to this one.
    assert!(second.vault.contents().unconfirmed_recovery_code.is_none());
    let again = second.new_key().unwrap();
    let gets_key = |id| again.wraps.iter().any(|(device, _)| *device == id);
    assert!(gets_key(first.id()) && gets_key(second.id()));
    assert!(!gets_key(one.id()) && !gets_key(two.id()));
    second.key_changed(&again, 10);
    let stored = accepted(&again, 10, &first.vault);
    assert_eq!(first.take_over(&stored), Ok(None));
    assert!(first.new_key().is_none() && second.new_key().is_none());
    assert!(first.vault.contents().unconfirmed_recovery_code.is_none());
    for Device { vault, .. } in [&first, &second] {
        let lost = lost(vault);
        assert!(lost.contains(&one.id()) && lost.contains(&two.id()));
    }
}

/// One of them may be stolen, and nobody has reported it there.
#[test]
fn the_devices_of_a_former_vault_do_not_come_along() {
    let dir = tempfile::tempdir().unwrap();
    let ([first], _, stored) = devices(&dir.path().join("new"));
    let ([mut own, other], _, _) = devices(&dir.path().join("former"));
    let join = own.vault.contents().join_again(&own.vault.protection());
    let joined = JoinedKey {
        vault_id: first.vault.id(),
        generation: first.vault.generation().unwrap(),
        key: VaultKey::from_bytes(first.vault.key().as_bytes()),
    };
    own.vault.join_sync(join.unwrap(), joined).unwrap();
    assert_eq!(own.take_over(&stored), Ok(None));
    own.vault.request_new_key().unwrap();
    let change = own.new_key().unwrap();
    let devices: Vec<_> = change.wraps.iter().map(|(device, _)| *device).collect();
    assert!(!devices.contains(&other.id()));
    assert!(devices.contains(&first.id()) && devices.contains(&own.id()));
}
