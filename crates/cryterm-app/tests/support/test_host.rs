//! The test host from compose.yaml, which the tests share.

use std::{
    fs::File,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

use cryterm_ssh::load_private_key;
use cryterm_vault::{HostLogin, Login};

use super::vault_host::{VaultHost, VaultKey};

/// What the user `guest` logs in with.
pub const GUEST_PASSWORD: &str = "development-only";

const HOST_KEY: &str = "/etc/ssh/ssh_host_ed25519_key";

/// Access to the test host for as long as it lives.
pub struct TestHost {
    _lock: File,
}

impl TestHost {
    /// Together with other tests.
    pub fn shared() -> Self {
        let lock = lock_file();
        lock.lock_shared().unwrap();
        Self { _lock: lock }
    }

    /// Alone, to change the test host or to read its log.
    pub fn exclusive() -> Self {
        let lock = lock_file();
        lock.lock().unwrap();
        Self { _lock: lock }
    }

    pub fn target(&self) -> VaultHost {
        self.target_with_key(&self.key_path())
    }

    pub fn named(&self, name: &str) -> VaultHost {
        self.target().named(name)
    }

    /// The machine that only the test host can reach, over this Host.
    pub fn hidden(&self, name: &str, jump_host: &VaultHost) -> VaultHost {
        let mut host = self.named(name);
        host.address = "hidden-host".to_owned();
        host.port = 22;
        host.jump_host = Some(jump_host.id);
        host
    }

    /// The user without a key, whose password is still missing.
    pub fn guest(&self) -> VaultHost {
        let mut host = self.target();
        host.login = HostLogin::Own(Login {
            user: "guest".to_owned(),
            key: None,
            password: None,
        });
        host
    }

    pub fn key_path(&self) -> PathBuf {
        project_root().join(".dev/test-host")
    }

    pub fn target_with_key(&self, key: &Path) -> VaultHost {
        let key = load_private_key(key).expect("`just services` has created the key");
        VaultHost::new("127.0.0.1", 52222, "dev", VaultKey::new(key))
    }

    /// The fingerprint according to OpenSSH.
    pub fn fingerprint(&self) -> String {
        let line = in_container(&format!("ssh-keygen -lf {HOST_KEY}.pub"));
        line.split(' ').nth(1).expect("a fingerprint").to_owned()
    }

    /// The public key in the format of OpenSSH.
    pub fn host_key(&self) -> String {
        in_container(&format!("cut -d ' ' -f 1,2 {HOST_KEY}.pub"))
            .trim()
            .to_owned()
    }

    /// The public key of the machine behind the test host.
    pub fn hidden_host_key(&self) -> String {
        let scan = "ssh-keyscan -t ed25519 hidden-host | grep '^hidden-host ' | cut -d ' ' -f 2,3";
        in_container(scan).trim().to_owned()
    }

    /// What sshd has written so far.
    pub fn log(&self) -> String {
        compose(&["logs", "--no-log-prefix", "test-host"])
    }

    /// What sshd has written after the first `start` bytes, once it contains
    /// `text` so many times.
    #[track_caller]
    pub fn wait_for_log(&self, start: usize, text: &str, count: usize) -> String {
        let started = Instant::now();
        loop {
            let log = self.log().split_off(start);
            if log.matches(text).count() >= count {
                return log;
            }
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "waited in vain for {text:?} in the log:\n{log}"
            );
            thread::sleep(Duration::from_millis(100));
        }
    }

    /// Gives the test host another key until the result is dropped.
    pub fn replace_host_key(&self) -> ReplacedHostKey<'_> {
        in_container(&format!(
            "mv {HOST_KEY} /root/key && mv {HOST_KEY}.pub /root/key.pub"
        ));
        let replaced = ReplacedHostKey { _host: self };
        in_container(&format!("ssh-keygen -q -t ed25519 -N '' -f {HOST_KEY}"));
        reload_host_key();
        replaced
    }

    /// Hangs up on everyone who is connected.
    pub fn hang_up(&self) {
        in_container("pkill 'sshd-(session|auth)'");
    }

    /// Stops everything on the test host until the result is dropped. Its
    /// connections stay open, but nothing answers.
    pub fn pause(&self) -> Paused<'_> {
        let paused = Paused { _host: self };
        compose(&["pause", "test-host"]);
        paused
    }
}

pub struct ReplacedHostKey<'a> {
    _host: &'a TestHost,
}

impl Drop for ReplacedHostKey<'_> {
    fn drop(&mut self) {
        in_container(&format!(
            "mv /root/key {HOST_KEY} && mv /root/key.pub {HOST_KEY}.pub"
        ));
        reload_host_key();
    }
}

pub struct Paused<'a> {
    _host: &'a TestHost,
}

impl Drop for Paused<'_> {
    fn drop(&mut self) {
        compose(&["unpause", "test-host"]);
    }
}

/// Makes sshd read its host key again, and waits until it uses it.
fn reload_host_key() {
    in_container("kill -HUP 1");
    let started = Instant::now();
    loop {
        let expected = in_container(&format!("cut -d ' ' -f 2 {HOST_KEY}.pub"));
        let offered = in_container("ssh-keyscan -t ed25519 127.0.0.1 2>/dev/null || true");
        if offered.contains(expected.trim()) {
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "sshd does not use its new key"
        );
        thread::sleep(Duration::from_millis(100));
    }
}

fn in_container(script: &str) -> String {
    compose(&["exec", "-T", "test-host", "sh", "-c", script])
}

/// Runs Docker Compose for the project `cryterm` and returns its output.
fn compose(arguments: &[&str]) -> String {
    let output = Command::new("docker")
        .args(["compose", "--file"])
        .arg(project_root().join("compose.yaml"))
        .args(arguments)
        .output()
        .expect("Docker is installed");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{arguments:?} failed: {stderr}");
    // sshd logs to stderr.
    String::from_utf8_lossy(&output.stdout).into_owned() + &stderr
}

fn project_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn lock_file() -> File {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("test-host.lock");
    File::create(path).unwrap()
}
