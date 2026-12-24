//! Going on with a transfer that has stopped.

mod support;

use std::{
    fs,
    time::{Duration, SystemTime},
};

use cryterm_files::{
    ExistsAnswer, FileError, Order, Problem, Rest, TransferEvent, TransferEvents, resume, start,
};
use support::{Side, content};
use tokio::{runtime::Handle, time::timeout};

const SIZE: usize = 5_000_000;

/// What a transfer has come to, with every question answered by replacing.
enum End {
    Finished(Vec<Problem>, Rest),
    Stopped(Rest),
}

async fn end(mut events: TransferEvents) -> End {
    loop {
        let event = timeout(Duration::from_secs(20), events.next()).await;
        match event.expect("it goes on").expect("it tells the end") {
            TransferEvent::Exists(prompt) => prompt.answer(ExistsAnswer::Replace, true),
            TransferEvent::Finished { problems, rest } => return End::Finished(problems, rest),
            TransferEvent::Stopped { rest, .. } => return End::Stopped(rest),
        }
    }
}

async fn first(from: &Side, source: &str, to: &Side) -> End {
    let order = Order {
        from: from.files.clone(),
        sources: vec![from.at(source)],
        to: to.files.clone(),
        folder: to.root.clone(),
    };
    let (_handle, events) = start(order, &Handle::current());
    end(events).await
}

/// Over new connections, as the old ones are gone.
async fn again(rest: Rest, from: &mut Side, to: &mut Side) -> End {
    for side in [&mut *from, &mut *to] {
        side.connect_again().await;
    }
    let (_handle, events) = resume(
        rest,
        from.files.clone(),
        to.files.clone(),
        &Handle::current(),
    );
    end(events).await
}

impl End {
    fn rest(self) -> Rest {
        match self {
            Self::Stopped(rest) => rest,
            Self::Finished(..) => panic!("it finished"),
        }
    }

    fn finished(self) -> (Vec<Problem>, Rest) {
        match self {
            Self::Finished(problems, rest) => (problems, rest),
            Self::Stopped(_) => panic!("it stopped"),
        }
    }
}

async fn directions() -> [(Side, Side); 3] {
    [
        (Side::device(), Side::host().await),
        (Side::host().await, Side::device()),
        (Side::host().await, Side::host().await),
    ]
}

/// The one whose connection breaks.
fn fragile<'a>(from: &'a Side, to: &'a Side) -> &'a cryterm_files_testing::FileHost {
    to.host.as_ref().or(from.host.as_ref()).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn completes_a_file_wherever_it_broke_off() {
    let expected = content(SIZE);
    for replaces in [false, true] {
        for share in 0..12 {
            for (mut from, mut to) in directions().await {
                from.write("file", &expected);
                if replaces {
                    to.write("file", "old");
                }
                let bytes = SIZE as u64 * share / 11;
                fragile(&from, &to).hang_up_after(bytes);
                let rest = match first(&from, "file", &to).await {
                    End::Stopped(rest) => rest,
                    // Everything had arrived.
                    End::Finished(..) => continue,
                };
                let (problems, _) = again(rest, &mut from, &mut to).await.finished();
                assert_eq!(problems, []);
                assert!(to.read("file") == expected, "broke off after {bytes}");
                assert_eq!(to.all(), ["file"]);
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn completes_a_file_after_many_breaks() {
    let expected = content(SIZE);
    for (mut from, mut to) in directions().await {
        from.write("file", &expected);
        fragile(&from, &to).hang_up_after(300_000);
        let mut last = first(&from, "file", &to).await;
        let mut breaks = 0;
        let problems = loop {
            match last {
                End::Finished(problems, _) => break problems,
                End::Stopped(rest) => {
                    breaks += 1;
                    assert!(breaks < 100, "it gets nowhere");
                    // More than what may be on its way, so that there is progress.
                    fragile(&from, &to).hang_up_after(2_500_000);
                    last = again(rest, &mut from, &mut to).await;
                }
            }
        };
        assert_eq!(problems, []);
        assert!(breaks > 1);
        assert!(to.read("file") == expected);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sends_only_what_is_missing() {
    let size = 20_000_000;
    for (mut from, mut to) in directions().await {
        from.write("file", content(size));
        fragile(&from, &to).hang_up_after(15_000_000);
        let rest = first(&from, "file", &to).await.rest();
        let before = fragile(&from, &to).transferred();
        again(rest, &mut from, &mut to).await.finished();
        let sent = fragile(&from, &to).transferred() - before;
        assert!(sent < 8_000_000, "{sent}");
        assert!(to.read("file") == content(size));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn begins_anew_when_the_source_has_changed() {
    for (mut from, mut to) in directions().await {
        from.write("file", content(SIZE));
        fragile(&from, &to).hang_up_after(4_000_000);
        let rest = first(&from, "file", &to).await.rest();
        // Of the same size.
        let changed = vec![7; SIZE];
        from.write("file", &changed);
        let file = fs::File::options()
            .write(true)
            .open(from.disk.join("file"))
            .unwrap();
        file.set_modified(SystemTime::now() + Duration::from_secs(5))
            .unwrap();
        again(rest, &mut from, &mut to).await.finished();
        assert!(to.read("file") == changed);
        assert_eq!(to.all(), ["file"]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn begins_anew_when_nobody_knows_whether_the_source_has_changed() {
    let (mut from, mut to) = (Side::host().await, Side::device());
    from.the_host().without_times();
    from.write("file", content(SIZE));
    from.the_host().hang_up_after(4_000_000);
    let rest = first(&from, "file", &to).await.rest();
    let changed = vec![7; SIZE];
    from.write("file", &changed);
    again(rest, &mut from, &mut to).await.finished();
    assert!(to.read("file") == changed);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_behind_a_link_keeps_its_rights_also_later() {
    let (mut from, mut to) = (Side::host().await, Side::device());
    from.write("real/file", "x");
    from.link("link", "real");
    from.the_host().set_mode("/real", 0);
    let (problems, rest) = first(&from, "link", &to).await.finished();
    assert_eq!(problems.len(), 1);
    from.the_host().set_mode("/real", 0o750);
    let (problems, _) = again(rest, &mut from, &mut to).await.finished();
    assert_eq!(problems, []);
    assert_eq!(to.read("link/file"), b"x");
    assert_eq!(to.mode("link"), 0o750);
}

#[tokio::test(flavor = "multi_thread")]
async fn begins_anew_when_the_part_is_gone_or_too_long() {
    for is_gone in [true, false] {
        for (mut from, mut to) in directions().await {
            from.write("file", content(SIZE));
            fragile(&from, &to).hang_up_after(4_000_000);
            let rest = first(&from, "file", &to).await.rest();
            let all = to.all();
            let [part] = &all[..] else { panic!("{all:?}") };
            match is_gone {
                true => fs::remove_file(to.disk.join(part)).unwrap(),
                false => to.write(part, vec![7; SIZE + 1]),
            }
            again(rest, &mut from, &mut to).await.finished();
            assert!(to.read("file") == content(SIZE));
            assert_eq!(to.all(), ["file"]);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn does_not_read_again_what_has_arrived() {
    let (mut from, mut to) = (Side::host().await, Side::device());
    for index in 0..40 {
        from.write(&format!("tree/{index}"), content(500_000));
    }
    from.the_host().hang_up_after(15_000_000);
    let rest = first(&from, "tree", &to).await.rest();
    let arrived = to
        .all()
        .iter()
        .filter(|path| path.starts_with("tree/") && !path.contains(".part"))
        .count()
        - 1;
    assert!(arrived > 10, "{arrived}");
    let before = from.the_host().transferred();
    let (problems, _) = again(rest, &mut from, &mut to).await.finished();
    assert_eq!(problems, []);
    let read = from.the_host().transferred() - before;
    assert!(read < (40 - arrived as u64) * 500_000 + 1_000_000, "{read}");
    assert_eq!(to.all().len(), 41);
    for index in 0..40 {
        assert!(to.read(&format!("tree/{index}")) == content(500_000));
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn tries_only_what_had_problems() {
    let (mut from, mut to) = (Side::host().await, Side::device());
    from.write("tree/good", content(1_000_000));
    from.write("tree/secret", "s");
    from.write("tree/locked/x", "x");
    from.the_host().set_mode("/tree/secret", 0);
    from.the_host().set_mode("/tree/locked", 0);
    from.the_host().set_mode("/tree", 0o500);
    let (problems, rest) = first(&from, "tree", &to).await.finished();
    assert_eq!(problems.len(), 2);
    assert_eq!(to.mode("tree"), 0o500);

    // One can be read now, the other not yet.
    from.the_host().set_mode("/tree/secret", 0o600);
    let before = from.the_host().transferred();
    let (problems, rest) = again(rest, &mut from, &mut to).await.finished();
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].path, from.at("tree/locked"));
    assert_eq!(problems[0].error, FileError::NotAllowed);
    assert!(from.the_host().transferred() - before < 100_000);
    from.the_host().set_mode("/tree/locked", 0o700);
    let (problems, _) = again(rest, &mut from, &mut to).await.finished();
    assert_eq!(problems, []);
    assert_eq!(
        to.all(),
        [
            "tree/",
            "tree/good",
            "tree/locked/",
            "tree/locked/x",
            "tree/secret"
        ]
    );
    assert_eq!(to.mode("tree"), 0o500);
    to.set_mode("tree", 0o700);
}

#[tokio::test(flavor = "multi_thread")]
async fn remembers_an_answer_for_all() {
    let (mut from, mut to) = (Side::device(), Side::host().await);
    for index in 0..20 {
        from.write(&format!("tree/{index}"), content(500_000));
        to.write(&format!("tree/{index}"), "old");
    }
    to.the_host().hang_up_after(5_000_000);
    let rest = first(&from, "tree", &to).await.rest();
    for side in [&mut from, &mut to] {
        side.connect_again().await;
    }
    let (_handle, mut events) = resume(
        rest,
        from.files.clone(),
        to.files.clone(),
        &Handle::current(),
    );
    let event = events.next().await;
    assert!(matches!(event, Some(TransferEvent::Finished { problems, .. }) if problems.is_empty()));
    for index in 0..20 {
        assert!(to.read(&format!("tree/{index}")) == content(500_000));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn leaves_nothing_behind_when_it_is_given_up() {
    for (from, mut to) in directions().await {
        for index in 0..4 {
            from.write(&format!("tree/{index}"), content(SIZE));
        }
        fragile(&from, &to).hang_up_after(8_000_000);
        let rest = first(&from, "tree", &to).await.rest();
        assert!(to.all().iter().any(|path| path.ends_with(".part")));
        to.connect_again().await;
        rest.remove(&to.files).await;
        assert!(!to.all().iter().any(|path| path.ends_with(".part")));
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn an_old_answer_does_not_lead_through_a_new_link() {
    let (mut from, mut to) = (Side::host().await, Side::device());
    from.write("tree/config", "evil");
    from.the_host().set_mode("/tree/config", 0);
    to.write("target/tree/config", "old");
    to.write("precious", "mine");
    let order = Order {
        from: from.files.clone(),
        sources: vec![from.at("tree")],
        to: to.files.clone(),
        folder: to.at("target"),
    };
    let (_handle, events) = start(order, &Handle::current());
    let (problems, rest) = end(events).await.finished();
    assert_eq!(problems[0].error, FileError::NotAllowed);
    fs::remove_file(to.disk.join("target/tree/config")).unwrap();
    to.link("target/tree/config", "../../precious");
    from.the_host().set_mode("/tree/config", 0o600);
    let (problems, _) = again(rest, &mut from, &mut to).await.finished();
    assert_eq!(problems[0].error, FileError::AlreadyExists);
    assert_eq!(to.read("precious"), b"mine");
}
