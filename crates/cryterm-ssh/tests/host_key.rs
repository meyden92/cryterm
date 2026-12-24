//! Host keys as text in the format of OpenSSH.

mod support;

use std::fs;

use cryterm_ssh::HostKey;
use support::generate_key;

/// The line in the `.pub` file of a new key, which ends with a comment.
fn public_key(name: &str, arguments: &[&str]) -> String {
    let path = generate_key(name, &[arguments, &["-N", ""]].concat());
    let line = fs::read_to_string(path.with_extension("pub")).unwrap();
    line.trim().to_owned()
}

#[test]
fn writes_what_it_has_read() {
    for (kind, size) in [
        ("ed25519", "256"),
        ("ecdsa", "256"),
        ("ecdsa", "384"),
        ("ecdsa", "521"),
        ("rsa", "2048"),
    ] {
        let line = public_key(&format!("text-{kind}-{size}"), &["-t", kind, "-b", size]);
        let bare = line.strip_suffix(" test").unwrap();
        let key = HostKey::from_openssh(&line).unwrap();
        assert_eq!(key.to_openssh(), bare);
        assert_eq!(HostKey::from_openssh(bare).unwrap(), key);
        assert_eq!(key.key_type(), line.split(' ').next().unwrap());
    }
}

#[test]
fn refuses_a_damaged_text() {
    let line = public_key("text-damaged", &["-t", "ed25519"]);
    let bare = line.strip_suffix(" test").unwrap();
    let texts = [
        "",
        "ssh-ed25519",
        "not a key",
        &bare[..bare.len() - 8],
        &bare.replace("ssh-ed25519", "ssh-rsa"),
        // Of a security key, which CryTerm cannot ask a Host for.
        "sk-ssh-ed25519@openssh.com \
         AAAAGnNrLXNzaC1lZDI1NTE5QG9wZW5zc2guY29tAAAAIAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABHNzaDo=",
    ];
    for text in texts {
        assert!(HostKey::from_openssh(text).is_err(), "{text:?}");
    }
}
