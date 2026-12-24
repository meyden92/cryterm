// Every test file uses only a part of this.
#![allow(dead_code)]

use std::{
    path::Path,
    time::{Duration, SystemTime},
};

use cryterm_vault::{
    AutoLock, Contents, Host, HostId, HostLogin, Identity, IdentityId, KdfCost, KeyId, KnownHost,
    Login, Password, RecoveryCode, SecretText, Settings, SshKey, Vault,
};

pub const PASSWORD: &str = "correct horse battery";
pub const PRIVATE_KEY: &str = "invented private key";
pub const HOST_PASSWORD: &str = "invented host password";
pub const IDENTITY_PASSWORD: &str = "invented identity password";

pub fn password(text: &str) -> Password {
    Password::new(text).unwrap()
}

pub fn create(dir: &Path) -> (Vault, RecoveryCode) {
    Vault::create(dir, &password(PASSWORD), KdfCost::MINIMUM).unwrap()
}

fn secret(text: &str) -> SecretText {
    SecretText::new(text.to_owned())
}

/// Something in every field, sealed by `vault`.
pub fn contents(vault: &Vault) -> Contents {
    let time = |seconds: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + seconds);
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
    }
}
