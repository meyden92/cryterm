#![allow(dead_code, reason = "every test binary uses a part of it")]

pub mod forward_host;

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};

use cryterm_ssh::{Hop, Login, SessionOptions, SessionTimings, WindowSize, load_private_key};

/// A path without a file, for the one test that uses this name.
pub fn unused_path(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_file(&path);
    path
}

/// Runs ssh-keygen, so that no private key is in the repository.
pub fn generate_key(name: &str, arguments: &[&str]) -> PathBuf {
    let path = unused_path(name);
    let status = Command::new("ssh-keygen")
        .args(["-q", "-C", "test", "-f"])
        .arg(&path)
        .args(arguments)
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

/// Options for a session with a server on this machine.
pub fn options(port: u16, key: &Path) -> SessionOptions {
    SessionOptions {
        jump_hosts: Vec::new(),
        target: Hop {
            host: "127.0.0.1".to_owned(),
            port,
            login: Login {
                user: "test".to_owned(),
                key: Some(Arc::new(load_private_key(key).unwrap())),
                password: None,
            },
            known_host_keys: Vec::new(),
        },
        forwarded_keys: Vec::new(),
        size: WindowSize {
            columns: 80,
            rows: 24,
            pixel_width: 0,
            pixel_height: 0,
        },
        erase: 0x08,
        timings: SessionTimings::default(),
    }
}
