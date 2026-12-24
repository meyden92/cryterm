#![allow(dead_code, reason = "every test binary uses a part of it")]

pub mod clipboard;
pub mod files;
pub mod forwards;
pub mod key_store;
pub mod log;
pub mod login_host;
pub mod network;
pub mod quick_unlock;
pub mod session;
pub mod splits;
pub mod sync;
pub mod test_host;
pub mod vault_host;

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use tempfile::TempDir;
use vault_host::{VaultHost, VaultKey};

/// A path without a file, for the one test that uses this name.
pub fn unused_path(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_file(&path);
    path
}

pub fn generate_key(name: &str, passphrase: &str) -> PathBuf {
    let path = unused_path(name);
    let status = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-C", "test", "-N", passphrase, "-f"])
        .arg(&path)
        .status()
        .expect("ssh-keygen runs");
    assert!(status.success());
    path
}

/// Runs ssh-keygen for a new file in the folder, with `name` as its comment.
pub fn key_file(dir: &TempDir, name: &str, kind: &str, passphrase: &str) -> PathBuf {
    let path = dir.path().join(name);
    let status = Command::new("ssh-keygen")
        .args(["-q", "-t", kind, "-C", name, "-N", passphrase, "-f"])
        .arg(&path)
        .status()
        .expect("ssh-keygen runs");
    assert!(status.success());
    path
}

/// What ssh-keygen derives from a private key, or `None` if it cannot read it
/// with this passphrase.
pub fn public_key_of(path: &Path, passphrase: &str) -> Option<String> {
    let output = Command::new("ssh-keygen")
        .args(["-y", "-P", passphrase, "-f"])
        .arg(path)
        .output()
        .expect("ssh-keygen runs");
    let public = String::from_utf8(output.stdout).unwrap();
    output.status.success().then(|| public.trim().to_owned())
}

/// A Host at a port on this machine with a new key, for the one test that uses
/// this name.
pub fn target(name: &str, port: u16) -> VaultHost {
    VaultHost::new("127.0.0.1", port, "dev", VaultKey::generate(name))
}
