//! Copying files and folders between this device and Hosts.

mod support;

use std::{fs, time::Duration};

use cryterm_files::{
    EntryKind, FileError, FilePath, Files, Order, Problem, Progress, TransferEvent, TransferEvents,
    TransferHandle, start,
};
use support::{Side, content};
use tokio::{runtime::Handle, time::timeout};

fn copy(
    from: &Side,
    sources: &[&str],
    to: &Side,
    folder: &str,
) -> (TransferHandle, TransferEvents) {
    let folder = match folder {
        "" => to.root.clone(),
        folder => to.at(folder),
    };
    let order = Order {
        from: from.files.clone(),
        sources: sources.iter().map(|source| from.at(source)).collect(),
        to: to.files.clone(),
        folder,
    };
    start(order, &Handle::current())
}

/// Copies everything and returns the problems.
async fn copied(from: &Side, sources: &[&str], to: &Side, folder: &str) -> Vec<Problem> {
    let (_handle, mut events) = copy(from, sources, to, folder);
    match next(&mut events).await {
        TransferEvent::Finished { problems, .. } => problems,
        TransferEvent::Stopped { error, .. } => panic!("stopped: {error}"),
        TransferEvent::Exists(prompt) => panic!("asked about {}", prompt.target().name),
    }
}

async fn next(events: &mut TransferEvents) -> TransferEvent {
    let event = timeout(Duration::from_secs(30), events.next()).await;
    event.expect("it goes on").expect("it tells the end")
}

fn failed(problems: &[Problem]) -> Vec<(String, FileError)> {
    let failed = problems.iter().map(|it| (it.path.text(), it.error.clone()));
    let mut failed: Vec<_> = failed.collect();
    failed.sort_by(|a, b| a.0.cmp(&b.0));
    failed
}

fn no_parts(side: &Side) {
    let all = side.all();
    assert!(!all.iter().any(|path| path.ends_with(".part")), "{all:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn copies_in_every_direction() {
    let large = content(3_000_001);
    for (from, to) in [
        (Side::device(), Side::device()),
        (Side::device(), Side::host().await),
        (Side::host().await, Side::device()),
        (Side::host().await, Side::host().await),
    ] {
        from.write("tree/large", &large);
        from.write("tree/empty", "");
        from.write("tree/deep/er/small", "small");
        from.folder("tree/nothing/in it");
        from.write("alone.txt", "alone");
        assert_eq!(copied(&from, &["tree", "alone.txt"], &to, "").await, []);
        assert_eq!(to.all(), from.all());
        assert!(to.read("tree/large") == large);
        assert_eq!(to.read("tree/empty"), b"");
        assert_eq!(to.read("tree/deep/er/small"), b"small");
        assert_eq!(to.read("alone.txt"), b"alone");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn copies_within_one_side() {
    for side in Side::both().await {
        side.write("a/file", "text");
        side.folder("b");
        assert_eq!(copied(&side, &["a"], &side, "b").await, []);
        assert_eq!(side.read("b/a/file"), b"text");
        assert_eq!(side.read("a/file"), b"text");
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn keeps_rights_and_times_but_nothing_that_gives_rights_to_others() {
    use std::time::UNIX_EPOCH;

    let time = |path: &str| UNIX_EPOCH + Duration::from_secs(1_000_000_000 + path.len() as u64);
    let modes = [
        ("tree/run", 0o4755, 0o755),
        ("tree/shared", 0o2664, 0o664),
        ("tree/secret", 0o600, 0o600),
        ("tree/read only", 0o444, 0o444),
        ("tree/private", 0o1700, 0o700),
        ("tree/locked", 0o500, 0o500),
        ("tree", 0o3775, 0o775),
    ];
    for (from, to) in [
        (Side::device(), Side::host().await),
        (Side::host().await, Side::device()),
    ] {
        for file in [
            "tree/run",
            "tree/shared",
            "tree/secret",
            "tree/read only",
            "tree/locked/x",
        ] {
            from.write(file, "x");
        }
        from.folder("tree/private");
        for (path, mode, _) in modes {
            let entry = fs::File::open(from.disk.join(path)).unwrap();
            entry.set_modified(time(path)).unwrap();
            from.set_mode(path, mode);
        }
        assert_eq!(copied(&from, &["tree"], &to, "").await, []);
        for (path, _, expected) in modes {
            assert_eq!(to.mode(path), expected, "{path}: {:o}", to.mode(path));
            let there = to.files.details(&to.at(path)).await.unwrap();
            assert_eq!(there.modified, Some(time(path)), "{path}");
        }
        assert_eq!(to.read("tree/locked/x"), b"x");
        for side in [&from, &to] {
            // So that the test can remove it.
            side.set_mode("tree/locked", 0o700);
        }
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn copies_links_as_they_are_but_follows_a_chosen_one() {
    for (from, to) in [
        (Side::device(), Side::host().await),
        (Side::host().await, Side::device()),
    ] {
        from.write("real/file", "text");
        from.folder("tree/inner");
        from.link("tree/to-file", "../real/file");
        from.link("tree/to-nothing", "/nowhere");
        from.link("tree/inner/up", "..");
        from.link("chosen", "real");
        from.link("broken", "nothing");
        let problems = copied(&from, &["tree", "chosen", "broken"], &to, "").await;
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].path, from.at("broken"));
        assert_eq!(problems[0].error, FileError::NotFound);
        let expected = [
            "chosen/",
            "chosen/file",
            "tree/",
            "tree/inner/",
            "tree/inner/up",
            "tree/to-file",
            "tree/to-nothing",
        ];
        assert_eq!(to.all(), expected);
        for (link, leads_to) in [
            ("tree/to-file", "../real/file"),
            ("tree/to-nothing", "/nowhere"),
            ("tree/inner/up", ".."),
        ] {
            let there = fs::read_link(to.disk.join(link)).unwrap();
            assert_eq!(there.to_str().unwrap(), leads_to);
        }
        // Once more changes nothing.
        assert_eq!(copied(&from, &["tree"], &to, "").await, []);
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn never_writes_outside_the_folder() {
    let host = Side::host().await;
    host.write("tree/file", "x");
    host.write("outside", "x");
    let invent = |folder, name, kind| host.the_host().invent(folder, name, kind);
    invent("/tree", b"../../.ssh/authorized_keys", EntryKind::File);
    invent("/tree", b"/etc/passwd", EntryKind::File);
    invent("/tree", b"..\\..\\x", EntryKind::File);
    // First a link, and then something that seems to be in it.
    invent("/tree", b"trap", EntryKind::Link);
    invent("/tree", b"trap", EntryKind::Folder);
    invent("/tree", b"both", EntryKind::Link);
    invent("/tree", b"both", EntryKind::File);

    let device = Side::device();
    device.folder("target");
    device.folder("outside");
    for _ in 0..2 {
        let (_handle, mut events) = copy(&host, &["tree"], &device, "target");
        loop {
            match next(&mut events).await {
                TransferEvent::Exists(prompt) => {
                    prompt.answer(cryterm_files::ExistsAnswer::Replace, true);
                }
                TransferEvent::Finished { problems, .. } => {
                    assert!(!problems.is_empty());
                    break;
                }
                TransferEvent::Stopped { error, .. } => panic!("{error}"),
            }
        }
        let all = device.all();
        let outside = all.iter().filter(|path| !path.starts_with("target/"));
        assert_eq!(outside.collect::<Vec<_>>(), ["outside/"]);
        no_parts(&device);
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn never_writes_through_a_link_that_is_there() {
    for to in Side::both().await {
        let from = Side::host().await;
        from.write("tree/sub/new", "evil");
        from.write("tree/config", "evil");
        to.folder("outside");
        to.write("precious", "mine");
        to.folder("target/tree");
        // As an earlier copy of a hostile host could have left them.
        to.link("target/tree/sub", "../../outside");
        to.link("target/tree/config", "../../precious");
        let problems = copied(&from, &["tree"], &to, "target").await;
        let exists = FileError::AlreadyExists;
        let expected = [
            ("/tree/config".to_owned(), exists.clone()),
            ("/tree/sub".to_owned(), exists),
        ];
        assert_eq!(failed(&problems), expected);
        assert_eq!(to.read("precious"), b"mine");
        assert!(
            fs::read_dir(to.disk.join("outside"))
                .unwrap()
                .next()
                .is_none()
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn goes_on_when_a_file_cannot_be_read() {
    let host = Side::host().await;
    for path in ["tree/a", "tree/secret", "tree/z", "tree/locked/x"] {
        host.write(path, "x");
    }
    host.the_host().set_mode("/tree/secret", 0);
    host.the_host().set_mode("/tree/locked", 0);
    let device = Side::device();
    let problems = copied(&host, &["tree", "missing"], &device, "").await;
    let expected = [
        ("/missing".to_owned(), FileError::NotFound),
        ("/tree/locked".to_owned(), FileError::NotAllowed),
        ("/tree/secret".to_owned(), FileError::NotAllowed),
    ];
    assert_eq!(failed(&problems), expected);
    assert_eq!(device.all(), ["tree/", "tree/a", "tree/z"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn shows_a_file_only_when_it_is_whole() {
    let (device, host) = (Side::device(), Side::host().await);
    device.write("large", content(10_000_000));
    host.the_host().delay(Duration::from_millis(1));
    let (handle, mut events) = copy(&device, &["large"], &host, "");
    let mut names = Vec::new();
    let ended = loop {
        tokio::select! {
            event = events.next() => break event,
            () = tokio::time::sleep(Duration::from_millis(20)) => names.extend(host.all()),
        }
    };
    assert!(matches!(ended, Some(TransferEvent::Finished { .. })));
    names.dedup();
    let [part, rest @ ..] = &names[..] else {
        panic!("it was too fast");
    };
    let random = part
        .strip_prefix(".cryterm-")
        .and_then(|part| part.strip_suffix(".part"));
    assert_eq!(random.map(str::len), Some(16), "{part}");
    assert!(rest.is_empty() || rest == ["large"], "{names:?}");
    assert_eq!(host.all(), ["large"]);
    let Progress {
        files,
        bytes,
        total,
        current,
        ..
    } = handle.progress();
    assert_eq!((files, bytes), (1, 10_000_000));
    assert_eq!((total, current), (Some((1, 10_000_000)), None));
}

#[tokio::test(flavor = "multi_thread")]
async fn removes_what_is_half_done_when_it_is_cancelled() {
    for drops_the_handle in [false, true] {
        for (from, to) in [
            (Side::device(), Side::host().await),
            (Side::host().await, Side::device()),
        ] {
            from.write("small", "small");
            for name in ["a", "b", "c"] {
                from.write(name, content(20_000_000));
            }
            let host = from.host.as_ref().or(to.host.as_ref()).unwrap();
            host.delay(Duration::from_millis(1));
            let (handle, mut events) = copy(&from, &["small", "a", "b", "c"], &to, "");
            timeout(Duration::from_secs(20), async {
                while handle.progress().bytes < 1_000_000 || !to.has("small") {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("it copies");
            assert!(handle.progress().current.is_some());
            assert!(handle.progress().bytes_per_second > 0);
            let ended = handle.ended();
            match drops_the_handle {
                true => drop(handle),
                false => handle.cancel(),
            }
            let ended = timeout(Duration::from_secs(5), ended).await;
            ended.expect("it ends soon");
            assert!(events.next().await.is_none());
            assert_eq!(to.all(), ["small"]);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn copies_many_small_files_and_can_be_cancelled_meanwhile() {
    let (host, device) = (Side::host().await, Side::device());
    host.folder("many");
    for index in 0..20_000 {
        fs::write(host.disk.join(format!("many/{index}")), "x").unwrap();
    }
    let (handle, mut events) = copy(&host, &["many"], &device, "");
    timeout(Duration::from_secs(20), async {
        while handle.progress().files < 100 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("it copies");
    let asked = std::time::Instant::now();
    assert_eq!(handle.progress().total, Some((20_000, 20_000)));
    assert!(asked.elapsed() < Duration::from_millis(50));
    let ended = handle.ended();
    handle.cancel();
    timeout(Duration::from_secs(1), ended)
        .await
        .expect("it ends at once");
    assert!(events.next().await.is_none());
    no_parts(&device);

    let device = Side::device();
    let (_handle, mut events) = copy(&host, &["many"], &device, "");
    let finished = timeout(Duration::from_secs(120), events.next()).await;
    assert!(matches!(
        finished.expect("it ends"),
        Some(TransferEvent::Finished { problems, .. }) if problems.is_empty()
    ));
    assert_eq!(device.all().len(), 20_001);
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn copies_names_of_any_length_and_encoding() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt as _};

    let long = [b'x'; 255];
    for (from, to) in [
        (Side::device(), Side::host().await),
        (Side::host().await, Side::device()),
    ] {
        from.folder("tree");
        for name in [
            &long[..],
            b"caf\xe9 \x1b\n",
            b"CON",
            b"a:b\\c",
            b"~",
            b"-rf",
        ] {
            let path = from.disk.join("tree").join(OsStr::from_bytes(name));
            fs::write(path, name).unwrap();
        }
        assert_eq!(copied(&from, &["tree"], &to, "").await, []);
        for entry in fs::read_dir(to.disk.join("tree")).unwrap() {
            let entry = entry.unwrap();
            assert_eq!(
                fs::read(entry.path()).unwrap(),
                entry.file_name().as_bytes()
            );
        }
        assert_eq!(to.all().len(), 7);
    }
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn refuses_names_that_windows_cannot_have() {
    let (host, device) = (Side::host().await, Side::device());
    host.write("tree/good", "x");
    for name in [&b"CON"[..], b"a:b", b"..\\x", b"dot.", b"caf\xe9"] {
        host.the_host().invent("/tree", name, EntryKind::File);
    }
    let problems = copied(&host, &["tree"], &device, "").await;
    assert_eq!(problems.len(), 5);
    assert!(problems.iter().all(|it| it.error == FileError::InvalidName));
    assert_eq!(device.all(), ["tree/", "tree/good"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn refuses_to_copy_something_into_itself() {
    for side in Side::both().await {
        side.write("tree/inner/file", "x");
        side.write("file", "x");
        let before = side.all();
        for (source, folder) in [
            ("tree", "tree"),
            ("tree", "tree/inner"),
            ("tree", ""),
            ("file", ""),
            ("tree/inner", "tree"),
        ] {
            let problems = copied(&side, &[source], &side, folder).await;
            let path = side.at(source).text();
            assert_eq!(failed(&problems), [(path, FileError::InvalidName)]);
        }
        assert_eq!(side.all(), before);
        assert_eq!(side.read("file"), b"x");
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn notices_that_it_is_the_same_place_behind_a_link() {
    for side in Side::both().await {
        side.write("tree/inner/file", "x");
        side.write("file", "x");
        side.folder("other");
        side.link("link", "tree");
        side.link("other/file", "../file");
        for (source, folder) in [("tree", "link/inner"), ("link", "tree"), ("file", "other")] {
            let problems = copied(&side, &[source], &side, folder).await;
            let path = side.at(source).text();
            assert_eq!(failed(&problems), [(path, FileError::InvalidName)]);
        }
        assert_eq!(side.read("file"), b"x");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn stops_when_the_connection_is_lost() {
    let (device, host) = (Side::device(), Side::host().await);
    device.write("large", content(10_000_000));
    host.the_host().hang_up_after(2_000_000);
    let (_handle, mut events) = copy(&device, &["large"], &host, "");
    let event = next(&mut events).await;
    assert!(matches!(
        event,
        TransferEvent::Stopped {
            error: FileError::ConnectionLost,
            ..
        }
    ));
    assert!(events.next().await.is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn needs_paths_that_belong_to_the_side() {
    let (device, host) = (Side::device(), Side::host().await);
    device.write("file", "x");
    let order = Order {
        from: Files::Device,
        sources: vec![device.at("file")],
        to: host.files.clone(),
        folder: FilePath::Device(device.disk.clone()),
    };
    let (_handle, mut events) = start(order, &Handle::current());
    let TransferEvent::Finished { problems, .. } = next(&mut events).await else {
        panic!("it finishes");
    };
    assert_eq!(problems[0].error, FileError::Unsupported);
}

/// Many programs empty a file before they write it anew.
#[tokio::test(flavor = "multi_thread")]
async fn notices_that_a_file_was_empty_for_a_while() {
    let (from, to) = (Side::host().await, Side::device());
    from.write("file", content(5_000_000));
    from.the_host().delay(Duration::from_millis(100));
    let (handle, mut events) = copy(&from, &["file"], &to, "");
    let rewritten = content(5_100_000);
    timeout(Duration::from_secs(20), async {
        while handle.progress().bytes == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("it begins");
    from.write("file", "");
    // The next answer is that the file ends here. The Host still has to answer what else
    // was asked, for more than a second, before the copy looks at the file again.
    tokio::time::sleep(Duration::from_millis(800)).await;
    from.write("file", rewritten);
    let TransferEvent::Finished { problems, .. } = next(&mut events).await else {
        panic!("it ends");
    };
    assert_eq!(
        failed(&problems),
        [("/file".to_owned(), FileError::Changed)]
    );
    assert_eq!(to.all(), [""; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn does_not_mix_what_a_file_was_and_what_it_became() {
    // Written anew, and going on as a log.
    for grows in [false, true] {
        let (from, to) = (Side::host().await, Side::device());
        from.write("file", content(5_000_000));
        from.the_host().delay(Duration::from_millis(5));
        let (handle, mut events) = copy(&from, &["file"], &to, "");
        timeout(Duration::from_secs(20), async {
            while handle.progress().bytes == 0 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("it begins");
        match grows {
            true => from.append("file", &content(5_100_000)[5_000_000..]),
            false => from.write("file", content(4_900_000)),
        }
        let TransferEvent::Finished { problems, .. } = next(&mut events).await else {
            panic!("it ends");
        };
        match grows {
            true => {
                assert_eq!(problems, []);
                let copied = to.read("file");
                assert!(copied.len() >= 5_000_000 && content(5_100_000).starts_with(&copied));
            }
            false => {
                assert_eq!(
                    failed(&problems),
                    [("/file".to_owned(), FileError::Changed)]
                );
                assert_eq!(to.all(), [""; 0]);
            }
        }
    }
}
