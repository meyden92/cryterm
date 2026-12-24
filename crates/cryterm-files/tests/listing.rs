//! Showing the files of this device and of a Host.

mod support;

use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant, UNIX_EPOCH},
};

use cryterm_files::{EntryKind, FileError, FilePath};
use support::Side;

#[tokio::test]
async fn shows_the_same_for_a_folder_of_this_device_and_of_a_host() {
    let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    for side in Side::both().await {
        side.write("notes.txt", "hello");
        side.folder("src");
        let file = fs::File::options()
            .write(true)
            .open(side.disk.join("notes.txt"))
            .unwrap();
        file.set_modified(time).unwrap();

        let contents = side.files.list(&side.root).await.unwrap();
        assert_eq!(contents.skipped, 0);
        let mut entries = contents.entries;
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let [notes, src] = &entries[..] else {
            panic!("{entries:?}");
        };
        assert_eq!(
            (&notes.name[..], notes.kind, notes.size),
            ("notes.txt", EntryKind::File, 5)
        );
        assert_eq!(notes.modified, Some(time));
        assert_eq!(notes.path, side.at("notes.txt"));
        assert_eq!((&src.name[..], src.kind), ("src", EntryKind::Folder));
        assert!(!src.leads_to_folder);
        let again = side.files.details(&notes.path).await.unwrap();
        assert_eq!(
            (again.name, again.size, again.modified),
            (notes.name.clone(), 5, Some(time))
        );

        let missing = side.files.list(&side.at("missing")).await;
        assert_eq!(missing.err(), Some(FileError::NotFound));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn knows_who_owns_a_file() {
    let host = Side::host().await;
    host.write("etc/passwd", "root:x:0:0::/root:/bin/sh\n");
    host.write("etc/group", "www-data:x:33:\n");
    host.write("site", "");
    host.the_host().set_mode("/site", 0o640);
    host.the_host().set_owner("/site", 0, 33);
    let site = host.files.details(&host.at("site")).await.unwrap();
    assert_eq!(
        (site.owner.as_deref(), site.group.as_deref()),
        (Some("root"), Some("www-data"))
    );
    assert_eq!(site.mode, Some(0o640));
    host.the_host().set_owner("/site", 1234, 0);
    let site = host.files.details(&host.at("site")).await.unwrap();
    assert_eq!(
        (site.owner.as_deref(), site.group.as_deref()),
        (Some("1234"), Some("0"))
    );

    let device = Side::device();
    device.write("own", "");
    let own = device.files.details(&device.at("own")).await.unwrap();
    // Root does not have to be the user that `USER` names, but the other way round it is.
    let owner = own.owner.expect("a file has an owner");
    assert!(owner.parse::<u32>().is_err(), "{owner} is a name");
}

#[cfg(unix)]
#[tokio::test]
async fn shows_where_links_lead() {
    for side in Side::both().await {
        side.folder("folder");
        side.write("file", "");
        side.link("to-folder", "folder");
        side.link("to-file", "file");
        side.link("to-nothing", "nothing");
        side.link("to-itself", "to-itself");
        let mut entries = side.files.list(&side.root).await.unwrap().entries;
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let links = entries.iter().filter(|entry| entry.kind == EntryKind::Link);
        let links: Vec<_> = links
            .map(|entry| (&entry.name[..], entry.leads_to_folder))
            .collect();
        let expected = [
            ("to-file", false),
            ("to-folder", true),
            ("to-itself", false),
            ("to-nothing", false),
        ];
        assert_eq!(links, expected);
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn shows_strange_names_harmlessly_and_still_finds_them() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt as _};

    for side in Side::both().await {
        let name = OsStr::from_bytes(b"\xff\x1b[31m\ncaf\xe9");
        fs::write(side.disk.join(name), "coffee").unwrap();
        fs::write(side.disk.join("\u{1b}"), "").unwrap();
        let mut entries = side.files.list(&side.root).await.unwrap().entries;
        entries.sort_by_key(|entry| entry.size);
        assert_eq!(entries[0].name, "\u{fffd}");
        assert_eq!(entries[1].name, "\u{fffd}[31m caf\u{fffd}");
        let details = side.files.details(&entries[1].path).await.unwrap();
        assert_eq!(details.size, 6);
    }
}

#[tokio::test]
async fn counts_what_a_host_should_not_have_sent() {
    let host = Side::host().await;
    host.the_host().invent("/", b"../evil", EntryKind::File);
    host.the_host().invent("/", b"a/b", EntryKind::Folder);
    let contents = host.files.list(&host.root).await.unwrap();
    assert!(contents.entries.is_empty());
    assert_eq!(contents.skipped, 2);
}

#[tokio::test]
async fn shows_a_large_folder_quickly() {
    let host = Side::host().await;
    for index in 0..20_000 {
        fs::File::create(host.disk.join(index.to_string())).unwrap();
    }
    let started = Instant::now();
    let contents = host.files.list(&host.root).await.unwrap();
    assert_eq!(contents.entries.len(), 20_000);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn tells_that_a_folder_may_not_be_read() {
    let host = Side::host().await;
    host.folder("locked");
    host.the_host().set_mode("/locked", 0o300);
    let locked = host.files.list(&host.at("locked")).await;
    assert_eq!(locked.err(), Some(FileError::NotAllowed));
}

#[test]
fn understands_what_the_user_types() {
    let host = FilePath::Host("/home/alice".into());
    let parse = |text| FilePath::parse(text, &host).map(|path| path.text());
    assert_eq!(parse("/"), Some("/".to_owned()));
    assert_eq!(parse("//var//log/./"), Some("/var/log".to_owned()));
    assert_eq!(parse("~"), Some("/home/alice".to_owned()));
    assert_eq!(parse("~/"), Some("/home/alice".to_owned()));
    assert_eq!(
        parse("~/.ssh/config"),
        Some("/home/alice/.ssh/config".to_owned())
    );
    for text in ["", "var", "./x", "~bob", "C:\\", "/a\0b"] {
        assert_eq!(parse(text), None, "{text:?}");
    }

    let home = if cfg!(windows) {
        r"C:\Users\alice"
    } else {
        "/home/alice"
    };
    let device = FilePath::Device(PathBuf::from(home));
    let parse = |text| FilePath::parse(text, &device).map(|path| path.text());
    assert_eq!(parse("~"), Some(home.to_owned()));
    let nested = PathBuf::from(home).join("x");
    assert_eq!(parse("~/x/"), Some(nested.to_str().unwrap().to_owned()));
    assert_eq!(parse("x/y"), None);
    if cfg!(windows) {
        assert_eq!(parse("d:"), Some(r"d:\".to_owned()));
        assert_eq!(parse("C:/Windows/"), Some(r"C:\Windows".to_owned()));
        assert_eq!(parse(r"C:x"), None);
    } else {
        assert_eq!(parse("/var//log/"), Some("/var/log".to_owned()));
    }
}

#[test]
fn takes_a_path_apart_into_folders() {
    let path = FilePath::Host("/var/log/nginx".into());
    let parts: Vec<_> = path.parts().iter().map(FilePath::text).collect();
    assert_eq!(parts, ["/", "/var", "/var/log", "/var/log/nginx"]);
    let names: Vec<_> = path.parts().iter().map(FilePath::name_text).collect();
    assert_eq!(names, ["/", "var", "log", "nginx"]);
    for name in ["", ".", "..", "a/b", "a\0"] {
        assert!(path.join(name).is_none(), "{name:?}");
    }
    assert_eq!(format!("{path:?}"), "Host(..)");

    if cfg!(windows) {
        let path = FilePath::Device(r"C:\Users\alice".into());
        let parts: Vec<_> = path.parts().iter().map(FilePath::text).collect();
        assert_eq!(parts, ["", r"C:\", r"C:\Users", r"C:\Users\alice"]);
        assert!(path.join("a:b").is_none());
    }
}

#[cfg(windows)]
#[tokio::test]
async fn shows_the_drives_above_the_folders() {
    let all_drives = FilePath::Device(PathBuf::new());
    let drives = cryterm_files::Files::Device.list(&all_drives).await;
    let drives = drives.unwrap().entries;
    assert!(
        drives.iter().any(|drive| drive.name == r"C:\"),
        "{drives:?}"
    );
}
