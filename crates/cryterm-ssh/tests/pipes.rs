//! Opening a pipe that nobody writes to would wait forever.
#![cfg(unix)]

use std::{path::Path, process::Command, sync::mpsc, thread, time::Duration};

use cryterm_ssh::{KeyError, SshConfigError, load_private_key, read_known_hosts, read_ssh_config};
use tempfile::tempdir;

/// What `read` returns for a pipe.
fn result<T: Send + 'static>(read: fn(&Path) -> T) -> T {
    let folder = tempdir().unwrap();
    let path = folder.path().join("pipe");
    let status = Command::new("mkfifo").arg(&path).status().unwrap();
    assert!(status.success());
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || sender.send(read(&path)));
    let result = receiver.recv_timeout(Duration::from_secs(5));
    result.expect("the pipe is not opened")
}

#[test]
fn known_hosts_is_not_read_from_a_pipe() {
    assert!(result(|path| read_known_hosts(path).is_err()));
}

#[test]
fn a_private_key_is_not_read_from_a_pipe() {
    let error = result(|path| load_private_key(path).err());
    assert_eq!(error, Some(KeyError::Unreadable));
}

#[test]
fn a_config_is_not_read_from_a_pipe() {
    let error = result(|path| read_ssh_config(path).err());
    assert_eq!(error, Some(SshConfigError::Unreadable));
}
