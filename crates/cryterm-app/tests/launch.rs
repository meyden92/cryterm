//! The start arguments. The key files come from ssh-keygen while the tests
//! run, so that no private key is in the repository.

mod support;

use std::{ffi::OsString, process::Command};

use cryterm_app::{LaunchError, LaunchTarget};
use cryterm_ssh::KeyError;
use support::generate_key;

fn parse(args: &[&str]) -> Result<Option<LaunchTarget>, LaunchError> {
    LaunchTarget::from_args(args.iter().map(OsString::from))
}

/// `LaunchTarget` cannot be printed, because it contains a private key.
fn error(args: &[&str]) -> LaunchError {
    parse(args)
        .err()
        .unwrap_or_else(|| panic!("{args:?} are accepted"))
}

#[test]
fn reads_the_target_from_the_arguments() {
    assert!(matches!(parse(&[]), Ok(None)));

    let key = generate_key("launch", "");
    let identity = key.to_str().unwrap();
    let args = ["--user", "dev", "--host", "::1", "--identity", identity];
    let target = parse(&args).unwrap().expect("a target");
    assert_eq!(
        (target.host.as_str(), target.port, target.user.as_str()),
        ("::1", 22, "dev")
    );
    assert_eq!(target.key.algorithm().as_str(), "ssh-ed25519");

    let target = parse(&[&args[..], &["--port", "2222"]].concat());
    assert_eq!(target.unwrap().expect("a target").port, 2222);
}

#[test]
fn names_what_is_wrong_with_the_arguments() {
    let key = generate_key("launch-error", "");
    let identity = ["--identity", key.to_str().unwrap()];
    let complete = [&["--host", "a", "--user", "b"], &identity[..]].concat();
    let with = |more: &[&str]| error(&[&complete, more].concat());

    assert_eq!(
        error(&["--host", "a", "--user", "b"]),
        LaunchError::MissingArgument("--identity")
    );
    assert_eq!(
        error(&[&["--host", "a"], &identity[..]].concat()),
        LaunchError::MissingArgument("--user")
    );
    assert_eq!(
        error(&[&["--user", "b"], &identity[..]].concat()),
        LaunchError::MissingArgument("--host")
    );
    assert_eq!(
        error(&["--port", "22"]),
        LaunchError::MissingArgument("--host")
    );
    assert_eq!(with(&["--port"]), LaunchError::MissingValue("--port"));
    assert_eq!(
        with(&["--password", "x"]),
        LaunchError::UnknownArgument("--password".into())
    );
    for (argument, value) in [
        ("--port", "0"),
        ("--port", "65536"),
        ("--port", "ssh"),
        ("--host", ""),
        ("--user", ""),
    ] {
        assert_eq!(
            with(&[argument, value]),
            LaunchError::InvalidValue {
                argument,
                value: value.into()
            }
        );
    }
}

#[test]
fn ends_with_a_message_when_the_arguments_are_unusable() {
    let missing = support::unused_path("launch-missing");
    let encrypted = generate_key("launch-encrypted", "a passphrase");
    for (path, reason) in [
        (missing, KeyError::NotFound),
        (encrypted, KeyError::PassphraseNeeded),
        (env!("CARGO_TARGET_TMPDIR").into(), KeyError::Unreadable),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_cryterm"))
            .args(["--host", "127.0.0.1", "--user", "dev", "--identity"])
            .arg(&path)
            .output()
            .expect("the binary runs");
        assert_eq!(output.status.code(), Some(2));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(path.to_str().unwrap()), "{stderr}");
        assert!(stderr.contains(&reason.to_string()), "{stderr}");
    }

    let output = Command::new(env!("CARGO_BIN_EXE_cryterm"))
        .args(["--host", "127.0.0.1"])
        .output()
        .expect("the binary runs");
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--user is missing"), "{stderr}");
    assert!(stderr.contains("Usage: cryterm"), "{stderr}");
}

#[cfg(debug_assertions)]
#[test]
fn ends_with_a_message_when_the_key_of_the_example_hosts_is_missing() {
    let path = support::unused_path("example-hosts-missing");
    let output = Command::new(env!("CARGO_BIN_EXE_cryterm"))
        .env("CRYTERM_EXAMPLE_HOSTS", &path)
        .output()
        .expect("the binary runs");
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(path.to_str().unwrap()), "{stderr}");
    assert!(stderr.contains("the file does not exist"), "{stderr}");
}
