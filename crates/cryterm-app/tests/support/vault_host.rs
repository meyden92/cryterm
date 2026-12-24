use std::ops::{Deref, DerefMut};

use cryterm_ssh::{PrivateKey, SessionTimings, load_private_key, private_key_text};
use cryterm_vault::{
    Contents, Host, HostId, HostLogin, KeyId, Login, SealedSecret, SecretText, SshKey,
};

use super::generate_key;

/// An SSH key for the Vault of a test.
#[derive(Clone)]
pub struct VaultKey {
    pub id: KeyId,
    pub name: String,
    pub key: PrivateKey,
}

impl VaultKey {
    /// A key that is named after its comment.
    pub fn new(key: PrivateKey) -> Self {
        Self {
            id: KeyId::random(),
            name: key.comment().as_str_lossy().to_owned(),
            key,
        }
    }

    /// A new key, for the one test that uses this name.
    pub fn generate(name: &str) -> Self {
        Self::new(load_private_key(&generate_key(name, "")).unwrap())
    }

    /// The same key once more under another name.
    pub fn named(&self, name: &str) -> Self {
        Self {
            id: KeyId::random(),
            name: name.to_owned(),
            key: self.key.clone(),
        }
    }

    fn sealed(&self, seal: impl Fn(&SecretText) -> SealedSecret) -> SshKey {
        let text = SecretText::new(private_key_text(&self.key).to_string());
        SshKey {
            id: self.id,
            name: self.name.clone(),
            algorithm: self.key.algorithm().as_str().to_owned(),
            fingerprint: self.key.fingerprint(Default::default()).to_string(),
            public_key: self.key.public_key().to_openssh().unwrap(),
            private_key: seal(&text),
            created_at: std::time::SystemTime::now(),
            last_used: None,
            deleted_at: None,
        }
    }
}

/// A Host for the Vault of a test, with the key it logs in with.
#[derive(Clone)]
pub struct VaultHost {
    pub host: Host,
    pub key: VaultKey,
    /// Does not belong to the Vault, but some tests need shorter ones.
    pub timings: SessionTimings,
    /// Of its own login, which it has sealed in the Vault.
    password: Option<&'static str>,
}

impl VaultHost {
    /// A Host that is named after its address.
    pub fn new(address: &str, port: u16, user: &str, key: VaultKey) -> Self {
        let host = Host {
            id: HostId::random(),
            name: address.to_owned(),
            address: address.to_owned(),
            port,
            login: HostLogin::Own(Login {
                user: user.to_owned(),
                key: Some(key.id),
                password: None,
            }),
            forwarded_keys: Vec::new(),
            group: None,
            tags: Vec::new(),
            notes: String::new(),
            jump_host: None,
            is_production: false,
            terminal: Default::default(),
            last_used: None,
            deleted_at: None,
        };
        Self {
            host,
            key,
            timings: SessionTimings::default(),
            password: None,
        }
    }

    pub fn named(mut self, name: &str) -> Self {
        self.name = name.to_owned();
        self
    }

    pub fn with_user(mut self, user: &str) -> Self {
        self.login_mut().user = user.to_owned();
        self
    }

    pub fn with_key(mut self, key: VaultKey) -> Self {
        self.login_mut().key = Some(key.id);
        self.key = key;
        self
    }

    pub fn with_password(mut self, password: &'static str) -> Self {
        self.password = Some(password);
        self
    }

    pub fn user(&self) -> &str {
        match &self.host.login {
            HostLogin::Own(login) => &login.user,
            HostLogin::Identity(_) => panic!("has no login of its own"),
        }
    }

    fn login_mut(&mut self) -> &mut Login {
        match &mut self.host.login {
            HostLogin::Own(login) => login,
            HostLogin::Identity(_) => panic!("has no login of its own"),
        }
    }
}

impl Deref for VaultHost {
    type Target = Host;

    fn deref(&self) -> &Host {
        &self.host
    }
}

impl DerefMut for VaultHost {
    fn deref_mut(&mut self) -> &mut Host {
        &mut self.host
    }
}

/// What puts the Hosts into a Vault that seals with `seal`, each key once.
pub fn add(
    mut hosts: Vec<VaultHost>,
    seal: impl Fn(&SecretText) -> SealedSecret,
) -> impl FnOnce(&mut Contents) + Send + 'static {
    let mut keys: Vec<SshKey> = Vec::new();
    for host in &mut hosts {
        if let Some(password) = host.password {
            host.login_mut().password = Some(seal(&SecretText::new(password.to_owned())));
        }
        if keys.iter().all(|key| key.id != host.key.id) {
            keys.push(host.key.sealed(&seal));
        }
    }
    move |contents| {
        contents.keys.extend(keys);
        contents
            .hosts
            .extend(hosts.into_iter().map(|host| host.host));
    }
}
