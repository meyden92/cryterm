#![allow(dead_code, reason = "every test binary uses a part of it")]

pub mod clipboard;
pub mod log;
pub mod network;
pub mod session;
pub mod test_host;

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use cryterm_app::LaunchTarget;
use cryterm_ssh::{SessionTimings, load_private_key};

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

/// A port on this machine and a new key, for the one test that uses this name.
pub fn target(name: &str, port: u16) -> LaunchTarget {
    LaunchTarget {
        host: "127.0.0.1".to_owned(),
        port,
        user: "dev".to_owned(),
        key: load_private_key(&generate_key(name, "")).unwrap(),
        timings: SessionTimings::default(),
    }
}
