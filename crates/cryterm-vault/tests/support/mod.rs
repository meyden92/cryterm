// Every test file uses only a part of this.
#![allow(dead_code)]

use std::{
    path::Path,
    time::{Duration, SystemTime},
};

use cryterm_sync_protocol::{
    Blob, DeviceId, DeviceToken, KeyGeneration, ServerAddress, StateId, UnlockSecret,
};
use cryterm_vault::{
    AutoLock, Base, Conflict, ConflictId, Contents, Device, DeviceKeys, DevicePrivateKey,
    EntryValue, Host, HostId, HostLogin, HostValue, Identity, IdentityId, IdentityValue, JoinSync,
    KdfCost, KeyId, KnownHost, Login, Password, PendingKey, RecoveryCode, RecoveryRecord, Removal,
    RemovalKind, SecretText, Settings, SshKey, SyncRecord, Vault, VaultKey,
};

pub const PASSWORD: &str = "correct horse battery";
pub const PRIVATE_KEY: &str = "invented private key";
pub const HOST_PASSWORD: &str = "invented host password";
pub const IDENTITY_PASSWORD: &str = "invented identity password";
/// Only in the History, in a Conflict, and in what was synced.
pub const PAST_PASSWORD: &str = "invented past password";
pub const OTHER_PASSWORD: &str = "invented other password";
pub const SYNCED_PASSWORD: &str = "invented synced password";
pub const SERVER: &str = "https://sync.example.org";
pub const EXAMPLE_CODE: &str = "YWWT-CZJY-NV1D-A1N1-46ZB-9XA2-GR1F-T83A";

pub fn password(text: &str) -> Password {
    Password::new(text).unwrap()
}

pub fn create(dir: &Path) -> (Vault, RecoveryCode) {
    Vault::create(dir, &password(PASSWORD), KdfCost::MINIMUM).unwrap()
}

fn secret(text: &str) -> SecretText {
    SecretText::new(text.to_owned())
}

pub fn time(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + seconds)
}

/// Something in every field but those for the sync, sealed by `vault`.
pub fn contents(vault: &Vault) -> Contents {
    let (key, identity, jump_host) = (KeyId::random(), IdentityId::random(), HostId::random());
    Contents {
        hosts: vec![
            Host {
                id: jump_host,
                name: "gatehouse".to_owned(),
                address: "gatehouse.example".to_owned(),
                port: 22,
                login: HostLogin::Identity(identity),
                forwarded_keys: vec![key],
                group: Some("harbor group".to_owned()),
                tags: vec!["lighthouse tag".to_owned()],
                notes: "Ask the harbor master\nbefore a restart.".to_owned(),
                jump_host: None,
                last_used: Some(time(1)),
                deleted_at: None,
            },
            Host {
                id: HostId::random(),
                name: "boathouse".to_owned(),
                address: "192.0.2.17".to_owned(),
                port: 2222,
                login: HostLogin::Own(Login {
                    user: "ferryman".to_owned(),
                    key: Some(key),
                    password: Some(vault.seal(&secret(HOST_PASSWORD))),
                }),
                forwarded_keys: Vec::new(),
                group: None,
                tags: Vec::new(),
                notes: String::new(),
                jump_host: Some(jump_host),
                last_used: None,
                deleted_at: Some(time(2)),
            },
        ],
        identities: vec![Identity {
            id: identity,
            name: "harbor crew".to_owned(),
            login: Login {
                user: "bosun".to_owned(),
                key: Some(key),
                password: Some(vault.seal(&secret(IDENTITY_PASSWORD))),
            },
            deleted_at: Some(time(3)),
        }],
        keys: vec![SshKey {
            id: key,
            name: "harbor key".to_owned(),
            algorithm: "ssh-ed25519".to_owned(),
            fingerprint: "SHA256:invented-fingerprint".to_owned(),
            public_key: "ssh-ed25519 invented-public-key".to_owned(),
            private_key: vault.seal(&secret(PRIVATE_KEY)),
            created_at: time(4),
            last_used: Some(time(5)),
            deleted_at: Some(time(6)),
        }],
        known_hosts: vec![KnownHost {
            address: "192.0.2.17".to_owned(),
            port: 2222,
            jump_host: Some(jump_host),
            keys: vec!["ssh-ed25519 invented-host-key".to_owned()],
        }],
        settings: Settings {
            auto_lock: AutoLock::AfterMinutes(25),
            password_entered_at: time(7),
        },
        ..vault.contents().clone()
    }
}

/// Fills the Vault with [`contents`] and something in all other fields.
pub fn fill_with_sync(vault: &mut Vault) {
    let mut current = contents(vault);
    let mut past = current.clone();
    let login = |password| Login {
        user: "bosun".to_owned(),
        key: None,
        password: Some(vault.seal(&secret(password))),
    };
    past.identities[0].login = login(PAST_PASSWORD);

    let mut synced = current.clone();
    synced.identities[0].login = login(SYNCED_PASSWORD);
    synced.conflicts = vec![Conflict {
        id: ConflictId::random(),
        at: SystemTime::UNIX_EPOCH,
        device: None,
        other: EntryValue::Host(
            synced.hosts[0].id,
            HostValue::Login(HostLogin::Own(login(OTHER_PASSWORD))),
        ),
    }];
    let private_key = DevicePrivateKey::random();
    let device = |number, removed| Device {
        id: DeviceId([number; 16]),
        name: format!("harbor computer {number}"),
        public_key: private_key.public_key(),
        added_at: time(8),
        pushes: 3,
        removed,
    };
    current.devices = vec![
        device(1, None),
        device(
            2,
            Some(Removal {
                at: time(9),
                kind: RemovalKind::Lost,
            }),
        ),
    ];
    current.conflicts = vec![Conflict {
        id: ConflictId::random(),
        at: time(10),
        device: Some(DeviceId([2; 16])),
        other: EntryValue::Identity(
            current.identities[0].id,
            IdentityValue::Login(login(OTHER_PASSWORD)),
        ),
    }];
    current.recovery = Some(RecoveryRecord {
        envelope: Blob(vec![1, 2, 3]),
        proof_hash: [4; 32],
    });
    let generation = KeyGeneration {
        number: 1,
        id: [5; 16],
    };
    current.sync = Some(SyncRecord {
        token: DeviceToken::new([6; 32]),
        private_key,
        unlock_secret: UnlockSecret::new([7; 32]),
        base: Some(Base {
            state: StateId([8; 16]),
            shared: synced.shared(),
        }),
        sent: Some(synced.shared()),
        pending_key: Some(PendingKey {
            key: VaultKey::from_bytes(&[9; 32]),
            generation,
            recovery_code: RecoveryCode::parse(EXAMPLE_CODE).unwrap(),
        }),
        is_locked_out: false,
    });
    current.unconfirmed_recovery_code = RecoveryCode::parse(EXAMPLE_CODE);

    vault.change(|contents| *contents = past).unwrap();
    // Gives the identity something in its History.
    vault.change(|contents| *contents = current).unwrap();
}

/// Every password that is only in the places that [`fill_with_sync`] fills.
pub fn passwords_beside_the_entries(vault: &Vault) -> Vec<String> {
    let contents = vault.contents();
    let past = contents.history.iter().map(|change| &change.before);
    let other = contents.conflicts.iter().map(|conflict| &conflict.other);
    let sync = contents.sync.as_ref();
    let shared = sync.into_iter().flat_map(|sync| {
        let base = sync.base.iter().map(|base| &base.shared);
        base.chain(&sync.sent)
    });
    let synced = shared.flat_map(|shared| {
        let other = shared.conflicts.iter().map(|conflict| &conflict.other);
        let logins = shared.identities.iter().map(|identity| &identity.login);
        logins.chain(other.filter_map(login_in))
    });
    past.chain(other)
        .filter_map(login_in)
        .chain(synced)
        .filter_map(|login| login.password.as_ref())
        .map(|sealed| vault.unseal(sealed).unwrap().as_str().to_owned())
        .collect()
}

fn login_in(value: &EntryValue) -> Option<&Login> {
    match value {
        EntryValue::Host(_, HostValue::Login(HostLogin::Own(login)))
        | EntryValue::Identity(_, IdentityValue::Login(login)) => Some(login),
        _ => None,
    }
}

/// What a device needs that has signed in.
pub fn join_sync(device_name: &str) -> JoinSync {
    JoinSync {
        server: ServerAddress::parse(SERVER).unwrap(),
        device_name: device_name.to_owned(),
        keys: DeviceKeys::random(),
        token: DeviceToken::new([10; 32]),
    }
}
