//! Vaults and Backups that older versions of CryTerm have written.
//!
//! The files in `tests/data` are never written again. If one does not open any
//! more, the app no longer opens the Vaults and Backups of its users.

mod support;

use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    time::{Duration, SystemTime},
};

use cryterm_sync_protocol::{Blob, DeviceId, StateId, StoredVault, UnlockSecret};
use cryterm_vault::{
    AutoLock, Backup, Contents, Device, EntryId, HostLogin, KdfCost, KnownHost, RecoveryCode,
    Removal, RemovalKind, Settings, Vault, VaultKey,
};
use sha2::{Digest, Sha256};
use support::{
    EXAMPLE_CODE, OTHER_PASSWORD, PAST_PASSWORD, SYNCED_PASSWORD, password,
    passwords_beside_the_entries, time,
};

const VERSION_1: &[u8] = include_bytes!("data/version-1.cryterm");
const VERSION_1_PASSWORD: &str = "example password of version 1";
const VERSION_1_RECOVERY_CODE: &str = "YWWT-CZJY-NV1D-A1N1-46ZB-9XA2-GR1F-T83A";

const VERSION_2: &[u8] = include_bytes!("data/version-2.cryterm");
const VERSION_2_PASSWORD: &str = "example password of version 2";
const VERSION_2_RECOVERY_CODE: &str = "0YHN-V341-E8Z1-FWKK-K1QT-Z58B-38B5-QNER";

const SYNCED_VERSION_2: &[u8] = include_bytes!("data/version-2-synced.cryterm");
const SYNCED_VERSION_2_SECRET: [u8; 32] = [12; 32];
const SYNCED_VERSION_2_RECOVERY_CODE: &str = "EXAM-P1E0-0F0A-SYNC-ED0V-A01T-FR0M-V002";
/// The same Vault as the Sync Server has it.
const SEALED_VERSION_2: &[u8] = include_bytes!("data/version-2-synced.sealed-vault");

const BACKUP_VERSION_2: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/data/version-2.cryterm-backup"
);
const BACKUP_VERSION_2_PASSWORD: &str = "example password of backup version 2";

const BACKUP_VERSION_1: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/data/version-1.cryterm-backup"
);
const BACKUP_VERSION_1_PASSWORD: &str = "example password of backup version 1";

fn assert_contents_of_version_1(vault: &Vault) {
    let text = |secret| vault.unseal(secret).unwrap().as_str().to_owned();
    let contents = vault.contents();

    let [gatehouse, boathouse] = contents.hosts.as_slice() else {
        panic!("{} hosts", contents.hosts.len());
    };
    let [identity] = contents.identities.as_slice() else {
        panic!("{} identities", contents.identities.len());
    };
    let [key] = contents.keys.as_slice() else {
        panic!("{} keys", contents.keys.len());
    };

    assert_eq!(gatehouse.name, "gatehouse");
    assert_eq!(gatehouse.address, "gatehouse.example");
    assert_eq!(gatehouse.port, 22);
    assert_eq!(gatehouse.login, HostLogin::Identity(identity.id));
    assert_eq!(gatehouse.forwarded_keys, [key.id]);
    assert_eq!(gatehouse.group.as_deref(), Some("harbor group"));
    assert_eq!(gatehouse.tags, ["lighthouse tag"]);
    assert_eq!(gatehouse.notes, "Ask the harbor master\nbefore a restart.");
    assert_eq!(gatehouse.jump_host, None);
    assert_eq!(gatehouse.last_used, Some(time(1)));
    assert_eq!(gatehouse.deleted_at, None);

    assert_eq!(boathouse.name, "boathouse");
    assert_eq!(boathouse.address, "192.0.2.17");
    assert_eq!(boathouse.port, 2222);
    let HostLogin::Own(login) = &boathouse.login else {
        panic!("the boathouse has a login of its own");
    };
    assert_eq!(login.user, "ferryman");
    assert_eq!(login.key, Some(key.id));
    assert_eq!(
        login.password.as_ref().map(text).as_deref(),
        Some("invented host password")
    );
    assert_eq!(boathouse.jump_host, Some(gatehouse.id));
    assert_eq!(boathouse.deleted_at, Some(time(2)));

    assert_eq!(identity.name, "harbor crew");
    assert_eq!(identity.login.user, "bosun");
    assert_eq!(identity.login.key, Some(key.id));
    assert_eq!(
        identity.login.password.as_ref().map(text).as_deref(),
        Some("invented identity password")
    );
    assert_eq!(identity.deleted_at, Some(time(3)));

    assert_eq!(key.name, "harbor key");
    assert_eq!(key.algorithm, "ssh-ed25519");
    assert_eq!(key.fingerprint, "SHA256:invented-fingerprint");
    assert_eq!(key.public_key, "ssh-ed25519 invented-public-key");
    assert_eq!(text(&key.private_key), "invented private key");
    assert_eq!(key.created_at, time(4));
    assert_eq!(key.last_used, Some(time(5)));
    assert_eq!(key.deleted_at, Some(time(6)));

    let known_host = KnownHost {
        address: "192.0.2.17".to_owned(),
        port: 2222,
        jump_host: Some(gatehouse.id),
        keys: vec!["ssh-ed25519 invented-host-key".to_owned()],
    };
    assert_eq!(contents.known_hosts, [known_host]);
}

fn assert_settings_of_version_1(vault: &Vault) {
    let settings = Settings {
        auto_lock: AutoLock::AfterMinutes(25),
        password_entered_at: time(7),
        programs: BTreeMap::new(),
    };
    assert_eq!(vault.contents().settings, settings);
}

#[test]
fn opens_a_vault_of_version_1() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("vault.cryterm"), VERSION_1).unwrap();
    let vault = Vault::unlock(dir.path(), &password(VERSION_1_PASSWORD)).unwrap();
    assert_contents_of_version_1(&vault);
    assert_settings_of_version_1(&vault);
    drop(vault);

    let code = RecoveryCode::parse(VERSION_1_RECOVERY_CODE).unwrap();
    let new_password = password("another password");
    let (vault, _) = Vault::reset_password(dir.path(), &code, &new_password).unwrap();
    assert_contents_of_version_1(&vault);
    assert_settings_of_version_1(&vault);
}

#[test]
fn restores_a_backup_of_version_1() {
    let dir = tempfile::tempdir().unwrap();
    let open = || {
        let password = password(BACKUP_VERSION_1_PASSWORD);
        Backup::open(BACKUP_VERSION_1.as_ref(), &password).unwrap()
    };
    let backup = open();
    let created_at = SystemTime::UNIX_EPOCH + Duration::new(1_798_045_734, 455_320_000);
    assert_eq!(backup.created_at(), created_at);
    assert_eq!((backup.hosts(), backup.keys()), (1, 0));

    let new_password = password("another password");
    let (new, _) = Vault::create_from_backup(
        &dir.path().join("new"),
        backup,
        &new_password,
        KdfCost::MINIMUM,
    )
    .unwrap();
    assert_contents_of_version_1(&new);

    let (mut existing, _) = support::create(&dir.path().join("existing"));
    existing.restore(open()).unwrap();
    assert_contents_of_version_1(&existing);
}

/// The History and the Conflict, which a Backup has as well.
fn assert_past_of_version_2(vault: &Vault) {
    let contents = vault.contents();
    let identity = contents.identities[0].id;
    let ([change], [conflict]) = (contents.history.as_slice(), contents.conflicts.as_slice())
    else {
        panic!("one change and one conflict");
    };
    let entry = EntryId::Identity(identity);
    assert_eq!((change.before.entry(), change.device), (entry, None));
    assert_eq!(conflict.other.entry(), entry);
    assert_eq!(conflict.at, time(10));
    assert_eq!(conflict.device, Some(DeviceId([2; 16])));
}

#[test]
fn opens_a_vault_of_version_2() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("vault.cryterm"), VERSION_2).unwrap();
    let vault = Vault::unlock(dir.path(), &password(VERSION_2_PASSWORD)).unwrap();
    // The entries are the same as in version 1.
    assert_contents_of_version_1(&vault);
    assert_settings_of_version_1(&vault);
    assert_past_of_version_2(&vault);
    let [past, other, synced] = [PAST_PASSWORD, OTHER_PASSWORD, SYNCED_PASSWORD];
    assert_eq!(
        passwords_beside_the_entries(&vault),
        [past, other, synced, other, synced, other]
    );

    let contents = vault.contents();
    let sync = contents.sync.as_ref().unwrap();
    let public_key = sync.private_key.public_key();
    let device = |number, removed| Device {
        id: DeviceId([number; 16]),
        name: format!("harbor computer {number}"),
        public_key,
        added_at: time(8),
        pushes: 3,
        removed,
    };
    let lost = Removal {
        at: time(9),
        kind: RemovalKind::Lost,
    };
    assert!(contents.devices == [device(1, None), device(2, Some(lost))]);
    let recovery = contents.recovery.as_ref().unwrap();
    assert_eq!(recovery.envelope, Blob(vec![1, 2, 3]));
    assert_eq!(recovery.proof_hash, [4; 32]);
    assert_eq!(sync.token.expose(), &[6; 32]);
    assert_eq!(sync.unlock_secret.expose(), &[7; 32]);
    assert_eq!(sync.base.as_ref().unwrap().state, StateId([8; 16]));
    let pending = sync.pending_key.as_ref().unwrap();
    assert_eq!(pending.key.as_bytes(), &[9; 32]);
    assert_eq!(
        (pending.generation.number, pending.generation.id),
        (1, [5; 16])
    );
    let unconfirmed = contents.unconfirmed_recovery_code.as_ref().unwrap();
    for code in [&pending.recovery_code, unconfirmed] {
        assert_eq!(code.groups().join("-"), EXAMPLE_CODE);
    }
    drop(vault);

    let code = RecoveryCode::parse(VERSION_2_RECOVERY_CODE).unwrap();
    Vault::reset_password(dir.path(), &code, &password("another password")).unwrap();
}

#[test]
fn opens_a_synced_vault_of_version_2() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("vault.cryterm"), SYNCED_VERSION_2).unwrap();
    let secret = UnlockSecret::new(SYNCED_VERSION_2_SECRET);
    let vault = Vault::unlock_with_secret(dir.path(), &secret).unwrap();
    assert_contents_of_version_1(&vault);
    assert_settings_of_version_1(&vault);
    let contents = vault.contents();
    let [device] = contents.devices.as_slice() else {
        panic!("one device");
    };
    assert_eq!((device.id, device.pushes), (DeviceId([1; 16]), 0));
    assert_eq!(device.name, "harbor computer");
    let sync = contents.sync.as_ref().unwrap();
    assert_eq!(sync.token.expose(), &[10; 32]);
    assert_eq!(sync.private_key.public_key(), device.public_key);
    assert!(sync.unlock_secret == secret);

    let upload = vault.new_upload().unwrap();
    let stored = StoredVault {
        state: StateId([1; 16]),
        vault_id: upload.vault_id,
        generation: upload.generation,
        sealed: Blob(SEALED_VERSION_2.to_vec()),
        wrap: None,
    };
    assert!(vault.open_shared(&stored).unwrap() == contents.shared());
    // The Sync Server compares with what it got when the Vault was new.
    let code = RecoveryCode::parse(SYNCED_VERSION_2_RECOVERY_CODE).unwrap();
    let hash: [u8; 32] = Sha256::digest(code.proof(vault.id()).expose()).into();
    assert_eq!(upload.recovery_proof_hash, hash);
    drop(vault);
    Vault::unlock_with_recovery_code(dir.path(), &code).unwrap();
}

#[test]
fn restores_a_backup_of_version_2() {
    let dir = tempfile::tempdir().unwrap();
    let backup_password = password(BACKUP_VERSION_2_PASSWORD);
    let backup = Backup::open(BACKUP_VERSION_2.as_ref(), &backup_password).unwrap();
    let new_password = password("another password");
    let (vault, _) =
        Vault::create_from_backup(dir.path(), backup, &new_password, KdfCost::MINIMUM).unwrap();
    assert_contents_of_version_1(&vault);
    assert_past_of_version_2(&vault);
    assert_eq!(
        passwords_beside_the_entries(&vault),
        [PAST_PASSWORD, OTHER_PASSWORD]
    );
}

fn old_vaults(dir: &Path) -> Vec<Vec<u8>> {
    let paths = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path());
    paths
        .filter(|path| path.extension().is_some_and(|extension| extension == "old"))
        .map(|path| fs::read(path).unwrap())
        .collect()
}

/// The app knows neither the password nor the code while it converts, and both
/// have to open the Vault afterwards.
#[test]
fn a_change_converts_a_vault_of_version_1() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vault.cryterm");
    fs::write(&path, VERSION_1).unwrap();
    let version_1_password = password(VERSION_1_PASSWORD);
    let mut vault = Vault::unlock(dir.path(), &version_1_password).unwrap();
    assert_eq!(fs::read(&path).unwrap(), VERSION_1);
    for _ in 0..2 {
        vault.change(|_| ()).unwrap();
        assert_eq!(fs::read(&path).unwrap()[7..9], [3, 0]);
        // Until the new one has been opened.
        assert_eq!(old_vaults(dir.path()), [VERSION_1]);
    }
    let key = VaultKey::from_bytes(vault.key().as_bytes());
    drop(vault);

    let vault = Vault::unlock(dir.path(), &version_1_password).unwrap();
    assert_contents_of_version_1(&vault);
    assert_settings_of_version_1(&vault);
    assert!(old_vaults(dir.path()).is_empty());
    drop(vault);
    Vault::unlock_with_key(dir.path(), &key).unwrap();
    let code = RecoveryCode::parse(VERSION_1_RECOVERY_CODE).unwrap();
    let new_password = password("another password");
    let (vault, _) = Vault::reset_password(dir.path(), &code, &new_password).unwrap();
    assert_contents_of_version_1(&vault);
}

#[test]
fn a_conversion_cut_short_leaves_the_vault_of_version_1() {
    let dir = tempfile::tempdir().unwrap();
    // The new Vault was not there yet.
    fs::write(dir.path().join("vault.cryterm.1.old"), VERSION_1).unwrap();
    let vault = Vault::unlock(dir.path(), &password(VERSION_1_PASSWORD)).unwrap();
    assert_contents_of_version_1(&vault);
}

#[test]
fn a_new_password_converts_a_vault_of_version_1() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("vault.cryterm"), VERSION_1).unwrap();
    let mut vault = Vault::unlock(dir.path(), &password(VERSION_1_PASSWORD)).unwrap();
    let new_password = password("another password");
    vault.change_password(&new_password).unwrap();
    assert_eq!(old_vaults(dir.path()), [VERSION_1]);
    vault.change(|_| ()).unwrap();
    assert_eq!(old_vaults(dir.path()), [VERSION_1]);
    drop(vault);
    let vault = Vault::unlock(dir.path(), &new_password).unwrap();
    assert_contents_of_version_1(&vault);
    assert!(old_vaults(dir.path()).is_empty());
}

/// The example file can hold only one of them.
#[test]
fn reads_every_auto_lock_of_version_1() {
    for (json, auto_lock) in [
        (r#"{"AfterMinutes":10}"#, AutoLock::AfterMinutes(10)),
        (r#""WhenQuitting""#, AutoLock::WhenQuitting),
        (r#""Never""#, AutoLock::Never),
    ] {
        assert_eq!(serde_json::from_str::<AutoLock>(json).unwrap(), auto_lock);
    }
}

/// Dropping it silently would delete it at the next save.
#[test]
fn refuses_a_field_it_does_not_know() {
    let dir = tempfile::tempdir().unwrap();
    let (mut vault, _) = support::create(dir.path());
    support::fill_with_sync(&mut vault);
    let known = serde_json::to_value(vault.contents()).unwrap();
    assert!(serde_json::from_value::<Contents>(known.clone()).is_ok());
    for place in [
        "",
        "/hosts/0",
        "/hosts/1/login/Own",
        "/identities/0",
        "/identities/0/login",
        "/keys/0",
        "/hosts/0/terminal",
        "/hosts/0/terminal/cursor",
        "/workspaces/0",
        "/workspaces/0/layout/Split",
        "/workspaces/0/layout/Split/parts/0",
        "/port_forwards/0",
        "/port_forwards/0/rule/Local",
        "/port_forwards/0/rule/Local/bind",
        "/snippets/0",
        "/terminal",
        "/terminal/cursor",
        "/shortcuts",
        "/known_hosts/0",
        "/settings",
        "/devices/1",
        "/devices/1/removed",
        "/conflicts/0",
        "/conflicts/0/other/Identity/1/Login",
        "/history/0",
        "/recovery",
        "/sync",
        "/sync/base",
        "/sync/base/shared",
        "/sync/sent",
        "/sync/pending_key",
    ] {
        let mut newer = known.clone();
        newer.pointer_mut(place).unwrap()["new_field"] = true.into();
        assert!(
            serde_json::from_value::<Contents>(newer).is_err(),
            "{place}"
        );
    }
}
