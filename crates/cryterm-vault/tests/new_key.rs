//! A new key for a synced Vault, and how the other devices get it.

mod support;

use std::path::Path;

use cryterm_sync_protocol::{KeyChange, KeyWrap, NewVault, StateId, StoredVault, UnlockSecret};
use cryterm_vault::{
    Contents, DeviceId, JoinedKey, OlderState, Protection, RecoveryCode, RemovalKind, SealedError,
    Vault, VaultError, VaultKey,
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
    own.key_changed(&again, 10);
    assert_eq!(own.vault.generation(), Some(change.generation));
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
