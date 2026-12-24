//! The files of a Host over SFTP, against a server that shows a folder of this device.

mod support;

use std::{
    fs,
    time::{Duration, UNIX_EPOCH},
};

use cryterm_files_testing::{FileHost, GROUP_ID, USER_ID};
use cryterm_ssh::{Change, EntryKind, Names, RemoteFileError, RemoteFiles, RemotePath, WriteStart};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    time::{Instant, timeout},
};

fn start() -> (TempDir, FileHost) {
    let folder = TempDir::new().unwrap();
    let host = FileHost::start(folder.path(), "secret");
    (folder, host)
}

/// In which nothing can be missing or in another place unnoticed.
fn content(length: usize) -> Vec<u8> {
    let numbers = (0..length as u64).step_by(8).flat_map(u64::to_be_bytes);
    numbers.take(length).collect()
}

async fn read(files: &RemoteFiles, path: &str, from: u64) -> Result<Vec<u8>, RemoteFileError> {
    let mut content = Vec::new();
    let mut reader = files.read(&path.into(), from).await?;
    reader.read_to_end(&mut content).await?;
    Ok(content)
}

async fn write(
    files: &RemoteFiles,
    path: &str,
    start: WriteStart,
    content: &[u8],
) -> Result<(), RemoteFileError> {
    let mut writer = files.write(&path.into(), start).await?;
    writer.write_all(content).await?;
    writer.finish().await
}

#[test]
fn takes_a_path_apart() {
    let path = RemotePath::from("/srv/www");
    assert_eq!(path.name(), b"www");
    let parent = path.parent().unwrap();
    assert_eq!(parent.as_bytes(), b"/srv");
    let root = parent.parent().unwrap();
    assert_eq!(root.as_bytes(), b"/");
    assert_eq!(root.name(), b"");
    assert!(root.parent().is_none());
    assert_eq!(root.join(b"a").join(b"b\xff").as_bytes(), b"/a/b\xff");
    assert_eq!(
        RemotePath::from("//srv//www//").parent(),
        Some("//srv".into())
    );
    assert!(RemotePath::from("lone").parent().is_none());

    let hostile = RemotePath::from(b"/tmp/\x1b[2J\xff\nx".to_vec());
    assert_eq!(hostile.text(), "/tmp/[2J\u{fffd} x");
    assert!(!format!("{hostile:?}").contains("tmp"));
}

#[tokio::test]
async fn carries_every_byte_from_any_place_on() {
    let (folder, host) = start();
    let files = host.files().await;
    let content = content(5 * 1024 * 1024 + 123);

    write(&files, "/up", WriteStart::New, &content)
        .await
        .unwrap();
    assert!(fs::read(folder.path().join("up")).unwrap() == content);
    assert!(read(&files, "/up", 0).await.unwrap() == content);
    let middle = 1_234_567;
    assert!(read(&files, "/up", middle as u64).await.unwrap() == content[middle..]);

    // Goes on in the middle and leaves what is before it.
    fs::write(folder.path().join("half"), &content[..middle + 10]).unwrap();
    let start = WriteStart::At(middle as u64);
    write(&files, "/half", start, &content[middle..])
        .await
        .unwrap();
    assert!(fs::read(folder.path().join("half")).unwrap() == content);

    write(&files, "/up", WriteStart::Over, b"short")
        .await
        .unwrap();
    assert_eq!(fs::read(folder.path().join("up")).unwrap(), b"short");
    write(&files, "/empty", WriteStart::New, b"").await.unwrap();
    assert_eq!(read(&files, "/empty", 0).await.unwrap(), b"");
}

#[tokio::test]
async fn confirms_only_what_the_host_has() {
    let (folder, host) = start();
    let files = host.files().await;
    let content = content(8 * 1024 * 1024);
    let mut writer = files.write(&"/file".into(), WriteStart::New).await.unwrap();
    host.hang_up_after(5 * 1024 * 1024);
    while writer.write_all(&content[..64 * 1024]).await.is_ok() {}
    let confirmed = writer.confirmed();
    assert!(confirmed > 1024 * 1024, "{confirmed} bytes are confirmed");
    let arrived = fs::metadata(folder.path().join("file")).unwrap().len();
    assert!(confirmed <= arrived, "{confirmed} of {arrived} bytes");
}

#[tokio::test]
async fn tells_what_is_in_a_folder() {
    let (folder, host) = start();
    fs::write(folder.path().join("script"), "#!/bin/sh").unwrap();
    fs::create_dir(folder.path().join("folder")).unwrap();
    host.set_mode("/script", 0o4755);
    host.set_owner("/script", 0, 33);
    let files = host.files().await;
    let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let change = Change {
        modified: Some(time),
        ..Change::default()
    };
    host.allow_chown();
    files.change(&"/script".into(), change).await.unwrap();

    let listing = files.list(&"/".into()).await.unwrap();
    assert_eq!(listing.skipped, 0);
    let [folder, script] = &listing.entries[..] else {
        panic!("{listing:?}");
    };
    assert_eq!(
        (&folder.name[..], folder.kind),
        (&b"folder"[..], EntryKind::Folder)
    );
    assert_eq!(
        (folder.owner, folder.group),
        (Some(USER_ID), Some(GROUP_ID))
    );
    for script in [script, &files.details(&"/script".into()).await.unwrap()] {
        assert_eq!(
            (&script.name[..], script.kind),
            (&b"script"[..], EntryKind::File)
        );
        assert_eq!((script.size, script.modified), (9, Some(time)));
        assert_eq!((script.owner, script.group), (Some(0), Some(33)));
        assert_eq!(script.mode, Some(0o4755));
        assert!(!format!("{script:?}").contains("115"), "shows the name");
    }
    let nested = files.resolve(&"/folder/../folder/.".into()).await.unwrap();
    assert_eq!(nested.as_bytes(), b"/folder");
}

#[tokio::test]
async fn leaves_out_names_that_are_none() {
    let (folder, host) = start();
    fs::write(folder.path().join("good"), "").unwrap();
    for name in [&b"../evil"[..], b"a/b", b"", b"nul\0"] {
        host.invent("/", name, EntryKind::File);
    }
    host.invent("/", b"...", EntryKind::File);
    let listing = host.files().await.list(&"/".into()).await.unwrap();
    let names: Vec<_> = listing
        .entries
        .iter()
        .map(|entry| &entry.name[..])
        .collect();
    assert_eq!(names, [&b"..."[..], b"good"]);
    assert_eq!(listing.skipped, 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn reads_a_folder_that_names_itself_without_end() {
    let (folder, host) = start();
    fs::write(folder.path().join("file"), "").unwrap();
    for _ in 0..100_000 {
        host.invent("/", b".", EntryKind::Folder);
    }
    let listing = host.files().await.list(&"/".into()).await.unwrap();
    let names: Vec<_> = listing.entries.iter().map(|it| it.name.clone()).collect();
    assert_eq!((names, listing.skipped), (vec![b"file".to_vec()], 0));
}

#[tokio::test]
async fn renames_without_replacing_and_replaces_in_one_step() {
    let (folder, host) = start();
    let path = |name: &str| folder.path().join(name);
    fs::write(path("new"), "new").unwrap();
    fs::write(path("old"), "old").unwrap();
    let files = host.files().await;

    let taken = files.rename(&"/new".into(), &"/old".into()).await;
    assert_eq!(taken, Err(RemoteFileError::AlreadyExists));
    assert_eq!(fs::read(path("old")).unwrap(), b"old");
    files
        .rename(&"/new".into(), &"/newer".into())
        .await
        .unwrap();
    assert!(!path("new").exists());

    assert!(
        files
            .replace(&"/newer".into(), &"/old".into())
            .await
            .unwrap()
    );
    assert_eq!(fs::read(path("old")).unwrap(), b"new");
    assert!(!path("newer").exists());

    fs::write(path("newer"), "newer").unwrap();
    host.without_replace();
    let files = host.files().await;
    assert!(
        !files
            .replace(&"/newer".into(), &"/old".into())
            .await
            .unwrap()
    );
    assert_eq!(fs::read(path("old")).unwrap(), b"new");
    assert!(path("newer").exists());
}

#[tokio::test]
async fn creates_and_removes_but_never_over_something() {
    let (folder, host) = start();
    let path = |name: &str| folder.path().join(name);
    let files = host.files().await;
    files.create_folder(&"/folder".into()).await.unwrap();
    write(&files, "/folder/file", WriteStart::NewPrivate, b"x")
        .await
        .unwrap();
    assert_eq!(host.mode("/folder/file"), 0o600);

    let exists = Err(RemoteFileError::AlreadyExists);
    assert_eq!(files.create_folder(&"/folder".into()).await, exists);
    let again = write(&files, "/folder/file", WriteStart::New, b"y").await;
    assert_eq!(again, exists);
    let linked = files.create_link(&"/folder/file".into(), &"x".into()).await;
    assert_eq!(linked, exists);
    assert_eq!(fs::read(path("folder/file")).unwrap(), b"x");

    let full = files.remove_folder(&"/folder".into()).await.unwrap_err();
    assert!(matches!(full, RemoteFileError::Refused(_)), "{full}");
    files.remove_file(&"/folder/file".into()).await.unwrap();
    files.remove_folder(&"/folder".into()).await.unwrap();
    assert!(!path("folder").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn tells_a_link_from_what_is_behind_it() {
    let (folder, host) = start();
    fs::create_dir(folder.path().join("available")).unwrap();
    fs::write(folder.path().join("available/site"), "site").unwrap();
    let files = host.files().await;
    let link = RemotePath::from("/enabled");
    // Which of the two is the link and which its target, they mix up easily.
    files
        .create_link(&link, &"available/site".into())
        .await
        .unwrap();
    let real = fs::read_link(folder.path().join("enabled")).unwrap();
    assert_eq!(real.to_str(), Some("available/site"));

    assert_eq!(files.details(&link).await.unwrap().kind, EntryKind::Link);
    let behind = files.details_behind(&link).await.unwrap();
    assert_eq!((behind.kind, behind.size), (EntryKind::File, 4));
    let target = files.read_link(&link).await.unwrap();
    assert_eq!(target.as_bytes(), b"available/site");
    let resolved = files.resolve(&link).await.unwrap();
    assert_eq!(resolved.as_bytes(), b"/available/site");

    files.remove_file(&link).await.unwrap();
    assert!(folder.path().join("available/site").exists());
    files.create_link(&link, &"nowhere".into()).await.unwrap();
    let behind = files.details_behind(&link).await;
    assert_eq!(behind.unwrap_err(), RemoteFileError::NotFound);
}

#[tokio::test]
async fn changes_only_what_is_asked_for() {
    let (folder, host) = start();
    fs::write(folder.path().join("file"), "x").unwrap();
    host.set_mode("/file", 0o640);
    let files = host.files().await;
    let path = RemotePath::from("/file");
    let before = files.details(&path).await.unwrap();
    let mode = Change {
        mode: Some(0o600),
        ..Change::default()
    };
    files.change(&path, mode).await.unwrap();
    let after = files.details(&path).await.unwrap();
    assert_eq!((after.mode, after.modified), (Some(0o600), before.modified));

    let owner = Change {
        owner: Some((0, 33)),
        ..Change::default()
    };
    let refused = files.change(&path, owner).await;
    assert_eq!(refused, Err(RemoteFileError::NotAllowed));
    host.allow_chown();
    files.change(&path, owner).await.unwrap();
    assert_eq!(host.owner("/file"), (0, 33));
    assert_eq!(host.mode("/file"), 0o600);
}

/// The other systems have no such names.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn works_with_a_name_that_is_no_text() {
    let (folder, host) = start();
    let files = host.files().await;
    let root = RemotePath::from("/");
    let path = root.join(b"\xffcaf\xe9\x1b");
    let mut writer = files.write(&path, WriteStart::New).await.unwrap();
    writer.write_all(b"coffee").await.unwrap();
    writer.finish().await.unwrap();

    let listing = files.list(&root).await.unwrap();
    let listed = root.join(&listing.entries[0].name);
    assert!(listed == path);
    assert_eq!(listed.text(), "/\u{fffd}caf\u{fffd}");
    let mut content = String::new();
    let mut reader = files.read(&listed, 0).await.unwrap();
    reader.read_to_string(&mut content).await.unwrap();
    assert_eq!(content, "coffee");
    let renamed = root.join(b"\xfe");
    files.rename(&listed, &renamed).await.unwrap();
    files.remove_file(&renamed).await.unwrap();
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn tells_why_something_does_not_work() {
    let (folder, host) = start();
    fs::write(folder.path().join("secret"), "x").unwrap();
    fs::write(folder.path().join("locked"), "x").unwrap();
    fs::create_dir(folder.path().join("folder")).unwrap();
    host.set_mode("/locked", 0o000);
    host.refuse("/secret");
    let files = host.files().await;
    let missing = files.details(&"/missing".into()).await.unwrap_err();
    assert_eq!(missing, RemoteFileError::NotFound);
    let missing = read(&files, "/missing", 0).await.unwrap_err();
    assert_eq!(missing, RemoteFileError::NotFound);
    for path in ["/secret", "/locked"] {
        let refused = read(&files, path, 0).await.unwrap_err();
        assert_eq!(refused, RemoteFileError::NotAllowed);
    }
    let folder = read(&files, "/folder", 0).await.unwrap_err();
    assert_eq!(folder, RemoteFileError::Refused("Failure".to_owned()));
    assert_eq!(format!("{folder:?}"), "Refused(..)");
}

#[tokio::test]
async fn everything_open_ends_when_the_connection_breaks() {
    let (folder, host) = start();
    fs::write(folder.path().join("file"), content(1024 * 1024)).unwrap();
    let files = host.files().await;
    let mut reader = files.read(&"/file".into(), 0).await.unwrap();
    let mut writer = files.write(&"/up".into(), WriteStart::New).await.unwrap();
    reader.read_u8().await.unwrap();
    writer.write_all(b"x").await.unwrap();
    host.delay(Duration::from_secs(20));
    let root = RemotePath::from("/");
    let listing = files.list(&root);
    let hanging_up = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        host.hang_up();
    };
    let everything = async {
        let mut rest = Vec::new();
        let (listed, read, written, ()) = tokio::join!(
            listing,
            reader.read_to_end(&mut rest),
            writer.finish(),
            hanging_up
        );
        [
            listed.map(drop),
            read.map(drop).map_err(Into::into),
            written,
        ]
    };
    let ends = timeout(Duration::from_secs(5), everything).await;
    for end in ends.expect("nothing waits any longer") {
        assert_eq!(end, Err(RemoteFileError::ConnectionLost));
    }
    let later = files.details(&root).await.unwrap_err();
    assert_eq!(later, RemoteFileError::ConnectionLost);
    host.delay(Duration::ZERO);
    assert!(
        host.files().await.list(&root).await.is_ok(),
        "a new one works"
    );
}

/// The clock runs ahead while nothing else happens.
#[tokio::test(start_paused = true)]
async fn gives_up_on_a_host_that_does_not_answer() {
    let (_folder, host) = start();
    let files = host.files().await;
    host.fall_silent();
    let started = Instant::now();
    let silent = files.details(&"/".into()).await.unwrap_err();
    assert_eq!(silent, RemoteFileError::TimedOut);
    assert_eq!(started.elapsed().as_secs(), 60);
}

#[tokio::test]
async fn knows_the_names_of_users_and_groups() {
    let (folder, host) = start();
    let files = host.files().await;
    assert_eq!(files.names().await.user(0), None);

    let etc = folder.path().join("etc");
    fs::create_dir(&etc).unwrap();
    let users = "root:x:0:0:root:/root:/bin/bash\ntoor:x:0:0::/:/bin/sh\nbroken\n\
                 ev\u{1b}il:x:7:7::/:\n";
    fs::write(etc.join("passwd"), users).unwrap();
    fs::write(etc.join("group"), "root:x:0:\nwww-data:x:33:alice\n").unwrap();
    assert_eq!(files.names().await.user(0), None, "asks only once");
    let names = host.files().await.names().await;
    assert_eq!(names.user(0), Some("root"));
    assert_eq!(names.user(7), Some("evil"));
    assert_eq!(names.group(33), Some("www-data"));
    assert_eq!((names.user(33), names.group(7)), (None, None));

    // An endless list is only read up to its limit, and does not fill the memory.
    let mut long = b"root:x:0:0::/:\n".to_vec();
    long.resize(3 * 1024 * 1024, b'#');
    fs::write(etc.join("passwd"), long).unwrap();
    let before = host.transferred();
    assert_eq!(host.files().await.names().await.user(0), Some("root"));
    assert!(host.transferred() - before < 2 * 1024 * 1024 + 64 * 1024);
    assert_eq!(Names::default().user(0), None);
}
