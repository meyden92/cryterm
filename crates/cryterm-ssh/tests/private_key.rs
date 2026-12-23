mod support;

use std::{fs, path::Path};

use cryterm_ssh::{
    KeyError, generate_private_key, load_private_key, parse_private_key, private_key_fingerprint,
    private_key_text, read_key_file,
};
use support::{generate_key, public_key_of, unused_path};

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
    assert_eq!(error(&encrypted), KeyError::PassphraseNeeded);
    let text = fs::read_to_string(&encrypted).unwrap();
    assert!(parse_private_key(&text, Some("a passphrase")).is_ok());

    let pem = generate_key("pem", &["-t", "rsa", "-b", "2048", "-m", "PEM", "-N", ""]);
    assert_eq!(error(&pem), KeyError::Unsupported);
    let text = fs::read_to_string(&pem).unwrap();
    assert_eq!(private_key_fingerprint(&text), None);
    let public = generate_key("public", &["-t", "ed25519", "-N", ""]).with_extension("pub");
    assert_eq!(error(&public), KeyError::Unsupported);
    let binary = unused_path("binary");
    fs::write(&binary, [0xff, 0x00, 0xfe]).unwrap();
    assert_eq!(error(&binary), KeyError::Unsupported);
}

#[test]
fn reads_text_with_the_right_passphrase_only() {
    for (name, kind, size) in [
        ("text-ed25519", "ed25519", "256"),
        ("text-ecdsa", "ecdsa", "521"),
        ("text-rsa", "rsa", "2048"),
    ] {
        let path = generate_key(name, &["-t", kind, "-b", size, "-N", "a passphrase"]);
        let text = fs::read_to_string(&path).unwrap();
        let error = |passphrase| parse_private_key(&text, passphrase).expect_err(name);
        assert_eq!(error(None), KeyError::PassphraseNeeded);
        let key = parse_private_key(&text, Some("a passphrase")).unwrap();
        let fingerprint = key.fingerprint(Default::default()).to_string();
        assert_eq!(private_key_fingerprint(&text), Some(fingerprint));
        assert_eq!(error(Some("another one")), KeyError::WrongPassphrase);
        assert_eq!(error(Some("")), KeyError::WrongPassphrase);

        let key = parse_private_key(&text, Some("a passphrase")).expect(name);
        let public = fs::read_to_string(path.with_extension("pub")).unwrap();
        assert_eq!(key.public_key().to_openssh().unwrap(), public.trim());
    }
}

#[test]
fn reads_pasted_text() {
    let path = generate_key("pasted", &["-t", "ed25519", "-N", ""]);
    let text = fs::read_to_string(path).unwrap();
    assert!(parse_private_key(text.trim(), None).is_ok());
    let windows = format!("\r\n  {}\r\n\r\n", text.replace('\n', "\r\n"));
    assert!(parse_private_key(&windows, None).is_ok());
    // A passphrase that is not needed does no harm.
    assert!(parse_private_key(&text, Some("a passphrase")).is_ok());
    for text in ["", "not a key", &text[..text.len() / 2]] {
        let error = parse_private_key(text, None).expect_err("not a key");
        assert_eq!(error, KeyError::Unsupported);
    }
}

#[test]
fn generates_a_key_that_openssh_reads() {
    let key = generate_private_key();
    assert_eq!(key.algorithm().as_str(), "ssh-ed25519");
    assert_ne!(key.public_key(), generate_private_key().public_key());

    let path = generate_key("generated", &["-t", "ed25519", "-N", ""]);
    // Over the file of another key, because ssh-keygen insists on its rights.
    fs::write(&path, private_key_text(&key)).unwrap();
    assert_eq!(
        public_key_of(&path, "").as_deref(),
        Some(key.public_key().to_openssh().unwrap().as_str())
    );
}

#[test]
fn refuses_a_file_that_is_too_large_for_a_key() {
    let path = generate_key("large", &["-t", "ed25519", "-N", ""]);
    let text = fs::read_to_string(&path).unwrap();
    fs::write(&path, text + &" ".repeat(1 << 20)).unwrap();
    assert_eq!(error(&path), KeyError::Unsupported);
}

#[test]
fn hands_out_the_text_of_a_key_file_for_a_passphrase() {
    let path = generate_key("file-text", &["-t", "ed25519", "-N", "a passphrase"]);
    let text = read_key_file(&path).unwrap();
    assert!(parse_private_key(&text, Some("a passphrase")).is_ok());

    assert_eq!(
        read_key_file(&unused_path("file-text-missing")),
        Err(KeyError::NotFound)
    );
    fs::write(&path, [0xff, 0x00, 0xfe]).unwrap();
    assert_eq!(read_key_file(&path), Err(KeyError::Unsupported));
    fs::write(&path, " ".repeat((1 << 20) + 1)).unwrap();
    assert_eq!(read_key_file(&path), Err(KeyError::Unsupported));
}

/// A line break would put a second line into `authorized_keys`.
#[test]
fn keeps_the_comment_on_one_line() {
    let mut key = generate_private_key();
    key.set_comment("me@laptop\nssh-ed25519 another-key");
    let key = parse_private_key(&private_key_text(&key), None).unwrap();
    let public = key.public_key().to_openssh().unwrap();
    assert!(
        public.ends_with(" me@laptop ssh-ed25519 another-key"),
        "{public}"
    );
}

/// The file sets the rounds, and with the highest number one attempt would take
/// more than an hour.
#[test]
fn refuses_a_key_whose_passphrase_takes_too_long() {
    let options = ["-t", "ed25519", "-N", "a passphrase", "-a"];
    let path = generate_key("many-rounds", &[&options[..], &["300"]].concat());
    let text = fs::read_to_string(&path).unwrap();
    assert!(parse_private_key(&text, Some("a passphrase")).is_ok());

    let path = generate_key("too-many-rounds", &[&options[..], &["16"]].concat());
    let text = fs::read_to_string(&path).unwrap();
    let mut lines: Vec<_> = text.lines().map(str::to_owned).collect();
    // The rounds stand in the bytes 63 to 66, which begin in the third line at
    // character 14: 0x000010 instead of 0x000000 makes 4112 of 16.
    assert_eq!(&lines[2][14..18], "AAAA");
    lines[2].replace_range(14..18, "AAAQ");
    for passphrase in [None, Some("a passphrase")] {
        let error = parse_private_key(&lines.join("\n"), passphrase).expect_err("too slow");
        assert_eq!(error, KeyError::TooManyRounds);
    }
}

#[test]
fn limits_the_text_and_the_comment() {
    let mut key = generate_private_key();
    let text = private_key_text(&key);
    let padded = format!("{}{}", *text, " ".repeat(1 << 20));
    let error = parse_private_key(&padded, None).expect_err("too large");
    assert_eq!(error, KeyError::Unsupported);

    key.set_comment("ü".repeat(10_000));
    let key = parse_private_key(&private_key_text(&key), None).unwrap();
    let public = key.public_key().to_openssh().unwrap();
    let parts: Vec<_> = public.split(' ').collect();
    assert_eq!(parts[2], "ü".repeat(255));

    // Still the public key of the same private key.
    let path = generate_key("long-comment", &["-t", "ed25519", "-N", ""]);
    fs::write(&path, private_key_text(&key)).unwrap();
    assert_eq!(public_key_of(&path, "").as_deref(), Some(&*public));
}
