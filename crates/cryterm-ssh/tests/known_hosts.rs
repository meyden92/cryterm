mod support;

use std::{fs, path::PathBuf, process::Command};

use cryterm_ssh::{HostKey, KnownHostsFile, SkipReason, read_known_hosts};
use support::{generate_key, unused_path};

const SSH_PORT: u16 = 22;

/// A public key as it stands in `known_hosts`, and its fingerprint.
struct Known {
    line: String,
    fingerprint: String,
}

fn key(name: &str, kind: &str) -> Known {
    let path = generate_key(name, &["-t", kind, "-N", ""]).with_extension("pub");
    let output = Command::new("ssh-keygen")
        .arg("-lf")
        .arg(&path)
        .output()
        .expect("ssh-keygen runs");
    let output = String::from_utf8(output.stdout).unwrap();
    Known {
        line: fs::read_to_string(path).unwrap().trim().to_owned(),
        fingerprint: output.split(' ').nth(1).unwrap().to_owned(),
    }
}

fn file(name: &str, content: impl AsRef<[u8]>) -> PathBuf {
    let path = unused_path(name);
    fs::write(&path, content).unwrap();
    path
}

fn fingerprints(file: &KnownHostsFile, address: &str, port: u16) -> Vec<String> {
    let keys = file.keys(address, port);
    keys.iter().map(HostKey::fingerprint).collect()
}

#[test]
fn finds_the_keys_of_an_address_and_port() {
    let ed25519 = key("known-ed25519", "ed25519");
    let ecdsa = key("known-ecdsa", "ecdsa");
    let other = key("known-other", "ed25519");
    let content = format!(
        "atlas.example.com,192.0.2.1 {}\n\
         atlas.example.com {}\n\
         [atlas.example.com]:2222,[2001:db8::1]:2222 {}\n\
         *.wild.example.com,!not.wild.example.com {}\n",
        ed25519.line, ecdsa.line, other.line, other.line
    );
    let plain = file("known-plain", &content);
    let file = read_known_hosts(&plain).unwrap();

    let both = [ed25519.fingerprint.clone(), ecdsa.fingerprint];
    assert_eq!(fingerprints(&file, "atlas.example.com", SSH_PORT), both);
    assert_eq!(fingerprints(&file, "Atlas.Example.com", SSH_PORT), both);
    assert_eq!(
        fingerprints(&file, "192.0.2.1", SSH_PORT),
        [ed25519.fingerprint]
    );
    let other = [other.fingerprint];
    assert_eq!(fingerprints(&file, "atlas.example.com", 2222), other);
    assert_eq!(fingerprints(&file, "2001:db8::1", 2222), other);
    assert_eq!(fingerprints(&file, "a.wild.example.com", SSH_PORT), other);
    for (address, port) in [
        ("not.wild.example.com", SSH_PORT),
        ("atlas.example.com", 2200),
        ("192.0.2.1", 2222),
        ("harbor.example.com", SSH_PORT),
    ] {
        assert!(file.keys(address, port).is_empty(), "{address}:{port}");
    }
}

#[test]
fn finds_entries_that_openssh_has_hashed() {
    let standard = key("hashed-standard", "ed25519");
    let custom = key("hashed-custom", "ed25519");
    let path = file(
        "known-hashed",
        format!(
            "atlas.example.com {}\n[atlas.example.com]:2222 {}\n",
            standard.line, custom.line
        ),
    );
    let output = Command::new("ssh-keygen")
        .arg("-Hf")
        .arg(&path)
        .output()
        .expect("ssh-keygen runs");
    assert!(output.status.success());
    let content = fs::read_to_string(&path).unwrap();
    assert!(!content.contains("atlas"), "{content}");

    let file = read_known_hosts(&path).unwrap();
    assert_eq!(
        fingerprints(&file, "Atlas.example.com", SSH_PORT),
        [standard.fingerprint]
    );
    assert_eq!(
        fingerprints(&file, "atlas.example.com", 2222),
        [custom.fingerprint]
    );
    assert!(file.keys("harbor.example.com", SSH_PORT).is_empty());
    assert!(file.entries().is_empty());
    let mut skipped = file.skipped().iter();
    assert!(skipped.all(|skipped| skipped.reason == SkipReason::Hashed));
    assert_eq!(file.skipped().len(), 2);
}

#[test]
fn leaves_out_marked_and_unreadable_lines_only() {
    let good = key("marked-good", "ed25519");
    let revoked = key("marked-revoked", "ed25519");
    let mut content = format!(
        "# a comment\n\n\
         atlas.example.com ssh-ed25519 not-base64\n\
         atlas.example.com\n\
         |1|broken|hash {good}\n\
         @unknown atlas.example.com {good}\n\
         @cert-authority harbor.example.com {good}\n\
         @revoked quarry.example.com {revoked}\n\
         atlas.example.com {revoked}\n\
         @revoked * {revoked}\n",
        good = good.line,
        revoked = revoked.line
    )
    .into_bytes();
    // A comment that is not UTF-8.
    content.extend(format!("atlas.example.com {} ", good.line).bytes());
    content.extend(b"M\xfcnchen\r\n");
    let file = read_known_hosts(&file("known-marked", content)).unwrap();

    // Also without the revoked key, which has a line of its own.
    assert_eq!(
        fingerprints(&file, "atlas.example.com", SSH_PORT),
        [good.fingerprint]
    );
    assert!(file.keys("harbor.example.com", SSH_PORT).is_empty());
    assert!(file.keys("quarry.example.com", SSH_PORT).is_empty());
}

#[test]
fn lists_every_address_and_every_other_line() {
    let good = key("listed-good", "ed25519");
    let revoked = key("listed-revoked", "ed25519");
    let content = format!(
        "# a comment\r\n\r\n\
         atlas.example.com,192.0.2.1,[2001:db8::1]:2222 {good}\r\n\
         harbor.example.com not-a-key\r\n\
         *.example.com {good}\r\n\
         quarry.example.com,!ferry.example.com {good}\r\n\
         @cert-authority ember.example.com {good}\r\n\
         [ember.example.com]:ssh {good}\r\n\
         ember.example.com,birch.example.com {revoked}\r\n\
         willow.example.com {revoked}\r\n\
         |1|bm90IGEgc2FsdA==|bm90IGEgaGFzaCBhdCBhbGw= {good}\r\n\
         @revoked ember.example.com,willow.example.com {revoked}\r\n\
         birch.example.com {good}\r\n\
         [harbor.example.com]:22 {good}\r\n\
         [harbor.example.com]:02222 {good}\r\n\
         [harbor.example.com]:0 {good}",
        good = good.line,
        revoked = revoked.line
    );
    let file = read_known_hosts(&file("known-listed", content)).unwrap();
    let entries = file.entries().iter();
    let entries: Vec<_> = entries
        .map(|entry| {
            (
                entry.line,
                entry.address.as_str(),
                entry.port,
                entry.is_revoked,
            )
        })
        .collect();
    let expected = [
        (3, "atlas.example.com", 22, false),
        (3, "192.0.2.1", 22, false),
        (3, "2001:db8::1", 2222, false),
        (9, "ember.example.com", 22, true),
        (9, "birch.example.com", 22, false),
        (10, "willow.example.com", 22, true),
        (13, "birch.example.com", 22, false),
    ];
    assert_eq!(entries, expected);
    let skipped = file.skipped().iter();
    let skipped: Vec<_> = skipped
        .map(|skipped| (skipped.line, skipped.reason))
        .collect();
    let expected = [
        (4, SkipReason::Unreadable),
        (5, SkipReason::Pattern),
        (6, SkipReason::Pattern),
        (7, SkipReason::CertAuthority),
        (8, SkipReason::Unreadable),
        (11, SkipReason::Hashed),
        (12, SkipReason::Revoked),
        // OpenSSH never looks for these.
        (14, SkipReason::Unreadable),
        (15, SkipReason::Unreadable),
        (16, SkipReason::Unreadable),
    ];
    assert_eq!(skipped, expected);

    // A pattern can still be for an address.
    let lines = |address| {
        let entries = file.entries_for(address, SSH_PORT).into_iter();
        entries.map(|entry| entry.line).collect::<Vec<_>>()
    };
    assert_eq!(lines("Atlas.example.com"), [3, 5]);
    assert_eq!(lines("ferry.example.com"), [5]);
}

#[test]
fn reports_a_missing_file() {
    let error = read_known_hosts(&unused_path("known-missing")).err();
    assert_eq!(error.unwrap().kind(), std::io::ErrorKind::NotFound);
}

/// Otherwise a Host whose line has a comment would count as changed.
#[test]
fn a_comment_does_not_make_it_another_key() {
    let known = key("commented", "ed25519");
    let bare = known.line.strip_suffix(" test").unwrap();
    let content = format!("a.example.com {}\nb.example.com {bare}\n", known.line);
    let file = read_known_hosts(&file("known-commented", content)).unwrap();
    assert_eq!(
        file.keys("a.example.com", 22),
        file.keys("b.example.com", 22)
    );
}

#[test]
fn refuses_a_file_that_is_far_too_large() {
    let path = file("known-large", vec![b'\n'; 17 * 1024 * 1024]);
    assert!(read_known_hosts(&path).is_err());
}
