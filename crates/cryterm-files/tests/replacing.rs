//! What happens to files that are there already when others are copied to their place.

mod support;

use std::{
    fs,
    path::Path,
    time::{Duration, UNIX_EPOCH},
};

use cryterm_files::{
    EntryKind, ExistsAnswer, FileError, Files, Order, Problem, TransferEvent, WorkingCopyFolder,
    put_file_beside, replace_file, start,
};
use support::{Side, content};
use tokio::{runtime::Handle, time::timeout};

/// Copies `sources` and gives these answers. Returns the names it asked about and the
/// problems.
async fn copy(
    from: &Side,
    sources: &[&str],
    to: &Side,
    answers: &[(ExistsAnswer, bool)],
) -> (Vec<String>, Vec<Problem>) {
    let order = Order {
        from: from.files.clone(),
        sources: sources.iter().map(|source| from.at(source)).collect(),
        to: to.files.clone(),
        folder: to.root.clone(),
    };
    let (_handle, mut events) = start(order, &Handle::current());
    let mut answers = answers.iter();
    let mut asked = Vec::new();
    loop {
        let event = timeout(Duration::from_secs(20), events.next()).await;
        match event.expect("it goes on").expect("it tells the end") {
            TransferEvent::Exists(prompt) => {
                assert_eq!(prompt.source().name, prompt.target().name);
                asked.push(prompt.target().name.clone());
                let (answer, for_all) = answers.next().expect("a further question");
                prompt.answer(*answer, *for_all);
            }
            TransferEvent::Finished { problems, .. } => return (asked, problems),
            TransferEvent::Stopped { error, .. } => panic!("stopped: {error}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn does_what_the_answer_says() {
    for to in Side::both().await {
        let from = Side::device();
        for name in ["a.tar.gz", "b", "c"] {
            from.write(name, "new");
            to.write(name, "old");
        }
        to.write("a (2).tar.gz", "old too");
        let sources = ["a.tar.gz", "b", "c", "d"];
        from.write("d", "new");
        // They ask in the order in which they were chosen, or nearly so.
        let (mut asked, mut answered) = (Vec::new(), 0);
        let order = Order {
            from: from.files.clone(),
            sources: sources.iter().map(|source| from.at(source)).collect(),
            to: to.files.clone(),
            folder: to.root.clone(),
        };
        let (handle, mut events) = start(order, &Handle::current());
        let problems = loop {
            match events.next().await.expect("it tells the end") {
                TransferEvent::Exists(prompt) => {
                    assert_eq!((prompt.source().size, prompt.target().size), (3, 3));
                    let name = prompt.source().name.clone();
                    match &name[..] {
                        "a.tar.gz" => prompt.answer(ExistsAnswer::KeepBoth, false),
                        "b" => prompt.answer(ExistsAnswer::Replace, false),
                        // The same as to skip it.
                        _ => drop(prompt),
                    }
                    asked.push(name);
                    answered += 1;
                }
                TransferEvent::Finished { problems, .. } => break problems,
                TransferEvent::Stopped { error, .. } => panic!("{error}"),
            }
        };
        assert_eq!((problems, answered), (vec![], 3));
        let progress = handle.progress();
        assert_eq!((progress.files, progress.bytes), (3, 9));
        assert_eq!(progress.total, Some((3, 9)));
        let expected = ["a (2).tar.gz", "a (3).tar.gz", "a.tar.gz", "b", "c", "d"];
        assert_eq!(to.all(), expected);
        for (name, content) in [
            ("a.tar.gz", "old"),
            ("a (2).tar.gz", "old too"),
            ("a (3).tar.gz", "new"),
            ("b", "new"),
            ("c", "old"),
            ("d", "new"),
        ] {
            assert_eq!(to.read(name), content.as_bytes(), "{name}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn does_not_ask_again_after_an_answer_for_all() {
    let names: Vec<_> = (0..30).map(|index| format!("folder/{index}")).collect();
    for (answer, old, new) in [
        (ExistsAnswer::Replace, 0, 30),
        (ExistsAnswer::KeepBoth, 30, 30),
        (ExistsAnswer::Skip, 30, 0),
    ] {
        let (from, to) = (Side::device(), Side::host().await);
        for name in &names {
            from.write(name, "new");
            to.write(name, "old");
        }
        to.write("folder/stays", "other");
        let (asked, problems) = copy(&from, &["folder"], &to, &[(answer, true)]).await;
        assert_eq!((asked.len(), problems), (1, vec![]));
        let all = to.all();
        let count = |content: &[u8]| {
            all.iter()
                .filter(|path| !path.ends_with('/') && to.read(path) == content)
                .count()
        };
        assert_eq!(
            (count(b"old"), count(b"new"), count(b"other")),
            (old, new, 1)
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn copies_other_files_while_it_asks() {
    let (from, to) = (Side::device(), Side::host().await);
    from.write("0", "new");
    to.write("0", "old");
    for index in 1..20 {
        from.write(&index.to_string(), "new");
    }
    let sources: Vec<_> = (0..20).map(|index| from.at(&index.to_string())).collect();
    let order = Order {
        from: from.files.clone(),
        sources,
        to: to.files.clone(),
        folder: to.root.clone(),
    };
    let (handle, mut events) = start(order, &Handle::current());
    let Some(TransferEvent::Exists(prompt)) = events.next().await else {
        panic!("it asks");
    };
    timeout(Duration::from_secs(10), async {
        while !handle.progress().is_waiting_for_answer {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("everything else is done");
    assert_eq!(handle.progress().files, 19);
    assert_eq!(to.all().len(), 20);
    assert_eq!(to.read("0"), b"old");
    prompt.answer(ExistsAnswer::Replace, false);
    assert!(matches!(
        events.next().await,
        Some(TransferEvent::Finished { .. })
    ));
    assert_eq!(to.read("0"), b"new");
    assert!(!handle.progress().is_waiting_for_answer);
}

#[tokio::test(flavor = "multi_thread")]
async fn never_puts_a_folder_in_the_place_of_a_file_or_a_file_in_that_of_a_folder() {
    for to in Side::both().await {
        let from = Side::device();
        from.write("a/file", "x");
        from.write("b", "x");
        to.write("a", "old");
        to.write("b/file", "old");
        let (asked, problems) = copy(&from, &["a", "b"], &to, &[]).await;
        assert_eq!(asked, [""; 0]);
        let problems: Vec<_> = problems.iter().map(|it| (&it.path, &it.error)).collect();
        let exists = FileError::AlreadyExists;
        assert_eq!(
            problems,
            [(&from.at("a"), &exists), (&from.at("b"), &exists)]
        );
        assert_eq!(to.all(), ["a", "b/", "b/file"]);
    }
}

const REPLACE: &[(ExistsAnswer, bool)] = &[(ExistsAnswer::Replace, false)];

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_replaced_file_keeps_its_rights_and_its_owner() {
    // As root, who can give a new file to anybody, and as a user, who cannot.
    for is_root in [true, false] {
        let (from, to) = (Side::device(), Side::host().await);
        let host = to.the_host();
        if is_root {
            host.allow_chown();
        }
        from.write("config", content(1_000_000));
        from.set_mode("config", 0o755);
        to.write("config", "old");
        host.set_mode("/config", 0o662);
        host.set_owner("/config", 0, 33);
        let (_, problems) = copy(&from, &["config"], &to, REPLACE).await;
        assert_eq!(problems, []);
        assert_eq!(host.owner("/config"), (0, 33), "is root: {is_root}");
        assert_eq!(host.mode("/config"), 0o662);
        assert!(to.read("config") == content(1_000_000));
        assert_eq!(to.all(), ["config"]);
    }

    let (from, to) = (Side::device(), Side::device());
    from.write("config", "new");
    to.write("config", "old");
    to.set_mode("config", 0o640);
    let (_, problems) = copy(&from, &["config"], &to, REPLACE).await;
    assert_eq!(problems, []);
    assert_eq!(
        (to.mode("config"), to.read("config")),
        (0o640, b"new".to_vec())
    );
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_link_stays_and_what_it_leads_to_is_replaced() {
    for to in Side::both().await {
        let from = Side::device();
        from.write("site", "new");
        to.write("available/site", "old");
        to.set_mode("available/site", 0o640);
        to.link("site", "available/site");
        let (_, problems) = copy(&from, &["site"], &to, REPLACE).await;
        assert_eq!(problems, []);
        assert_eq!(to.all(), ["available/", "available/site", "site"]);
        let link = fs::read_link(to.disk.join("site")).unwrap();
        assert_eq!(link, Path::new("available/site"));
        assert_eq!(to.read("available/site"), b"new");
        assert_eq!(to.mode("available/site"), 0o640);
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn replaces_also_when_the_new_file_cannot_take_the_place() {
    for has_replace in [true, false] {
        let (from, mut to) = (Side::device(), Side::host().await);
        if !has_replace {
            to.the_host().without_replace();
            to.connect_again().await;
        }
        let host = to.the_host();
        from.write("etc/config", "new");
        to.write("etc/config", "a longer old one");
        host.set_mode("/etc/config", 0o606);
        if has_replace {
            // The folder takes no new files, as `/etc` for most users.
            host.set_mode("/etc", 0o555);
        }
        let (_, problems) = copy(&from, &["etc"], &to, REPLACE).await;
        assert_eq!(problems, []);
        assert_eq!(to.read("etc/config"), b"new");
        assert_eq!(host.mode("/etc/config"), 0o606);
        assert_eq!(to.all(), ["etc/", "etc/config"]);
        host.set_mode("/etc", 0o755);
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn the_old_file_stays_when_the_new_one_cannot_be_read_or_the_old_one_not_written() {
    let (from, to) = (Side::host().await, Side::host().await);
    from.write("secret", "new");
    from.the_host().set_mode("/secret", 0);
    from.write("foreign", "new");
    to.write("secret", "old");
    to.write("foreign", "old");
    to.the_host().set_mode("/foreign", 0o644);
    to.the_host().set_owner("/foreign", 0, 0);
    let all = &[(ExistsAnswer::Replace, true)];
    let (_, problems) = copy(&from, &["secret", "foreign"], &to, all).await;
    let mut problems: Vec<_> = problems
        .iter()
        .map(|it| (it.path.text(), &it.error))
        .collect();
    problems.sort_by(|a, b| a.0.cmp(&b.0));
    let not_allowed = &FileError::NotAllowed;
    assert_eq!(
        problems,
        [
            ("/foreign".to_owned(), not_allowed),
            ("/secret".to_owned(), not_allowed)
        ]
    );
    assert_eq!(
        (to.read("secret"), to.read("foreign")),
        (b"old".to_vec(), b"old".to_vec())
    );
    assert_eq!(to.all(), ["foreign", "secret"]);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn never_empties_the_old_file_for_one_that_cannot_be_read() {
    for has_replace in [true, false] {
        let (from, mut to) = (Side::host().await, Side::host().await);
        if !has_replace {
            to.the_host().without_replace();
            to.connect_again().await;
        }
        from.write("etc/secret", "new");
        from.the_host().set_mode("/etc/secret", 0);
        to.write("etc/secret", "a longer old one");
        if has_replace {
            to.the_host().set_mode("/etc", 0o555);
        }
        let (_, problems) = copy(&from, &["etc"], &to, REPLACE).await;
        let problems: Vec<_> = problems.iter().map(|it| &it.error).collect();
        assert_eq!(problems, [&FileError::NotAllowed]);
        assert_eq!(to.read("etc/secret"), b"a longer old one");
        to.the_host().set_mode("/etc", 0o755);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_old_file_stays_when_the_connection_breaks() {
    for bytes in [0, 200_000, 1_500_000, 2_900_000] {
        let (from, to) = (Side::device(), Side::host().await);
        from.write("file", content(3_000_000));
        to.write("file", "old");
        let order = Order {
            from: from.files.clone(),
            sources: vec![from.at("file")],
            to: to.files.clone(),
            folder: to.root.clone(),
        };
        let (_handle, mut events) = start(order, &Handle::current());
        let Some(TransferEvent::Exists(prompt)) = events.next().await else {
            panic!("it asks");
        };
        to.the_host().hang_up_after(bytes);
        prompt.answer(ExistsAnswer::Replace, false);
        assert!(matches!(
            events.next().await,
            Some(TransferEvent::Stopped { .. })
        ));
        assert_eq!(to.read("file"), b"old");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn asks_when_the_target_takes_two_names_for_the_same() {
    let (from, to) = (Side::host().await, Side::host().await);
    from.write("tree/README", "1");
    if from.disk.join("tree/readme").exists() {
        // The disk of this computer is such a target, and cannot be the source.
        return;
    }
    from.write("tree/readme", "2");
    to.the_host().ignore_case();
    let keep = &[(ExistsAnswer::KeepBoth, false)];
    let (asked, problems) = copy(&from, &["tree"], &to, keep).await;
    assert_eq!((asked.len(), problems), (1, vec![]));
    let all = to.all();
    assert_eq!(all.len(), 3, "{all:?}");
    let mut contents: Vec<_> = all[1..].iter().map(|path| to.read(path)).collect();
    contents.sort();
    assert_eq!(contents, [b"1", b"2"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_for_all_is_not_for_two_files_of_the_same_transfer() {
    for to in Side::both().await {
        let from = Side::device();
        from.write("a/x", "1");
        from.write("b/x", "2");
        to.write("x", "old");
        let answers = &[
            (ExistsAnswer::Replace, true),
            (ExistsAnswer::KeepBoth, false),
        ];
        let (asked, problems) = copy(&from, &["a/x", "b/x"], &to, answers).await;
        assert_eq!((asked.len(), problems), (2, vec![]));
        assert_eq!(to.all(), ["x", "x (2)"]);
        let mut contents = [to.read("x"), to.read("x (2)")];
        contents.sort();
        assert_eq!(contents, [b"1", b"2"]);
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_for_all_is_not_for_a_link_to_another_copy() {
    for to in Side::both().await {
        let from = Side::device();
        from.write("x", "1");
        from.write("y", "2");
        to.write("y", "old");
        std::os::unix::fs::symlink("y", to.disk.join("x")).unwrap();
        let answers = &[
            (ExistsAnswer::Replace, true),
            (ExistsAnswer::KeepBoth, false),
        ];
        let (asked, problems) = copy(&from, &["x", "y"], &to, answers).await;
        assert_eq!((asked.len(), problems), (2, vec![]));
        let mut contents: Vec<_> = to.all().iter().map(|path| to.read(path)).collect();
        contents.sort();
        contents.dedup();
        assert_eq!(contents, [b"1", b"2"]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_for_all_is_not_for_a_copy_with_a_number() {
    let (from, to) = (Side::device(), Side::host().await);
    let many: Vec<_> = (0..200).map(|number| format!("file {number}")).collect();
    let mut sources = vec!["x", "y"];
    sources.extend(many.iter().map(String::as_str));
    sources.push("x (2)");
    for name in &sources {
        from.write(name, *name);
    }
    to.write("x", "old");
    to.write("y", "old");
    let answers = &[
        (ExistsAnswer::KeepBoth, false),
        (ExistsAnswer::Replace, true),
        (ExistsAnswer::KeepBoth, false),
    ];
    let (_, problems) = copy(&from, &sources, &to, answers).await;
    assert_eq!(problems, []);
    let contents: Vec<_> = to.all().iter().map(|path| to.read(path)).collect();
    for name in ["x", "x (2)"] {
        assert!(contents.contains(&name.as_bytes().to_vec()), "{name}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_survives_when_it_is_copied_onto_itself_over_two_hosts() {
    let from = Side::host().await;
    from.write("file", content(3_000_000));
    let mut to = from.same().await;
    to.the_host().without_replace();
    to.connect_again().await;
    copy(&from, &["file"], &to, REPLACE).await;
    assert!(from.read("file") == content(3_000_000));
}

#[tokio::test(flavor = "multi_thread")]
async fn copies_what_the_source_is_when_its_turn_comes() {
    let (from, to) = (Side::host().await, Side::device());
    from.write("file", "listed");
    to.write("file", "old");
    let order = Order {
        from: from.files.clone(),
        sources: vec![from.at("file")],
        to: to.files.clone(),
        folder: to.root.clone(),
    };
    let (_handle, mut events) = start(order, &Handle::current());
    let Some(TransferEvent::Exists(prompt)) = events.next().await else {
        panic!("it asks");
    };
    from.write("file", "changed since then");
    let time = UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    let file = fs::File::options().write(true).open(from.disk.join("file"));
    file.unwrap().set_modified(time).unwrap();
    prompt.answer(ExistsAnswer::Replace, false);
    let end = events.next().await;
    assert!(matches!(end, Some(TransferEvent::Finished { problems, .. }) if problems.is_empty()));
    assert_eq!(to.read("file"), b"changed since then");
    let copied = to.files.details(&to.at("file")).await.unwrap();
    assert_eq!(copied.modified, Some(time));
}

#[tokio::test(flavor = "multi_thread")]
async fn removes_what_a_broken_upload_has_left_with_the_next_one() {
    let (device, mut host) = (Side::device(), Side::host().await);
    let folder = WorkingCopyFolder::open(device.disk.join("copies")).unwrap();
    let copy = folder.create(&"/config".into()).unwrap();
    host.write("config", "old");
    for (index, size) in [3_000_000, 3_000_000, 2_000_000].into_iter().enumerate() {
        let is_broken = index < 2;
        fs::write(copy.path(), content(size)).unwrap();
        if is_broken {
            host.the_host().hang_up_after(1_000_000);
        }
        let Files::Host(files) = &host.files else {
            unreachable!();
        };
        let uploaded = replace_file(&copy, files, &"/config".into(), None).await;
        assert_eq!(uploaded.is_err(), is_broken);
        assert!(host.all().len() <= 2, "{:?}", host.all());
        host.connect_again().await;
    }
    assert_eq!(host.all(), ["config"]);
    assert!(host.read("config") == content(2_000_000));
}

#[tokio::test(flavor = "multi_thread")]
async fn puts_a_working_copy_back() {
    let (device, host) = (Side::device(), Side::host().await);
    let folder = WorkingCopyFolder::open(device.disk.join("copies")).unwrap();
    let source = folder.create(&"/etc/config".into()).unwrap();
    fs::write(source.path(), "new content").unwrap();
    host.write("etc/config", "old");
    host.the_host().set_mode("/etc/config", 0o604);
    let cryterm_files::Files::Host(files) = &host.files else {
        unreachable!();
    };
    let there = replace_file(&source, files, &"/etc/config".into(), Some(0o640))
        .await
        .unwrap();
    assert_eq!(
        (there.size, there.kind, there.mode),
        (11, EntryKind::File, Some(0o604))
    );
    assert_eq!(there.path, host.at("etc/config"));
    let again = host.files.details(&there.path).await.unwrap();
    assert_eq!((there.modified, there.size), (again.modified, again.size));
    assert_eq!(host.read("etc/config"), b"new content");

    // Somebody has deleted it meanwhile.
    fs::remove_file(host.disk.join("etc/config")).unwrap();
    replace_file(&source, files, &"/etc/config".into(), Some(0o640))
        .await
        .unwrap();
    assert_eq!(host.read("etc/config"), b"new content");
    assert_eq!(host.the_host().mode("/etc/config"), 0o640);

    let missing = replace_file(&source, files, &"/missing/config".into(), None).await;
    assert_eq!(missing.err(), Some(FileError::NotFound));
    let folder = replace_file(&source, files, &"/etc".into(), None).await;
    assert_eq!(folder.err(), Some(FileError::AlreadyExists));
    assert_eq!(host.all(), ["etc/", "etc/config"]);

    host.write("etc/config", "changed");
    let beside = put_file_beside(&source, files, &"/etc/config".into(), Some(0o604))
        .await
        .unwrap();
    assert_eq!(beside.path, host.at("etc/config (2)"));
    assert_eq!((beside.size, beside.mode), (11, Some(0o604)));
    assert_eq!(host.read("etc/config"), b"changed");
}

#[tokio::test]
async fn fetches_a_working_copy() {
    let (device, host) = (Side::device(), Side::host().await);
    let cryterm_files::Files::Host(files) = &host.files else {
        unreachable!();
    };
    host.write("etc/config", "content");
    host.the_host().set_mode("/etc/config", 0o604);
    let folder = WorkingCopyFolder::open(device.disk.join("copies")).unwrap();
    let mut copy = folder.create(&"/etc/config".into()).unwrap();
    let there = copy.fetch(files, &"/etc/config".into()).await.unwrap();
    assert_eq!((there.size, there.mode), (7, Some(0o604)));
    assert_eq!(fs::read(copy.path()).unwrap(), b"content");
    assert!(!copy.has_changes().unwrap());
    fs::write(copy.path(), "longer content").unwrap();
    assert!(copy.has_changes().unwrap());

    let folder = copy.fetch(files, &"/etc".into()).await;
    assert_eq!(folder.err(), Some(FileError::Unsupported));
}
