mod support;

use std::{fs, path::Path};

use cryterm_ssh::{KeyError, load_private_key};
use support::{generate_key, unused_path};

fn error(path: &Path) -> KeyError {
    load_private_key(path).expect_err("not a usable key")
}

#[test]
fn loads_the_supported_key_types() {
    for (name, kind, size, algorithm) in [
        ("ed25519", "ed25519", "256", "ssh-ed25519"),
        ("ecdsa", "ecdsa", "256", "ecdsa-sha2-nistp256"),
        ("rsa", "rsa", "2048", "ssh-rsa"),
    ] {
        let path = generate_key(name, &["-t", kind, "-b", size, "-N", ""]);
        let key = load_private_key(&path).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(key.algorithm().as_str(), algorithm);
    }
}

#[test]
fn tells_apart_why_a_key_cannot_be_used() {
    assert_eq!(error(&unused_path("missing")), KeyError::NotFound);
    // A directory exists, but has no content to read.
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR"));
    assert_eq!(error(directory), KeyError::Unreadable);

    let encrypted = generate_key("encrypted", &["-t", "ed25519", "-N", "a passphrase"]);
    assert_eq!(error(&encrypted), KeyError::Encrypted);

    let pem = generate_key("pem", &["-t", "rsa", "-b", "2048", "-m", "PEM", "-N", ""]);
    assert_eq!(error(&pem), KeyError::Unsupported);
    let public = generate_key("public", &["-t", "ed25519", "-N", ""]).with_extension("pub");
    assert_eq!(error(&public), KeyError::Unsupported);
    let binary = unused_path("binary");
    fs::write(&binary, [0xff, 0x00, 0xfe]).unwrap();
    assert_eq!(error(&binary), KeyError::Unsupported);
}
