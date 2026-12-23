#![allow(dead_code, reason = "every test binary uses a part of it")]

pub mod clipboard;
pub mod log;
pub mod network;
pub mod session;
pub mod test_host;
pub mod vault_host;

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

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

/// A Host at a port on this machine with a new key, for the one test that uses
/// this name.
pub fn target(name: &str, port: u16) -> VaultHost {
    VaultHost::new("127.0.0.1", port, "dev", VaultKey::generate(name))
}
