//! Vaults and Backups that older versions of CryTerm have written.
//!
//! The files in `tests/data` are never written again. If one does not open any
//! more, the app no longer opens the Vaults and Backups of its users.

mod support;

use std::{
    fs,
    time::{Duration, SystemTime},
};

use cryterm_vault::{
    AutoLock, Backup, Contents, HostLogin, KdfCost, KnownHost, RecoveryCode, Settings, Vault,
};
use support::password;

const VERSION_1: &[u8] = include_bytes!("data/version-1.cryterm");
const VERSION_1_PASSWORD: &str = "example password of version 1";
const VERSION_1_RECOVERY_CODE: &str = "YWWT-CZJY-NV1D-A1N1-46ZB-9XA2-GR1F-T83A";

const BACKUP_VERSION_1: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/data/version-1.cryterm-backup"
);
const BACKUP_VERSION_1_PASSWORD: &str = "example password of backup version 1";

fn assert_contents_of_version_1(vault: &Vault) {
    let time = |seconds: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + seconds);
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
        password_entered_at: SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_007),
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
    let (vault, _) = support::create(dir.path());
    let known = serde_json::to_value(support::contents(&vault)).unwrap();
    assert!(serde_json::from_value::<Contents>(known.clone()).is_ok());
    for place in [
        "",
        "/hosts/0",
        "/hosts/1/login/Own",
        "/identities/0",
        "/identities/0/login",
        "/keys/0",
        "/known_hosts/0",
        "/settings",
    ] {
        let mut newer = known.clone();
        newer.pointer_mut(place).unwrap()["new_field"] = true.into();
        assert!(
            serde_json::from_value::<Contents>(newer).is_err(),
            "{place}"
        );
    }
}
