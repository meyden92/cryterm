//! Creating, renaming, moving and deleting files and changing their rights, on this device
//! and on a Host.

mod support;

use std::{fs, time::Duration};

use cryterm_files::{FileError, ModeChange, Problem};
use support::{Side, into};
use tempfile::TempDir;
use tokio::time::timeout;

#[tokio::test]
async fn creates_and_renames_without_ever_overwriting() {
    for side in Side::both().await {
        let Side { files, root, .. } = &side;
        let folder = files.create_folder(root, "folder").await.unwrap();
        let file = files.create_file(&folder, "file").await.unwrap();
        assert_eq!(side.all(), ["folder/", "folder/file"]);
        assert_eq!(file, side.at("folder/file"));
        side.write("folder/file", "precious");
        side.write("folder/other", "also");

        let exists = Some(FileError::AlreadyExists);
        assert_eq!(files.create_file(&folder, "file").await.err(), exists);
        assert_eq!(files.create_folder(&folder, "file").await.err(), exists);
        assert_eq!(files.create_folder(root, "folder").await.err(), exists);
        assert_eq!(
            files.rename(&side.at("folder/other"), "file").await.err(),
            exists
        );
        side.write("file", "new");
        let moved = files.move_into(&[side.at("file")], &folder).await;
        let [Problem { path, error }] = &moved[..] else {
            panic!("{moved:?}");
        };
        assert_eq!((path, error), (&side.at("file"), &FileError::AlreadyExists));
        assert_eq!(side.read("folder/file"), b"precious");
        assert_eq!(side.read("folder/other"), b"also");

        for name in ["", ".", "..", "../x", "a\0"] {
            let invalid = Some(FileError::InvalidName);
            assert_eq!(files.create_file(&folder, name).await.err(), invalid);
            assert_eq!(files.create_folder(&folder, name).await.err(), invalid);
            assert_eq!(files.rename(&file, name).await.err(), invalid);
        }
        let renamed = files.rename(&file, "renamed").await.unwrap();
        assert_eq!(renamed, side.at("folder/renamed"));
        assert_eq!(side.read("folder/renamed"), b"precious");
    }
}

#[tokio::test]
async fn moves_several_at_once() {
    for side in Side::both().await {
        side.write("a", "a");
        side.write("b/c", "c");
        side.folder("target/inner");
        let paths = [side.at("a"), side.at("missing"), side.at("b")];
        let problems = side.files.move_into(&paths, &side.at("target")).await;
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].path, side.at("missing"));
        assert_eq!(problems[0].error, FileError::NotFound);
        let all = [
            "target/",
            "target/a",
            "target/b/",
            "target/b/c",
            "target/inner/",
        ];
        assert_eq!(side.all(), all);

        for (path, folder) in [("target", "target"), ("target", "target/inner")] {
            let into_itself = side
                .files
                .move_into(&[side.at(path)], &side.at(folder))
                .await;
            assert_eq!(into_itself[0].error, FileError::InvalidName);
        }
        assert_eq!(side.all(), all);
    }
}

#[tokio::test]
async fn changes_only_the_case_of_a_name() {
    for side in Side::both().await {
        if let Some(host) = &side.host {
            host.ignore_case();
        }
        side.write("readme", "text");
        side.files
            .rename(&side.at("readme"), "README")
            .await
            .unwrap();
        assert_eq!(side.all(), ["README"]);
        assert_eq!(side.read("README"), b"text");
    }
    // Where both can be there, they are two files.
    let host = Side::host().await;
    host.write("readme", "small");
    host.write("README", "large");
    if host.all().len() == 2 {
        let taken = host.files.rename(&host.at("readme"), "README").await;
        assert_eq!(taken.err(), Some(FileError::AlreadyExists));
        assert_eq!(host.read("README"), b"large");
    }
}

#[tokio::test]
async fn moves_what_is_deleted_on_this_device_to_the_trash() {
    let side = Side::device();
    let trash = TempDir::new().unwrap();
    side.write("folder/file", "x");
    side.write("keep", "x");
    let paths = [side.at("folder"), side.at("missing")];
    let problems = side.files.delete_with(&paths, into(trash.path())).await;
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].path, side.at("missing"));
    assert_eq!(side.all(), ["keep"]);
    assert_eq!(fs::read(trash.path().join("folder/file")).unwrap(), b"x");
}

#[tokio::test]
async fn deletes_a_folder_of_a_host_with_everything_in_it() {
    let host = Side::host().await;
    for path in ["old/a", "old/b/c/d", "old/b/e", "keep"] {
        host.write(path, "x");
    }
    host.folder("old/empty");
    let problems = host.files.delete(&[host.at("old")]).await;
    assert_eq!(problems, []);
    assert_eq!(host.all(), ["keep"]);
}

#[cfg(unix)]
#[tokio::test]
async fn deletes_links_but_never_what_they_lead_to() {
    let host = Side::host().await;
    host.write("precious/file", "x");
    host.folder("old/inner");
    host.link("old/inner/up", "../../old");
    host.link("old/precious", "../precious");
    host.link("direct", "precious");
    let paths = [host.at("old"), host.at("direct")];
    let deleting = timeout(Duration::from_secs(10), host.files.delete(&paths));
    assert_eq!(deleting.await.expect("it ends"), []);
    assert_eq!(host.all(), ["precious/", "precious/file"]);
}

#[tokio::test]
async fn goes_on_when_something_cannot_be_deleted() {
    let host = Side::host().await;
    for path in ["old/a", "old/locked/file", "old/b/c", "old/secret/x"] {
        host.write(path, "x");
    }
    host.the_host().set_mode("/old/locked", 0o500);
    host.the_host().refuse("/old/secret");
    let mut problems = host.files.delete(&[host.at("old")]).await;
    problems.sort_by_key(|problem| problem.path.text());
    let problems: Vec<_> = problems
        .iter()
        .map(|it| (it.path.text(), &it.error))
        .collect();
    let expected = [
        ("/old/locked/file".to_owned(), &FileError::NotAllowed),
        ("/old/secret".to_owned(), &FileError::NotAllowed),
    ];
    assert_eq!(problems, expected);
    let left = [
        "old/",
        "old/locked/",
        "old/locked/file",
        "old/secret/",
        "old/secret/x",
    ];
    assert_eq!(host.all(), left);
}

#[tokio::test]
async fn deletes_a_large_folder_without_holding_up_the_rest() {
    let host = Side::host().await;
    host.folder("large");
    host.write("other/file", "x");
    for index in 0..20_000 {
        fs::File::create(host.disk.join(format!("large/{index}"))).unwrap();
    }
    let paths = [host.at("large")];
    let mut deleting = std::pin::pin!(host.files.delete(&paths));
    let mut listed = 0;
    let problems = loop {
        tokio::select! {
            problems = &mut deleting => break problems,
            other = async {
                tokio::time::sleep(Duration::from_millis(10)).await;
                let other = host.at("other");
                timeout(Duration::from_secs(1), host.files.list(&other)).await
            } => {
                assert_eq!(other.expect("it answers").unwrap().entries.len(), 1);
                listed += 1;
            }
        }
    };
    assert_eq!(problems, []);
    assert!(listed > 3, "listed {listed} times meanwhile");
    assert_eq!(host.all(), ["other/", "other/file"]);
}

#[cfg(unix)]
#[tokio::test]
async fn changes_only_the_rights_that_are_asked_for() {
    for side in Side::both().await {
        side.write("file", "x");
        side.set_mode("file", 0o4640);
        let change = ModeChange {
            mask: 0o022,
            bits: 0o777,
            with_contents: false,
        };
        let problems = side.files.change_mode(&[side.at("file")], change).await;
        assert_eq!(problems, []);
        assert_eq!(side.mode("file"), 0o4662);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn changes_the_rights_of_a_folder_with_everything_in_it() {
    for side in Side::both().await {
        side.write("outside", "x");
        side.write("site/page", "x");
        side.write("site/run", "x");
        side.write("site/inner/page", "x");
        side.link("site/link", "../outside");
        let modes = [
            ("outside", 0o600),
            ("site", 0o2700),
            ("site/page", 0o600),
            ("site/run", 0o700),
            ("site/inner", 0o700),
            ("site/inner/page", 0o600),
        ];
        for (path, mode) in modes {
            side.set_mode(path, mode);
        }
        let change = |mask, bits| ModeChange {
            mask,
            bits,
            with_contents: true,
        };
        let paths = [side.at("site")];
        let problems = side.files.change_mode(&paths, change(0o777, 0o755)).await;
        assert_eq!(problems, []);
        let after = modes.map(|(path, _)| side.mode(path));
        assert_eq!(after, [0o600, 0o2755, 0o644, 0o755, 0o755, 0o644]);

        // Whoever can read a folder can also enter it.
        let problems = side.files.change_mode(&paths, change(0o777, 0o640)).await;
        assert_eq!(problems, []);
        let after = modes.map(|(path, _)| side.mode(path));
        assert_eq!(after, [0o600, 0o2750, 0o640, 0o640, 0o750, 0o640]);

        // The way into the folder ends only behind everything in it.
        let problems = side.files.change_mode(&paths, change(0o777, 0)).await;
        assert_eq!(problems, []);
        assert_eq!(side.mode("site"), 0o2000);
        side.set_mode("site", 0o700);
        assert_eq!(side.mode("site/inner"), 0);
        side.set_mode("site/inner", 0o700);
        assert_eq!(side.mode("site/inner/page"), 0);
    }
}

#[tokio::test]
async fn tells_whose_rights_cannot_be_changed() {
    let host = Side::host().await;
    host.write("site/own", "x");
    host.write("site/foreign", "x");
    for path in ["/site/own", "/site/foreign"] {
        host.the_host().set_mode(path, 0o644);
    }
    host.the_host().set_owner("/site/foreign", 0, 0);
    let change = ModeChange {
        mask: 0o044,
        bits: 0,
        with_contents: true,
    };
    let problems = host.files.change_mode(&[host.at("site")], change).await;
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].path, host.at("site/foreign"));
    assert_eq!(problems[0].error, FileError::NotAllowed);
    assert_eq!(host.the_host().mode("/site/own"), 0o600);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn renames_and_deletes_a_name_that_is_no_text() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt as _};

    for side in Side::both().await {
        let trash = TempDir::new().unwrap();
        for name in [&b"\xff1"[..], b"\xff2"] {
            fs::write(side.disk.join(OsStr::from_bytes(name)), "").unwrap();
        }
        let mut entries = side.files.list(&side.root).await.unwrap().entries;
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        side.files.rename(&entries[0].path, "text").await.unwrap();
        let paths = [entries[1].path.clone()];
        let problems = side.files.delete_with(&paths, into(trash.path())).await;
        assert_eq!(problems, []);
        assert_eq!(side.all(), ["text"]);
    }
}
