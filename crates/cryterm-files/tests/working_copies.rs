//! Files of a Host that other programs edit on this device.

use std::{
    fs,
    path::{Path, PathBuf},
};

use cryterm_files::{WorkingCopy, WorkingCopyFolder};
use tempfile::TempDir;

struct Place {
    path: PathBuf,
    _outside: TempDir,
}

impl Place {
    fn new() -> Self {
        let outside = TempDir::new().unwrap();
        Self {
            path: outside.path().join("cache/working-copies"),
            _outside: outside,
        }
    }

    fn open(&self) -> WorkingCopyFolder {
        WorkingCopyFolder::open(self.path.clone()).unwrap()
    }
}

/// As it is after downloading it.
fn copy(folder: &WorkingCopyFolder, name: &str, content: &str) -> WorkingCopy {
    let mut copy = folder.create(&name.into()).unwrap();
    fs::write(copy.path(), content).unwrap();
    copy.mark_sent(copy.state().unwrap());
    copy
}

/// The way of many editors.
fn save_by_replacing(path: &Path, content: &str) {
    let new = path.with_extension("new");
    fs::write(&new, content).unwrap();
    fs::rename(new, path).unwrap();
}

#[cfg(unix)]
#[test]
fn lets_only_the_user_look_into_it() {
    use std::os::unix::fs::PermissionsExt as _;

    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let place = Place::new();
    fs::create_dir_all(&place.path).unwrap();
    fs::set_permissions(&place.path, fs::Permissions::from_mode(0o755)).unwrap();
    let folder = place.open();
    let copy = copy(&folder, "/usr/local/bin/run.sh", "x");
    assert_eq!(mode(copy.path()), 0o600);
    let mut parent = copy.path().parent().unwrap();
    while parent != place.path.parent().unwrap() {
        assert_eq!(mode(parent), 0o700);
        parent = parent.parent().unwrap();
    }
}

#[test]
fn notices_when_a_program_has_saved() {
    let place = Place::new();
    let folder = place.open();
    let mut copy = copy(&folder, "/etc/nginx.conf", "old");
    assert!(!copy.poll_changed().unwrap());
    assert!(!copy.poll_changed().unwrap());

    let saves: [fn(&Path, &str); 2] = [
        |path, text| fs::write(path, text).unwrap(),
        save_by_replacing,
    ];
    for (index, save) in saves.iter().cycle().take(4).enumerate() {
        save(copy.path(), &"x".repeat(index + 10));
        assert!(!copy.poll_changed().unwrap(), "it may go on writing");
        assert!(copy.poll_changed().unwrap());
        assert!(copy.poll_changed().unwrap(), "it is not on the host yet");
        copy.mark_sent(copy.state().unwrap());
        assert!(!copy.poll_changed().unwrap());
    }
}

#[test]
fn waits_until_a_program_has_written_everything() {
    let place = Place::new();
    let folder = place.open();
    let mut copy = copy(&folder, "large", "");
    for length in 1..5 {
        fs::write(copy.path(), "x".repeat(length)).unwrap();
        assert!(!copy.poll_changed().unwrap());
    }
    // Some delete the old file first.
    fs::remove_file(copy.path()).unwrap();
    assert!(!copy.poll_changed().unwrap());
    assert!(!copy.poll_changed().unwrap());
    assert!(copy.has_changes().unwrap(), "it may be just about to come");
    fs::write(copy.path(), "done").unwrap();
    assert!(!copy.poll_changed().unwrap());
    assert!(copy.poll_changed().unwrap());
}

#[test]
fn does_not_lose_what_is_saved_during_an_upload() {
    let place = Place::new();
    let folder = place.open();
    let mut copy = copy(&folder, "file", "old");
    fs::write(copy.path(), "first").unwrap();
    let uploaded = copy.state().unwrap();
    fs::write(copy.path(), "second").unwrap();
    copy.mark_sent(uploaded);
    copy.poll_changed().unwrap();
    assert!(copy.poll_changed().unwrap());
}

#[test]
fn keeps_files_of_the_same_name_apart() {
    let place = Place::new();
    let folder = place.open();
    let (one, two) = (
        copy(&folder, "/etc/hosts", "1"),
        copy(&folder, "/etc/hosts", "2"),
    );
    for (copy, content) in [(&one, "1"), (&two, "2")] {
        assert_eq!(copy.path().file_name().unwrap(), "hosts");
        assert_eq!(fs::read_to_string(copy.path()).unwrap(), content);
    }
    let path = two.path().to_owned();
    // What an editor has left beside it goes as well.
    fs::write(path.with_extension("bak"), "2").unwrap();
    folder.delete(&path).unwrap();
    assert!(!path.parent().unwrap().exists());
    assert!(one.path().exists());
}

#[test]
fn stays_in_its_folder_with_any_name() {
    let place = Place::new();
    let folder = place.open();
    let names = [
        &b"../x"[..],
        b"/etc/..",
        b"/",
        b"",
        b".",
        b"CON",
        b"a\\..\\b",
        b"C:\\x",
        b"caf\xe9",
        b"x.",
        b"what?",
        b"\x1b[31m",
    ];
    for name in names {
        let copy = folder.create(&name.to_vec().into()).unwrap();
        fs::write(copy.path(), "text").unwrap();
        assert_eq!(fs::read(copy.path()).unwrap(), b"text");
        let real = copy.path().canonicalize().unwrap();
        assert!(
            real.starts_with(place.path.canonicalize().unwrap()),
            "{name:?}"
        );
        let in_folder = fs::read_dir(copy.path().parent().unwrap()).unwrap();
        assert_eq!(in_folder.count(), 1, "{name:?}");
    }
}

#[test]
fn keeps_what_is_left_until_it_may_be_deleted() {
    let place = Place::new();
    let folder = place.open();
    assert!(folder.leftovers().is_empty());
    let left = [
        copy(&folder, "a", "1").path().to_owned(),
        copy(&folder, "b", "2").path().to_owned(),
    ];
    drop(folder);

    let mut folder = place.open();
    let mut found = folder.leftovers().to_vec();
    found.sort_by_key(|path| path.file_name().unwrap().to_owned());
    assert_eq!(found, left);
    let new = copy(&folder, "c", "3");
    assert!(left.iter().all(|path| path.exists()));
    folder.delete_leftovers().unwrap();
    assert!(folder.leftovers().is_empty());
    assert!(left.iter().all(|path| !path.exists()));
    assert!(new.path().exists());
}

#[test]
fn opens_whatever_else_is_in_the_folder() {
    let place = Place::new();
    let left = copy(&place.open(), "a", "1").path().to_owned();
    fs::write(place.path.join(".DS_Store"), "").unwrap();
    fs::write(place.path.join("1/.DS_Store"), "").unwrap();
    // Not even its name can be read as root, which is how the tests may run.
    fs::write(place.path.join("2"), "").unwrap();
    assert_eq!(place.open().leftovers(), [left]);
}

#[test]
fn leaves_the_files_of_another_cryterm_alone() {
    let place = Place::new();
    let first = place.open();
    let of_first = copy(&first, "a", "1");
    let mut second = place.open();
    assert!(second.leftovers().is_empty());
    let of_second = copy(&second, "a", "2");
    second.delete_leftovers().unwrap();
    assert!(of_first.path().exists());

    // Whoever comes last finds what both have left.
    drop((first, second));
    let mut last = place.open();
    assert_eq!(last.leftovers().len(), 2);
    last.delete_leftovers().unwrap();
    assert!(!of_first.path().exists() && !of_second.path().exists());
}

#[cfg(windows)]
#[test]
fn marks_the_file_as_from_the_internet() {
    let place = Place::new();
    let copy = copy(&place.open(), "report.docx", "x");
    let mut stream = copy.path().as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    assert!(fs::read_to_string(stream).unwrap().contains("ZoneId=3"));
}
