// Every test file uses only a part of this.
#![allow(dead_code)]

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use cryterm_sync_protocol::{
    Blob, DeviceId, DeviceToken, KeyGeneration, ServerAddress, StateId, UnlockSecret,
};
use cryterm_vault::{
    AutoLock, Backspace, Base, Conflict, ConflictId, Contents, CursorShape, CursorStyle, Device,
    DeviceKeys, DevicePrivateKey, Endpoint, EntryValue, FontSize, ForwardRule, Host, HostId,
    HostLogin, HostValue, Identity, IdentityId, IdentityValue, JoinSync, KdfCost, KeyId, KnownHost,
    Layout, LayoutPart, Login, OwnTerminalSettings, Password, PendingKey, PortForward,
    PortForwardId, PortForwardValue, RecoveryCode, RecoveryRecord, Removal, RemovalKind,
    SavedTerminal, SecretText, Settings, Shortcuts, Snippet, SnippetId, SnippetValue, SplitAxis,
    SshKey, SyncRecord, TerminalFont, TerminalSettings, Theme, Vault, VaultKey, Workspace,
    WorkspaceId, WorkspaceValue, WorkspaceView,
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

pub fn endpoint(address: &str, port: u16) -> Endpoint {
    Endpoint {
        address: address.to_owned(),
        port,
    }
}

pub fn split<const N: usize>(
    axis: SplitAxis,
    parts: [(u16, Layout<SavedTerminal>); N],
) -> Layout<SavedTerminal> {
    let parts = parts.map(|(share, layout)| LayoutPart { share, layout });
    Layout::Split {
        axis,
        parts: parts.into(),
    }
}

/// One terminal beside two others.
pub fn nested_layout(first: HostId, second: HostId) -> Layout<SavedTerminal> {
    let second = Layout::Terminal(SavedTerminal::Host(second));
    let shell = Layout::Terminal(SavedTerminal::LocalShell);
    let right = split(SplitAxis::Vertical, [(700, second), (300, shell)]);
    let first = Layout::Terminal(SavedTerminal::Host(first));
    split(SplitAxis::Horizontal, [(400, first), (600, right)])
}

pub fn own_terminal_settings() -> OwnTerminalSettings {
    OwnTerminalSettings {
        theme: Some(Theme::GruvboxLight),
        font: Some(TerminalFont::JetBrainsMono),
        font_size: FontSize::new(20),
        cursor: Some(CursorStyle {
            shape: CursorShape::Underline,
            blinks: false,
        }),
        backspace: Some(Backspace::Delete),
    }
}

pub fn terminal_settings() -> TerminalSettings {
    TerminalSettings {
        theme: Theme::Nord,
        font: TerminalFont::Installed("invented font".to_owned()),
        font_size: FontSize::new(11).unwrap(),
        cursor: CursorStyle {
            shape: CursorShape::Bar,
            blinks: true,
        },
        backspace: Backspace::ControlH,
    }
}

/// One that is changed and one that is removed.
pub fn shortcuts() -> Shortcuts {
    Shortcuts {
        mac: BTreeMap::from([(
            "invented_command".to_owned(),
            Some("cmd-shift-i".to_owned()),
        )]),
        other: BTreeMap::from([("invented_command".to_owned(), None)]),
    }
}

pub fn port_forwards(jump_host: HostId, host: HostId) -> [PortForward; 3] {
    let port_forward = |name: &str, host, rule| PortForward {
        id: PortForwardId::random(),
        name: name.to_owned(),
        host,
        rule,
        reconnects: true,
        deleted_at: None,
    };
    let local = ForwardRule::Local {
        bind: endpoint("127.0.0.1", 5432),
        destination: endpoint("db.example", 5433),
    };
    let remote = ForwardRule::Remote {
        bind: endpoint("0.0.0.0", 8080),
        destination: endpoint("localhost", 3000),
    };
    let dynamic = ForwardRule::Dynamic {
        bind: endpoint("127.0.0.1", 1080),
    };
    [
        port_forward("harbor database", host, local),
        PortForward {
            reconnects: false,
            ..port_forward("harbor preview", jump_host, remote)
        },
        PortForward {
            deleted_at: Some(time(12)),
            ..port_forward("harbor proxy", jump_host, dynamic)
        },
    ]
}

pub fn snippets() -> [Snippet; 2] {
    [
        Snippet {
            id: SnippetId::random(),
            name: "harbor log".to_owned(),
            command: "cd /srv/harbor\ntail -n [[lines]] harbor.log".to_owned(),
            group: Some("harbor group".to_owned()),
            defaults: BTreeMap::from([("lines".to_owned(), "100".to_owned())]),
            deleted_at: None,
        },
        Snippet {
            id: SnippetId::random(),
            name: "old harbor log".to_owned(),
            command: "invented command".to_owned(),
            group: None,
            defaults: BTreeMap::new(),
            deleted_at: Some(time(13)),
        },
    ]
}

/// Something in every field but those for the sync, sealed by `vault`.
pub fn contents(vault: &Vault) -> Contents {
    let (key, identity, jump_host) = (KeyId::random(), IdentityId::random(), HostId::random());
    let host = HostId::random();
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
                is_production: true,
                terminal: own_terminal_settings(),
                last_used: Some(time(1)),
                deleted_at: None,
            },
            Host {
                id: host,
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
                is_production: false,
                terminal: OwnTerminalSettings::default(),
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
        workspaces: vec![
            Workspace {
                id: WorkspaceId::random(),
                name: "harbor watch".to_owned(),
                layout: nested_layout(jump_host, host),
                view: WorkspaceView::Focus,
                deleted_at: None,
            },
            Workspace {
                id: WorkspaceId::random(),
                name: "old harbor watch".to_owned(),
                layout: Layout::Terminal(SavedTerminal::LocalShell),
                view: WorkspaceView::Split,
                deleted_at: Some(time(11)),
            },
        ],
        port_forwards: port_forwards(jump_host, host).into(),
        snippets: snippets().into(),
        known_hosts: vec![KnownHost {
            address: "192.0.2.17".to_owned(),
            port: 2222,
            jump_host: Some(jump_host),
            keys: vec!["ssh-ed25519 invented-host-key".to_owned()],
        }],
        risky_patterns: ["harborctl stop", "invented pattern"]
            .map(str::to_owned)
            .into(),
        terminal: terminal_settings(),
        shortcuts: shortcuts(),
        settings: Settings {
            auto_lock: AutoLock::AfterMinutes(25),
            password_entered_at: time(7),
            programs: BTreeMap::from([("conf".to_owned(), PathBuf::from("/invented/editor"))]),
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
    past.workspaces[0].layout = Layout::Terminal(SavedTerminal::Host(past.hosts[1].id));
    past.port_forwards[0].rule = past.port_forwards[2].rule.clone();
    past.snippets[0].command = "past harbor command".to_owned();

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
    let first = Layout::Terminal(SavedTerminal::Host(current.hosts[0].id));
    let others = [
        EntryValue::Identity(
            current.identities[0].id,
            IdentityValue::Login(login(OTHER_PASSWORD)),
        ),
        EntryValue::Workspace(current.workspaces[0].id, WorkspaceValue::Layout(first)),
        EntryValue::PortForward(
            current.port_forwards[0].id,
            PortForwardValue::Rule(current.port_forwards[1].rule.clone()),
        ),
        EntryValue::Snippet(
            current.snippets[0].id,
            SnippetValue::Command("other harbor command".to_owned()),
        ),
    ];
    let conflicts = others.map(|other| Conflict {
        id: ConflictId::random(),
        at: time(10),
        device: Some(DeviceId([2; 16])),
        other,
    });
    current.conflicts = conflicts.into();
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
