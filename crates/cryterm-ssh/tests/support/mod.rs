use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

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
