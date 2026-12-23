mod support;

use std::{fs, path::Path};

use cryterm_ssh::{generate_private_key, load_private_key, write_private_key};
use support::{generate_key, public_key_of};
use tempfile::tempdir;

fn names_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn openssh_reads_the_file_with_the_right_passphrase_only() {
    let folder = tempdir().unwrap();
    for (name, kind, size) in [
        ("write-ed25519", "ed25519", "256"),
        ("write-ecdsa", "ecdsa", "384"),
        ("write-rsa", "rsa", "2048"),
    ] {
        let key = load_private_key(&generate_key(name, &["-t", kind, "-b", size, "-N", ""]));
        let key = key.expect(name);
        let public = key.public_key().to_openssh().unwrap();

        let plain = folder.path().join(format!("{name}-plain"));
        write_private_key(&plain, &key, None).unwrap();
        assert_eq!(public_key_of(&plain, ""), Some(public.clone()));

        let encrypted = folder.path().join(format!("{name}-encrypted"));
        write_private_key(&encrypted, &key, Some("a passphrase")).unwrap();
        assert_eq!(public_key_of(&encrypted, "a passphrase"), Some(public));
        assert_eq!(public_key_of(&encrypted, "another one"), None);
        assert_eq!(public_key_of(&encrypted, ""), None);
    }
}

#[cfg(unix)]
#[test]
fn only_the_user_can_read_the_file_even_if_it_replaces_a_public_one() {
    use std::os::unix::fs::PermissionsExt;

    let folder = tempdir().unwrap();
    let path = folder.path().join("key");
    fs::write(&path, "something longer than nothing").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    // Whoever has the old file open must not see the key in it.
    let old = fs::File::open(&path).unwrap();

    write_private_key(&path, &generate_private_key(), None).unwrap();

    let mode = fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert!(load_private_key(&path).is_ok());
    assert_eq!(
        std::io::read_to_string(old).unwrap(),
        "something longer than nothing"
    );
}

#[test]
fn an_error_leaves_everything_as_it_was() {
    let folder = tempdir().unwrap();
    let key = generate_private_key();
    fs::write(folder.path().join("file"), "old").unwrap();
    fs::create_dir(folder.path().join("folder")).unwrap();

    // An empty passphrase is not the wish for a file without one.
    write_private_key(&folder.path().join("file"), &key, Some("")).unwrap_err();
    write_private_key(&folder.path().join("folder"), &key, None).unwrap_err();
    write_private_key(&folder.path().join("missing").join("file"), &key, None).unwrap_err();

    assert_eq!(names_in(folder.path()), ["file", "folder"]);
    assert_eq!(fs::read(folder.path().join("file")).unwrap(), b"old");
}
