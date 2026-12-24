//! Vaults that open by signing in, and the form in which they go to the Sync
//! Server.

mod support;

use std::{collections::HashSet, fs, io::ErrorKind, path::Path, time::SystemTime};
#[cfg(unix)]
use std::{fs::Permissions, os::unix::fs::PermissionsExt};

use cryterm_sync_protocol::{
    Blob, DeviceToken, KeyGeneration, MAX_SEALED_VAULT, NewVault, ServerAddress, StateId,
    StoredVault, UnlockSecret, VaultId,
};
use cryterm_vault::{
    AutoLock, Contents, DeviceKeys, EntryValue, HostLogin, HostValue, JoinSync, JoinedKey, KdfCost,
    Protection, RecoveryCode, Relation, SealedError, Shared, Vault, VaultError, VaultKey,
    VaultStatus, status,
};
use sha2::{Digest, Sha256};
use support::{
    HOST_PASSWORD, IDENTITY_PASSWORD, OTHER_PASSWORD, PASSWORD, PAST_PASSWORD, PRIVATE_KEY, SERVER,
    create, fill_with_sync, join_sync, password, passwords_beside_the_entries,
};

const FILE_NAME: &str = "vault.cryterm";
const NOT_YET: [&str; 2] = [PAST_PASSWORD, OTHER_PASSWORD];

/// A Vault with something in every field, whose sync has just been turned on.
struct Synced {
    vault: Vault,
    code: RecoveryCode,
    secret: UnlockSecret,
}

fn synced(dir: &Path) -> Synced {
    let (mut vault, _) = create(dir);
    fill_with_sync(&mut vault);
    let (code, join) = (RecoveryCode::random(), join_sync("harbor computer"));
    let secret = join.keys.unlock_secret.clone();
    vault.enable_sync(join, &code).unwrap();
    Synced {
        vault,
        code,
        secret,
    }
}

/// What the Sync Server answers to a device that asks for the Vault.
fn stored(upload: &NewVault) -> StoredVault {
    StoredVault {
        state: StateId([1; 16]),
        vault_id: upload.vault_id,
        generation: upload.generation,
        sealed: upload.sealed.clone(),
        wrap: None,
    }
}

fn assert_secrets_open(vault: &Vault) {
    let contents = vault.contents();
    let open = |secret| vault.unseal(secret).unwrap().as_str().to_owned();
    assert_eq!(open(&contents.keys[0].private_key), PRIVATE_KEY);
    let HostLogin::Own(login) = &contents.hosts[1].login else {
        panic!("the second host has a login of its own");
    };
    assert_eq!(open(login.password.as_ref().unwrap()), HOST_PASSWORD);
    let login = &contents.identities[0].login;
    assert_eq!(open(login.password.as_ref().unwrap()), IDENTITY_PASSWORD);
    assert_eq!(passwords_beside_the_entries(vault), NOT_YET);
}

/// Everything about the entries but the secrets, which are sealed anew.
fn entries(contents: &Contents) -> impl PartialEq + use<> {
    let mut json = serde_json::to_value(contents).unwrap();
    for field in [
        "devices",
        "recovery",
        "sync",
        "unconfirmed_recovery_code",
        "last_key_number",
    ] {
        json.as_object_mut().unwrap().remove(field).unwrap();
    }
    drop_secrets(&mut json);
    json
}

fn drop_secrets(json: &mut serde_json::Value) {
    match json {
        serde_json::Value::Object(fields) => {
            fields.remove("password");
            fields.remove("private_key");
            fields.values_mut().for_each(drop_secrets);
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(drop_secrets),
        _ => {}
    }
}

#[test]
fn only_signing_in_and_the_new_code_open_a_synced_vault() {
    let dir = tempfile::tempdir().unwrap();
    let (mut vault, old_code) = create(dir.path());
    fill_with_sync(&mut vault);
    let (id, before) = (vault.id(), vault.contents().clone());
    let old_key = VaultKey::from_bytes(vault.key().as_bytes());

    let (code, join) = (RecoveryCode::random(), join_sync("harbor computer"));
    let (device, public_key) = (join.keys.id, join.keys.private_key.public_key());
    let (secret, server) = (join.keys.unlock_secret.clone(), join.server.clone());
    vault.enable_sync(join, &code).unwrap();
    assert!(entries(vault.contents()) == entries(&before));
    let after = vault.contents().clone();
    let sync = after.sync.as_ref().unwrap();
    assert!(sync.unlock_secret == secret && sync.token.expose() == &[10; 32]);
    assert!(sync.base.is_none() && sync.sent.is_none() && sync.pending_key.is_none());
    assert!(after.unconfirmed_recovery_code.is_none());
    let (own, others) = after.devices.split_last().unwrap();
    assert!(others == before.devices);
    assert_eq!((own.id, own.pushes), (device, 0));
    assert_eq!(own.name, "harbor computer");
    assert_eq!(own.public_key, public_key);
    assert!(own.removed.is_none());
    let key = VaultKey::from_bytes(vault.key().as_bytes());
    drop(vault);

    let protection = Protection::SignIn { server, device };
    let present = VaultStatus::Present { id, protection };
    assert_eq!(status(dir.path()), Ok(present));
    let error = |result: Result<Vault, _>| result.unwrap_err();
    let (path, wrong) = (dir.path(), VaultError::WrongSecret);
    assert_eq!(error(Vault::unlock_with_key(path, &old_key)), wrong);
    assert_eq!(
        error(Vault::unlock_with_recovery_code(path, &old_code)),
        wrong
    );
    let other_secret = UnlockSecret::new([11; 32]);
    assert_eq!(error(Vault::unlock_with_secret(path, &other_secret)), wrong);
    let no_password = VaultError::WrongKind;
    assert_eq!(error(Vault::unlock(path, &password(PASSWORD))), no_password);

    let ways: [&dyn Fn() -> Result<Vault, VaultError>; 3] = [
        &|| Vault::unlock_with_secret(path, &secret),
        &|| Vault::unlock_with_recovery_code(path, &code),
        &|| Vault::unlock_with_key(path, &key),
    ];
    for open in ways {
        let mut vault = open().unwrap();
        assert_eq!(vault.id(), id);
        assert_eq!(vault.verify_unlock_secret(&secret), Ok(true));
        assert_eq!(vault.verify_unlock_secret(&other_secret), Ok(false));
        assert_eq!(vault.contents(), &after);
        assert_secrets_open(&vault);
        // It opens in the same ways after a change.
        vault.change(|_| ()).unwrap();
    }
}

#[test]
fn without_the_sync_only_the_password_and_the_new_code_open_the_vault() {
    let dir = tempfile::tempdir().unwrap();
    let Synced {
        mut vault,
        code: old_code,
        secret,
    } = synced(dir.path());
    vault.request_new_key().unwrap();
    let unconfirmed = RecoveryCode::random();
    vault
        .change(|contents| contents.unconfirmed_recovery_code = Some(unconfirmed))
        .unwrap();
    let (id, before) = (vault.id(), vault.contents().clone());
    let old_key = VaultKey::from_bytes(vault.key().as_bytes());
    let code = vault
        .disable_sync(&password(PASSWORD), KdfCost::MINIMUM)
        .unwrap();
    assert!(entries(vault.contents()) == entries(&before));
    let after = vault.contents().clone();
    assert!(after.sync.is_none() && after.recovery.is_none() && after.devices.is_empty());
    assert!(after.unconfirmed_recovery_code.is_none());
    let error = vault.disable_sync(&password(PASSWORD), KdfCost::MINIMUM);
    assert_eq!(error.err(), Some(VaultError::WrongKind));
    drop(vault);

    let path = dir.path();
    let protection = Protection::Password;
    assert_eq!(status(path), Ok(VaultStatus::Present { id, protection }));
    let error = |result: Result<Vault, _>| result.unwrap_err();
    let kind = VaultError::WrongKind;
    assert_eq!(error(Vault::unlock_with_secret(path, &secret)), kind);
    let wrong = VaultError::WrongSecret;
    assert_eq!(error(Vault::unlock_with_key(path, &old_key)), wrong);
    let reset = |code| Vault::reset_password(path, code, &password(PASSWORD));
    assert_eq!(reset(&old_code).err(), Some(wrong));

    let vault = Vault::unlock(path, &password(PASSWORD)).unwrap();
    assert_eq!(*vault.contents(), after);
    assert_secrets_open(&vault);
    drop(vault);
    assert!(reset(&code).is_ok());
}

/// The others have gone on meanwhile.
#[test]
fn a_device_comes_back_after_turning_the_sync_off() {
    let dir = tempfile::tempdir().unwrap();
    let Synced { mut vault, .. } = synced(dir.path());
    let (id, before) = (vault.id(), vault.contents().clone());
    vault
        .disable_sync(&password(PASSWORD), KdfCost::MINIMUM)
        .unwrap();
    let joined = JoinedKey {
        vault_id: id,
        generation: KeyGeneration {
            number: 5,
            id: [5; 16],
        },
        key: VaultKey::from_bytes(&[5; 32]),
    };
    vault.join_sync(join_sync("back again"), joined).unwrap();
    assert_eq!(vault.id(), id);
    assert_eq!(vault.generation().unwrap().number, 5);
    assert!(entries(vault.contents()) == entries(&before));
    assert_secrets_open(&vault);
}

#[test]
fn a_vault_with_a_password_does_not_open_by_signing_in() {
    let dir = tempfile::tempdir().unwrap();
    let (vault, code) = create(dir.path());
    let stored = stored(
        &synced(&dir.path().join("synced"))
            .vault
            .new_upload()
            .unwrap(),
    );
    assert_eq!(vault.new_upload().err(), Some(VaultError::WrongKind));
    let shared = vault.contents().shared();
    assert_eq!(vault.seal_shared(&shared), Err(VaultError::WrongKind));
    assert_eq!(
        vault.open_shared(&stored).err(),
        Some(SealedError::OtherKey)
    );
    drop(vault);
    for error in [
        Vault::unlock_with_secret(dir.path(), &UnlockSecret::new([11; 32])).unwrap_err(),
        Vault::unlock_with_recovery_code(dir.path(), &code).unwrap_err(),
    ] {
        assert_eq!(error, VaultError::WrongKind);
    }
}

#[test]
fn a_new_vault_can_be_synced_from_the_beginning() {
    let dir = tempfile::tempdir().unwrap();
    let (code, join) = (RecoveryCode::random(), join_sync("computer"));
    let secret = join.keys.unlock_secret.clone();
    let vault = Vault::create_synced(dir.path(), join, &code).unwrap();
    let id = vault.id();
    assert!(vault.contents().hosts.is_empty());
    assert_eq!(vault.contents().devices.len(), 1);
    assert_eq!(vault.new_upload().unwrap().generation.number, 1);
    drop(vault);
    let vault = Vault::unlock_with_secret(dir.path(), &secret).unwrap();
    assert_eq!(vault.id(), id);
    drop(vault);
    drop(Vault::unlock_with_recovery_code(dir.path(), &code).unwrap());

    let error = Vault::create_synced(dir.path(), join_sync("other"), &code).unwrap_err();
    assert_eq!(error, VaultError::NotWritten(ErrorKind::AlreadyExists));
    Vault::unlock_with_secret(dir.path(), &secret).unwrap();
}

/// With the number of the old key, other devices would take the new Vault for an
/// old one.
#[test]
fn turning_the_sync_on_again_counts_on() {
    let dir = tempfile::tempdir().unwrap();
    let Synced { mut vault, .. } = synced(dir.path());
    let first = vault.new_upload().unwrap();
    vault
        .enable_sync(join_sync("computer"), &RecoveryCode::random())
        .unwrap();
    let second = vault.new_upload().unwrap();
    assert_eq!((first.generation.number, second.generation.number), (1, 2));
    assert_ne!(first.generation.id, second.generation.id);
    let error = vault.open_shared(&stored(&first)).unwrap_err();
    assert_eq!(error, SealedError::OtherKey);
}

#[test]
fn a_device_joins_with_the_key_and_keeps_what_it_has() {
    let dir = tempfile::tempdir().unwrap();
    let Synced {
        vault: first, code, ..
    } = synced(&dir.path().join("first"));
    let upload = first.new_upload().unwrap();
    let joined = || {
        let envelope = &upload.recovery_envelope;
        code.open(envelope, upload.vault_id, upload.generation)
            .unwrap()
    };

    let (mut own, _) = create(&dir.path().join("own"));
    fill_with_sync(&mut own);
    let before = own.contents().clone();
    for (existing, folder) in [(Some(own), "own"), (None, "empty")] {
        let join = join_sync("second computer");
        let secret = join.keys.unlock_secret.clone();
        let mut vault = match existing {
            Some(mut own) => {
                own.join_sync(join, joined()).unwrap();
                own
            }
            None => Vault::create_joined(&dir.path().join(folder), join, joined()).unwrap(),
        };
        assert_eq!(vault.id(), first.id());
        assert_eq!(vault.key().as_bytes(), first.key().as_bytes());
        let contents = vault.contents();
        let sync = contents.sync.as_ref().unwrap();
        assert!(sync.base.is_none() && sync.sent.is_none());
        let own_device = contents.devices.last().unwrap();
        assert_eq!(own_device.name, "second computer");
        if folder == "own" {
            assert!(entries(contents) == entries(&before));
            assert_secrets_open(&vault);
        } else {
            assert!(contents.hosts.is_empty() && contents.devices.len() == 1);
        }

        let shared = vault.open_shared(&stored(&upload)).unwrap();
        assert!(shared == first.contents().shared());
        // Without the envelope, the code opens nothing on this device yet.
        assert_eq!(vault.new_upload().err(), Some(VaultError::WrongKind));
        drop(vault);
        let path = dir.path().join(folder);
        let error = Vault::unlock_with_recovery_code(&path, &code).unwrap_err();
        assert_eq!(error, VaultError::WrongSecret);
        vault = Vault::unlock_with_secret(&path, &secret).unwrap();
        vault
            .change(|contents| contents.set_shared(shared))
            .unwrap();
        drop(vault);
        let mut vault = Vault::unlock_with_recovery_code(&path, &code).unwrap();
        assert_secrets_open(&vault);
        // The file has the same envelope as the contents, also if there is none.
        vault.change(|contents| contents.recovery = None).unwrap();
        drop(vault);
        let error = Vault::unlock_with_recovery_code(&path, &code).unwrap_err();
        assert_eq!(error, VaultError::WrongSecret);
    }

    drop(first);
    let folder = dir.path().join("first");
    let error = Vault::create_joined(&folder, join_sync("third"), joined()).unwrap_err();
    assert_eq!(error, VaultError::NotWritten(ErrorKind::AlreadyExists));
}

fn join_again(vault: &Vault) -> JoinSync {
    vault.contents().join_again(&vault.protection()).unwrap()
}

/// The other devices have changed the key while this one was away.
#[test]
fn a_device_that_joins_again_goes_on_where_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let Synced { mut vault, .. } = synced(&dir.path().join("own"));
    let upload = vault.prepare_upload().unwrap();
    let server = vault.open_shared(&stored(&upload)).unwrap();
    vault.accept(StateId([1; 16]), server.clone()).unwrap();
    let joined = |number, key: [u8; 32]| JoinedKey {
        vault_id: upload.vault_id,
        generation: KeyGeneration {
            number,
            id: [9; 16],
        },
        key: VaultKey::from_bytes(&key),
    };
    let folder = dir.path().join("other");
    let first_key = joined(1, *vault.key().as_bytes());
    let mut other = Vault::create_joined(&folder, join_sync("other"), first_key).unwrap();
    other.accept(StateId([1; 16]), server).unwrap();
    let join = join_again(&other);
    other.join_sync(join, joined(2, [8; 32])).unwrap();
    let new_state = changed_elsewhere(&other.contents().shared(), |server| {
        server.hosts[1].name = "ferry".to_owned();
        server.recovery = vault.contents().recovery.clone();
        server.recovery.as_mut().unwrap().proof_hash = [7; 32];
    });

    vault
        .change(|contents| contents.hosts[0].port = 2022)
        .unwrap();
    let (own, conflicts) = (pushes(&vault), vault.contents().conflicts.len());
    let join = join_again(&vault);
    vault.join_sync(join, joined(2, [8; 32])).unwrap();
    assert!(vault.contents().recovery.is_none());
    vault.accept(StateId([2; 16]), new_state).unwrap();
    let contents = vault.contents();
    assert_eq!(port(&vault), 2022);
    assert_eq!(contents.hosts[1].name, "ferry");
    assert_eq!(contents.conflicts.len(), conflicts);
    assert_eq!(contents.recovery.as_ref().unwrap().proof_hash, [7; 32]);
    vault.prepare_push(None).unwrap().unwrap();
    let mut devices = vault.contents().devices.iter();
    assert!(devices.any(|device| device.pushes == own + 1));
}

#[test]
fn the_recovery_code_opens_only_the_envelope_of_its_vault_and_key() {
    let dir = tempfile::tempdir().unwrap();
    let Synced { vault, code, .. } = synced(dir.path());
    let upload = vault.new_upload().unwrap();
    let (envelope, id, generation) = (
        &upload.recovery_envelope,
        upload.vault_id,
        upload.generation,
    );
    let opened = code.open(envelope, id, generation).unwrap();
    assert_eq!((opened.vault_id, opened.generation), (id, generation));
    assert_eq!(opened.key.as_bytes(), vault.key().as_bytes());

    let other_number = KeyGeneration {
        number: 2,
        ..generation
    };
    let other_id = KeyGeneration {
        id: [3; 16],
        ..generation
    };
    assert!(code.open(envelope, VaultId([3; 16]), generation).is_none());
    assert!(code.open(envelope, id, other_number).is_none());
    assert!(code.open(envelope, id, other_id).is_none());
    let other_code = RecoveryCode::random();
    assert!(other_code.open(envelope, id, generation).is_none());
    for position in 0..envelope.0.len() {
        let mut changed = envelope.clone();
        changed.0[position] ^= 1;
        assert!(code.open(&changed, id, generation).is_none(), "{position}");
        changed.0.truncate(position);
        assert!(code.open(&changed, id, generation).is_none(), "{position}");
    }

    let proof = code.proof(id);
    let hash: [u8; 32] = Sha256::digest(proof.expose()).into();
    assert_eq!(upload.recovery_proof_hash, hash);
    assert!(proof == code.proof(id));
    assert!(proof != code.proof(VaultId([3; 16])) && proof != other_code.proof(id));
}

#[test]
fn a_change_anywhere_in_the_file_is_noticed() {
    let dir = tempfile::tempdir().unwrap();
    let Synced {
        vault,
        code,
        secret,
    } = synced(dir.path());
    drop(vault);
    let path = dir.path().join(FILE_NAME);
    let bytes = fs::read(&path).unwrap();
    // The magic bytes, version, kind and protection come before the ID.
    let (id, server) = (11, 27);
    let device = server + 4 + SERVER.len();
    let generation = device + 16;
    let envelope = generation + 20;
    let recovery = envelope + 72;
    let length = recovery + 1 + 88;
    let content = length + 8 + 32;
    let unlock = |changed: &[u8]| {
        fs::write(&path, changed).unwrap();
        (
            Vault::unlock_with_secret(dir.path(), &secret).err(),
            Vault::unlock_with_recovery_code(dir.path(), &code).err(),
        )
    };

    let (damaged, wrong) = (Some(VaultError::Damaged), Some(VaultError::WrongSecret));
    for position in (0..content).chain((content..bytes.len()).step_by(997)) {
        let mut changed = bytes.clone();
        changed[position] ^= 1;
        let expected = match position {
            7 | 8 => Some(VaultError::NewerVersion),
            _ => damaged,
        };
        assert_eq!(unlock(&changed), (expected, expected), "byte {position}");
    }

    // Somebody has fixed the checksum as well.
    for position in id..length {
        let mut changed = bytes.clone();
        changed[position] ^= 1;
        let (header, rest) = changed.split_at_mut(length + 8);
        rest[..32].copy_from_slice(&Sha256::digest(header));
        let expected = if (server..server + 4).contains(&position) || position == recovery {
            (damaged, damaged)
        } else if (server..generation).contains(&position)
            || (envelope..recovery).contains(&position)
        {
            // The envelope of the code is not bound to it, but the content is.
            (wrong, damaged)
        } else if position > recovery {
            (damaged, wrong)
        } else {
            (wrong, wrong)
        };
        let result = unlock(&changed);
        // Not every change leaves the address of a server.
        // Not every change leaves the address of a server.
        let address = str::from_utf8(&changed[server + 4..device]).unwrap_or_default();
        let expected = match ServerAddress::parse(address) {
            Ok(_) => expected,
            Err(_) => (damaged, damaged),
        };
        assert_eq!(result, expected, "byte {position}");
    }
    assert_eq!(unlock(&bytes), (None, None));
}

#[test]
fn tells_why_the_vault_of_the_server_does_not_open() {
    let dir = tempfile::tempdir().unwrap();
    let Synced { vault, .. } = synced(dir.path());
    let intact = stored(&vault.new_upload().unwrap());
    assert!(vault.open_shared(&intact).unwrap() == vault.contents().shared());
    let error = |stored: &StoredVault| vault.open_shared(stored).err();

    let length = intact.sealed.0.len();
    let mut changed = intact.clone();
    for position in (0..60)
        .chain((60..length).step_by(499))
        .chain(length - 16..length)
    {
        changed.sealed.0[position] ^= 1;
        let expected = match position {
            // It looks like version 3 or 258.
            0 | 1 => SealedError::NewerVersion,
            _ => SealedError::Damaged,
        };
        assert_eq!(error(&changed), Some(expected), "byte {position}");
        changed.sealed.0[position] ^= 1;
    }
    for length in [0, 1, 2, 30, length - 1] {
        let mut cut_off = intact.clone();
        cut_off.sealed.0.truncate(length);
        assert_eq!(error(&cut_off), Some(SealedError::Damaged), "{length}");
    }
    let mut older = intact.clone();
    older.sealed.0[0] = 1;
    assert_eq!(error(&older), Some(SealedError::Damaged));

    let mut other_vault = intact.clone();
    other_vault.vault_id = VaultId([3; 16]);
    let mut other_number = intact.clone();
    other_number.generation.number += 1;
    let mut other_id = intact.clone();
    other_id.generation.id = [3; 16];
    for mut other in [other_vault, other_number, other_id] {
        assert_eq!(error(&other), Some(SealedError::OtherKey));
        // Otherwise this device could replace it.
        other.sealed.0[0] = 3;
        assert_eq!(error(&other), Some(SealedError::NewerVersion));
    }

    // It belongs to another Vault, and the server claims that it does not.
    let other = synced(&dir.path().join("other")).vault;
    let mut passed_off = stored(&other.new_upload().unwrap());
    (passed_off.vault_id, passed_off.generation) = (intact.vault_id, intact.generation);
    assert_eq!(error(&passed_off), Some(SealedError::Damaged));
}

#[test]
fn neither_the_file_nor_the_server_can_read_anything() {
    let dir = tempfile::tempdir().unwrap();
    let Synced {
        vault,
        code,
        secret,
    } = synced(dir.path());
    let upload = vault.new_upload().unwrap();
    let mut file = fs::read(dir.path().join(FILE_NAME)).unwrap();
    // Only this is readable, because the lock screen needs it.
    let mut parts = file.windows(SERVER.len());
    let position = parts.position(|part| part == SERVER.as_bytes()).unwrap();
    file.drain(position..position + SERVER.len());

    let hex = |bytes: &[u8]| -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() };
    let secrets = [
        secret.expose().to_vec(),
        vault.key().as_bytes().to_vec(),
        code.proof(vault.id()).expose().to_vec(),
        code.groups().concat().into_bytes(),
    ];
    let secrets = secrets
        .iter()
        .flat_map(|secret| [secret.clone(), hex(secret).into_bytes()]);
    let encoded = secret.encode().as_bytes().to_vec();
    let texts = [
        "gatehouse",
        "192.0.2.17",
        "bosun",
        "harbor",
        "invented",
        "example",
    ];
    let texts = texts.iter().map(|text| text.as_bytes().to_vec());
    for text in secrets.chain([encoded]).chain(texts) {
        let sealed = [&upload.sealed, &upload.recovery_envelope];
        for bytes in [&file].into_iter().chain(sealed.map(|sealed| &sealed.0)) {
            let found = bytes.windows(text.len()).any(|part| part == text);
            assert!(!found, "{}", String::from_utf8_lossy(&text));
        }
    }
    assert_ne!(upload.sealed, vault.new_upload().unwrap().sealed);
}

#[test]
fn the_size_on_the_server_tells_little() {
    let dir = tempfile::tempdir().unwrap();
    let Synced { vault, .. } = synced(dir.path());
    let mut shared = vault.contents().shared();
    let mut sizes = HashSet::new();
    for length in (0..64 * 1024).step_by(1000) {
        shared.hosts[0].notes = "x".repeat(length);
        sizes.insert(vault.seal_shared(&shared).unwrap().0.len());
    }
    let mut sizes = sizes.into_iter().collect::<Vec<_>>();
    sizes.sort();
    assert!(sizes.windows(2).all(|pair| pair[1] == pair[0] + 16 * 1024));
    assert_eq!(sizes.len(), 5);

    // The most that the server takes, and one step more.
    let most = |length| {
        let mut shared = shared.clone();
        shared.hosts[0].notes = "x".repeat(length);
        vault.seal_shared(&shared).map(|Blob(bytes)| bytes.len())
    };
    let step = 16 * 1024;
    assert!(most(MAX_SEALED_VAULT - 2 * step).unwrap() <= MAX_SEALED_VAULT);
    let too_large = most(MAX_SEALED_VAULT - step);
    assert_eq!(too_large, Err(VaultError::TooLargeToSync));
}

#[test]
fn a_vault_that_is_too_large_for_the_server_keeps_its_password() {
    let dir = tempfile::tempdir().unwrap();
    let (mut vault, _) = create(dir.path());
    fill_with_sync(&mut vault);
    let notes = "x".repeat(MAX_SEALED_VAULT);
    vault
        .change(|contents| contents.hosts[0].notes = notes)
        .unwrap();
    let error = vault.enable_sync(join_sync("computer"), &RecoveryCode::random());
    assert_eq!(error, Err(VaultError::TooLargeToSync));
    drop(vault);
    Vault::unlock(dir.path(), &password(PASSWORD)).unwrap();
}

#[test]
fn a_backup_works_with_the_sync_as_well() {
    let dir = tempfile::tempdir().unwrap();
    let Synced {
        mut vault, secret, ..
    } = synced(dir.path());
    let backup = dir.path().join("my.cryterm-backup");
    let backup_password = password("password of the backup");
    vault
        .write_backup(&backup, &backup_password, KdfCost::MINIMUM)
        .unwrap();
    vault.change(|contents| contents.hosts.clear()).unwrap();
    let before = vault.contents().clone();
    let backup = cryterm_vault::Backup::open(&backup, &backup_password).unwrap();
    vault.restore(backup).unwrap();
    drop(vault);
    let vault = Vault::unlock_with_secret(dir.path(), &secret).unwrap();
    let contents = vault.contents();
    assert_eq!(contents.hosts.len(), 2);
    assert!(contents.devices == before.devices && contents.sync == before.sync);
    assert!(contents.recovery == before.recovery);
    assert_secrets_open(&vault);
}

#[test]
fn debug_shows_nothing_of_what_joins() {
    let join: JoinSync = join_sync("harbor computer");
    assert_eq!(format!("{:?}", join.keys), "DeviceKeys");
    assert_eq!(format!("{join:?}"), "JoinSync");
}

/// What another device would send for this change.
fn changed_elsewhere(server: &Shared, change: impl FnOnce(&mut Shared)) -> Shared {
    let mut changed = server.clone();
    change(&mut changed);
    changed
}

fn pushes(vault: &Vault) -> u64 {
    vault.contents().devices.last().unwrap().pushes
}

fn port(vault: &Vault) -> u16 {
    vault.contents().hosts[0].port
}

#[test]
fn what_the_server_has_is_merged_and_only_the_rest_is_sent() {
    let dir = tempfile::tempdir().unwrap();
    let Synced {
        mut vault, secret, ..
    } = synced(dir.path());
    let own = pushes(&vault);
    assert_eq!(vault.prepare_push(None).err(), Some(VaultError::WrongKind));
    let upload = vault.prepare_upload().unwrap();
    assert_eq!(pushes(&vault), own + 1);
    let uploaded = vault.open_shared(&stored(&upload)).unwrap();
    assert!(uploaded == vault.contents().shared());
    vault.accept(StateId([1; 16]), uploaded.clone()).unwrap();
    assert!(vault.prepare_push(None).unwrap().is_none());

    // When it was used last is not for the server, and neither are the settings.
    vault
        .change(|contents| {
            contents.hosts[0].last_used = Some(SystemTime::now());
            contents.settings.auto_lock = AutoLock::Never;
        })
        .unwrap();
    assert!(vault.prepare_push(None).unwrap().is_none());

    vault
        .change(|contents| contents.hosts[0].port = 2022)
        .unwrap();
    let other = changed_elsewhere(&uploaded, |server| {
        server.hosts[1].name = "ferry".to_owned();
    });
    vault.accept(StateId([2; 16]), other).unwrap();
    assert_eq!(port(&vault), 2022);
    assert_eq!(vault.contents().hosts[1].name, "ferry");
    assert!(vault.contents().hosts[0].last_used.is_some());
    let push = vault.prepare_push(None).unwrap().unwrap();
    assert_eq!(push.expected, StateId([2; 16]));
    assert_eq!(pushes(&vault), own + 2);

    // A change while it is on its way is still to be sent afterwards.
    vault
        .change(|contents| contents.hosts[0].port = 2023)
        .unwrap();
    vault.pushed(StateId([3; 16])).unwrap();
    drop(vault);
    let mut vault = Vault::unlock_with_secret(dir.path(), &secret).unwrap();
    let push = vault.prepare_push(None).unwrap().unwrap();
    assert_eq!(push.expected, StateId([3; 16]));
    let sent = StoredVault {
        sealed: push.sealed,
        ..stored(&upload)
    };
    assert_eq!(vault.open_shared(&sent).unwrap().hosts[0].port, 2023);
    vault.pushed(StateId([4; 16])).unwrap();
    assert!(vault.prepare_push(None).unwrap().is_none());
}

/// Such as when an old backup of the server has been restored, and another device has
/// gone on from it.
#[test]
fn a_state_beside_the_own_one_undoes_nothing_silently() {
    let dir = tempfile::tempdir().unwrap();
    let Synced { mut vault, .. } = synced(dir.path());
    let upload = vault.prepare_upload().unwrap();
    let old = vault.open_shared(&stored(&upload)).unwrap();
    vault.accept(StateId([1; 16]), old.clone()).unwrap();
    assert_eq!(vault.relation(&old), Relation::Successor);
    vault
        .change(|contents| contents.hosts[0].port = 2022)
        .unwrap();
    vault.prepare_push(None).unwrap().unwrap();
    vault.pushed(StateId([2; 16])).unwrap();
    assert_eq!(vault.relation(&old), Relation::Ancestor);

    let gone_on = changed_elsewhere(&old, |server| {
        server.devices[0].pushes += 1;
        server.hosts[1].name = "ferry".to_owned();
    });
    assert_eq!(vault.relation(&gone_on), Relation::Parallel);
    vault.accept(StateId([3; 16]), gone_on).unwrap();
    let contents = vault.contents();
    assert_eq!(contents.hosts[1].name, "ferry");
    let host = contents.hosts[0].id;
    let mut conflicts = contents.conflicts.iter();
    assert!(conflicts.any(|it| it.other == EntryValue::Host(host, HostValue::Port(2022))));
}

/// The Sync Server does not know the device any more, and cannot tell whether that has
/// arrived.
#[test]
fn what_a_forgotten_device_has_sent_in_vain_stays() {
    let dir = tempfile::tempdir().unwrap();
    let Synced { mut vault, .. } = synced(dir.path());
    let upload = vault.prepare_upload().unwrap();
    let server = vault.open_shared(&stored(&upload)).unwrap();
    vault.accept(StateId([1; 16]), server.clone()).unwrap();
    vault
        .change(|contents| contents.hosts[0].port = 2022)
        .unwrap();
    vault.prepare_push(None).unwrap().unwrap();
    let new = join_sync("harbor computer");
    vault.register_again(new.keys, new.token).unwrap();

    let other = changed_elsewhere(&server, |server| {
        server.hosts[1].name = "ferry".to_owned();
    });
    vault.accept(StateId([2; 16]), other).unwrap();
    assert_eq!(port(&vault), 2022);
    assert_eq!(vault.contents().hosts[1].name, "ferry");
}

#[cfg(unix)]
#[test]
fn a_state_that_cannot_be_saved_does_not_count_as_synced() {
    let dir = tempfile::tempdir().unwrap();
    let Synced { mut vault, .. } = synced(dir.path());
    let server = vault.contents().shared();
    vault.accept(StateId([1; 16]), server.clone()).unwrap();
    let before = vault.contents().clone();
    let other = changed_elsewhere(&server, |server| server.hosts[0].port = 2022);

    let set_mode = |mode| fs::set_permissions(&dir, Permissions::from_mode(mode)).unwrap();
    set_mode(0o500);
    let error = vault.accept(StateId([2; 16]), other.clone()).unwrap_err();
    assert!(matches!(error, VaultError::NotWritten(_)), "{error:?}");
    assert_eq!(vault.contents(), &before);
    set_mode(0o700);
    vault.accept(StateId([2; 16]), other).unwrap();
    assert_eq!(port(&vault), 2022);
}

#[test]
fn a_device_that_is_locked_out_opens_only_with_the_recovery_code() {
    let dir = tempfile::tempdir().unwrap();
    let code = RecoveryCode::random();
    let mut vault = Vault::create_synced(dir.path(), join_sync("laptop"), &code).unwrap();
    let lock_out = |vault: &mut Vault| {
        let mark = |contents: &mut Contents| {
            contents.sync.as_mut().unwrap().is_locked_out = true;
        };
        vault.change(mark).unwrap();
        VaultKey::from_bytes(vault.key().as_bytes())
    };
    let key = lock_out(&mut vault);
    drop(vault);
    let error = Vault::unlock_with_key(dir.path(), &key).unwrap_err();
    assert_eq!(error, VaultError::WrongSecret);

    // The Sync Server has taken it in again as another device.
    let mut vault = Vault::unlock_with_recovery_code(dir.path(), &code).unwrap();
    vault
        .register_again(DeviceKeys::random(), DeviceToken::new([3; 32]))
        .unwrap();
    drop(vault);
    let mut vault = Vault::unlock_with_key(dir.path(), &key).unwrap();

    lock_out(&mut vault);
    vault
        .disable_sync(&password(PASSWORD), KdfCost::MINIMUM)
        .unwrap();
    let key = VaultKey::from_bytes(vault.key().as_bytes());
    drop(vault);
    Vault::unlock_with_key(dir.path(), &key).unwrap();
}
