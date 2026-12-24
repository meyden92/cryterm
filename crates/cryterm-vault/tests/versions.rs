//! Vaults and Backups that older versions of CryTerm have written.
//!
//! The files in `tests/data` are never written again. If one does not open any
//! more, the app no longer opens the Vaults and Backups of its users.

mod support;

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use cryterm_sync_protocol::{Blob, DeviceId, StateId, StoredVault, UnlockSecret};
use cryterm_vault::{
    AutoLock, Backspace, Backup, Contents, CursorShape, CursorStyle, Device, EntryId, EntryValue,
    FontSize, ForwardRule, HostLogin, KdfCost, KnownHost, Layout, OwnTerminalSettings,
    RecoveryCode, Removal, RemovalKind, SavedTerminal, Settings, Shortcuts, SnippetValue,
    TerminalFont, TerminalSettings, Theme, Vault, VaultKey, WorkspaceView,
};
use sha2::{Digest, Sha256};
use support::{
    EXAMPLE_CODE, OTHER_PASSWORD, PAST_PASSWORD, SYNCED_PASSWORD, endpoint, nested_layout,
    password, passwords_beside_the_entries, time,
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

const VERSION_3: &[u8] = include_bytes!("data/version-3.cryterm");
const VERSION_3_PASSWORD: &str = "example password of version 3";
const VERSION_3_RECOVERY_CODE: &str = "D4GT-ZQVX-TTSQ-N1AW-PT7D-23D6-9X1V-Z5RR";

const SYNCED_VERSION_3: &[u8] = include_bytes!("data/version-3-synced.cryterm");
const SYNCED_VERSION_3_SECRET: [u8; 32] = [13; 32];
const SYNCED_VERSION_3_RECOVERY_CODE: &str = "EXAM-P1E0-0F0A-SYNC-ED0V-A01T-FR0M-V003";
/// The same Vault as the Sync Server has it.
const SEALED_VERSION_3: &[u8] = include_bytes!("data/version-3-synced.sealed-vault");

const BACKUP_VERSION_3: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/data/version-3.cryterm-backup"
);
const BACKUP_VERSION_3_PASSWORD: &str = "example password of backup version 3";

const BACKUP_VERSION_1: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/data/version-1.cryterm-backup"
);
const BACKUP_VERSION_1_PASSWORD: &str = "example password of backup version 1";

/// The entries that every example file has.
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

/// What is new in version 3, as long as nobody has used it.
fn assert_nothing_of_version_3(contents: &Contents) {
    assert!(contents.workspaces.is_empty());
    assert!(contents.port_forwards.is_empty());
    assert!(contents.snippets.is_empty());
    assert!(contents.risky_patterns.is_empty());
    assert!(contents.terminal == TerminalSettings::default());
    assert!(contents.shortcuts == Shortcuts::default());
    for host in &contents.hosts {
        assert!(!host.is_production);
        assert!(host.terminal == OwnTerminalSettings::default());
    }
}

fn assert_entries_of_version_3(contents: &Contents) {
    let [gatehouse, boathouse] = contents.hosts.as_slice() else {
        panic!("{} hosts", contents.hosts.len());
    };
    assert!(gatehouse.is_production && !boathouse.is_production);
    let own = OwnTerminalSettings {
        theme: Some(Theme::GruvboxLight),
        font: Some(TerminalFont::JetBrainsMono),
        font_size: FontSize::new(20),
        cursor: Some(CursorStyle {
            shape: CursorShape::Underline,
            blinks: false,
        }),
        backspace: Some(Backspace::Delete),
    };
    assert!(gatehouse.terminal == own);
    assert!(boathouse.terminal == OwnTerminalSettings::default());

    let [watch, old_watch] = contents.workspaces.as_slice() else {
        panic!("{} workspaces", contents.workspaces.len());
    };
    assert_eq!(watch.name, "harbor watch");
    assert!(watch.layout == nested_layout(gatehouse.id, boathouse.id));
    assert!(watch.view == WorkspaceView::Focus);
    assert_eq!(watch.deleted_at, None);
    assert_eq!(old_watch.name, "old harbor watch");
    assert!(old_watch.layout == Layout::Terminal(SavedTerminal::LocalShell));
    assert!(old_watch.view == WorkspaceView::Split);
    assert_eq!(old_watch.deleted_at, Some(time(11)));

    let rules = [
        ForwardRule::Local {
            bind: endpoint("127.0.0.1", 5432),
            destination: endpoint("db.example", 5433),
        },
        ForwardRule::Remote {
            bind: endpoint("0.0.0.0", 8080),
            destination: endpoint("localhost", 3000),
        },
        ForwardRule::Dynamic {
            bind: endpoint("127.0.0.1", 1080),
        },
    ];
    let expected = [
        ("harbor database", boathouse.id, true, None),
        ("harbor preview", gatehouse.id, false, None),
        ("harbor proxy", gatehouse.id, true, Some(time(12))),
    ];
    assert_eq!(contents.port_forwards.len(), 3);
    let expected = expected.into_iter().zip(rules);
    for (port_forward, (details, rule)) in contents.port_forwards.iter().zip(expected) {
        let (name, host, reconnects, deleted_at) = details;
        assert_eq!(port_forward.name, name);
        assert_eq!(port_forward.host, host);
        assert_eq!(port_forward.reconnects, reconnects);
        assert_eq!(port_forward.deleted_at, deleted_at);
        assert!(port_forward.rule == rule, "{name}");
    }

    let [log, old_log] = contents.snippets.as_slice() else {
        panic!("{} snippets", contents.snippets.len());
    };
    assert_eq!(log.name, "harbor log");
    assert_eq!(log.command, "cd /srv/harbor\ntail -n [[lines]] harbor.log");
    assert_eq!(log.group.as_deref(), Some("harbor group"));
    let defaults = BTreeMap::from([("lines".to_owned(), "100".to_owned())]);
    assert_eq!(log.defaults, defaults);
    assert_eq!(log.deleted_at, None);
    assert_eq!(old_log.name, "old harbor log");
    assert_eq!(old_log.command, "invented command");
    assert_eq!(old_log.group, None);
    assert!(old_log.defaults.is_empty());
    assert_eq!(old_log.deleted_at, Some(time(13)));

    let patterns = ["harborctl stop", "invented pattern"];
    assert_eq!(contents.risky_patterns, patterns);
    let terminal = TerminalSettings {
        theme: Theme::Nord,
        font: TerminalFont::Installed("invented font".to_owned()),
        font_size: FontSize::new(11).unwrap(),
        cursor: CursorStyle {
            shape: CursorShape::Bar,
            blinks: true,
        },
        backspace: Backspace::ControlH,
    };
    assert!(contents.terminal == terminal);
    let changed = (
        "invented_command".to_owned(),
        Some("cmd-shift-i".to_owned()),
    );
    assert_eq!(contents.shortcuts.mac, BTreeMap::from([changed]));
    let removed = ("invented_command".to_owned(), None);
    assert_eq!(contents.shortcuts.other, BTreeMap::from([removed]));

    // The identity has a change and a Conflict since version 2.
    let entries = [
        EntryId::Identity(contents.identities[0].id),
        EntryId::Workspace(watch.id),
        EntryId::PortForward(contents.port_forwards[0].id),
        EntryId::Snippet(log.id),
    ];
    let changed = contents.history.iter().map(|change| change.before.entry());
    assert!(changed.eq(entries));
    let conflicts = contents.conflicts.iter();
    assert!(conflicts.map(|it| it.other.entry()).eq(entries));
    let command = |value: &EntryValue| match value {
        EntryValue::Snippet(_, SnippetValue::Command(command)) => command.clone(),
        _ => panic!("not a command"),
    };
    let (change, conflict) = (&contents.history[3], &contents.conflicts[3]);
    assert_eq!(command(&change.before), "past harbor command");
    assert_eq!(command(&conflict.other), "other harbor command");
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
    assert_nothing_of_version_3(vault.contents());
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
    assert_nothing_of_version_3(vault.contents());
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
    assert_nothing_of_version_3(vault.contents());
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
        "/workspaces/0/layout/0/Split",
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

#[test]
fn opens_a_vault_of_version_3() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("vault.cryterm"), VERSION_3).unwrap();
    let vault = Vault::unlock(dir.path(), &password(VERSION_3_PASSWORD)).unwrap();
    assert_contents_of_version_1(&vault);
    let contents = vault.contents();
    assert_entries_of_version_3(contents);
    let settings = Settings {
        auto_lock: AutoLock::AfterMinutes(25),
        password_entered_at: time(7),
        programs: BTreeMap::from([("conf".to_owned(), PathBuf::from("/invented/editor"))]),
    };
    assert_eq!(contents.settings, settings);
    let base = contents.sync.as_ref().unwrap().base.as_ref().unwrap();
    assert!(base.shared.workspaces == contents.workspaces);
    assert!(base.shared.port_forwards == contents.port_forwards);
    assert!(base.shared.snippets == contents.snippets);
    drop(vault);

    let code = RecoveryCode::parse(VERSION_3_RECOVERY_CODE).unwrap();
    Vault::reset_password(dir.path(), &code, &password("another password")).unwrap();
}

#[test]
fn opens_a_synced_vault_of_version_3() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("vault.cryterm"), SYNCED_VERSION_3).unwrap();
    let secret = UnlockSecret::new(SYNCED_VERSION_3_SECRET);
    let vault = Vault::unlock_with_secret(dir.path(), &secret).unwrap();
    assert_contents_of_version_1(&vault);
    assert_entries_of_version_3(vault.contents());

    let upload = vault.new_upload().unwrap();
    let stored = StoredVault {
        state: StateId([1; 16]),
        vault_id: upload.vault_id,
        generation: upload.generation,
        sealed: Blob(SEALED_VERSION_3.to_vec()),
        wrap: None,
    };
    assert!(vault.open_shared(&stored).unwrap() == vault.contents().shared());
    drop(vault);
    let code = RecoveryCode::parse(SYNCED_VERSION_3_RECOVERY_CODE).unwrap();
    Vault::unlock_with_recovery_code(dir.path(), &code).unwrap();
}

#[test]
fn restores_a_backup_of_version_3() {
    let dir = tempfile::tempdir().unwrap();
    let backup_password = password(BACKUP_VERSION_3_PASSWORD);
    let backup = Backup::open(BACKUP_VERSION_3.as_ref(), &backup_password).unwrap();
    let new_password = password("another password");
    let (vault, _) =
        Vault::create_from_backup(dir.path(), backup, &new_password, KdfCost::MINIMUM).unwrap();
    assert_contents_of_version_1(&vault);
    assert_entries_of_version_3(vault.contents());
    assert!(vault.contents().settings.programs.is_empty());
}

/// Even if the Vault it goes into had them.
#[test]
fn an_older_backup_brings_no_entries_of_version_3() {
    for (path, backup_password) in [
        (BACKUP_VERSION_1, BACKUP_VERSION_1_PASSWORD),
        (BACKUP_VERSION_2, BACKUP_VERSION_2_PASSWORD),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let open = || Backup::open(path.as_ref(), &password(backup_password)).unwrap();
        let new_password = password("another password");
        let new = dir.path().join("new");
        let (new, _) =
            Vault::create_from_backup(&new, open(), &new_password, KdfCost::MINIMUM).unwrap();
        assert_nothing_of_version_3(new.contents());

        let (mut existing, _) = support::create(&dir.path().join("existing"));
        support::fill_with_sync(&mut existing);
        existing.restore(open()).unwrap();
        let contents = existing.contents();
        assert!(contents.workspaces.is_empty());
        assert!(contents.port_forwards.is_empty());
        assert!(contents.snippets.is_empty());
        // The Backup says nothing about these, so what the user has chosen stays.
        assert!(!contents.risky_patterns.is_empty());
        assert!(contents.terminal == support::terminal_settings());
        assert!(contents.shortcuts == support::shortcuts());
        assert_eq!(contents.settings.programs.len(), 1);
    }
}
