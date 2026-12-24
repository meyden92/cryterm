//! Connections for the files of a Host: the login, the end, and many channels at the same
//! time, also over a Jump Host.

use std::{fs, path::Path, time::Duration};

use cryterm_files_testing::{FileHost, USER};
use cryterm_ssh::{
    EndReason, FilesEnd, FilesEvent, FilesEvents, FilesHandle, FilesOptions, Hop, Login,
    LoginQuestion, RemoteFileError, RemoteFiles, SessionTimings, Stop, WriteStart, open_files,
};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    runtime::Handle,
    time::timeout,
};

const TIMINGS: SessionTimings = SessionTimings {
    connect_timeout: Duration::from_secs(5),
    keepalive_interval: Duration::from_millis(500),
    keepalive_max: 2,
};

fn hop(name: &str, host: &FileHost, password: &str) -> Hop {
    Hop {
        host: name.to_owned(),
        port: host.port(),
        login: Login {
            user: USER.to_owned(),
            key: None,
            password: Some(password.to_owned().into()),
        },
        known_host_keys: vec![host.key().clone()],
    }
}

fn open(jump_hosts: Vec<Hop>, target: Hop) -> (FilesHandle, FilesEvents) {
    let options = FilesOptions {
        jump_hosts,
        target,
        timings: TIMINGS,
    };
    open_files(options, &Handle::current())
}

async fn next(events: &mut FilesEvents) -> FilesEvent {
    let event = timeout(Duration::from_secs(20), events.next()).await;
    event.expect("something happens").expect("it is not over")
}

async fn connected(events: &mut FilesEvents) {
    let event = next(events).await;
    let FilesEvent::Connected { home } = event else {
        panic!("{event:?}");
    };
    assert_eq!(home, "/".into());
}

async fn end(events: &mut FilesEvents) -> FilesEnd {
    let event = next(events).await;
    let FilesEvent::Ended(end) = event else {
        panic!("{event:?}");
    };
    assert!(events.next().await.is_none());
    end
}

fn ended(stop: Stop, reason: EndReason) -> FilesEnd {
    FilesEnd::Connection { stop, reason }
}

/// Two Hosts, of which the first leads to the second.
struct Way {
    jump_host: FileHost,
    target: FileHost,
    folder: TempDir,
}

impl Way {
    fn new() -> Self {
        let folder = TempDir::new().unwrap();
        let jump_host = FileHost::start(folder.path(), "jump");
        let target = FileHost::start(folder.path(), "target");
        jump_host.lead_to("target.internal", target.port());
        Self {
            jump_host,
            target,
            folder,
        }
    }

    fn open(&self) -> (FilesHandle, FilesEvents) {
        let jump_host = hop("127.0.0.1", &self.jump_host, "jump");
        let target = hop("target.internal", &self.target, "target");
        open(vec![jump_host], target)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn shows_the_files_of_a_host_until_it_is_closed() {
    let folder = TempDir::new().unwrap();
    fs::write(folder.path().join("notes"), "text").unwrap();
    let host = FileHost::start(folder.path(), "secret");
    let (handle, mut events) = open(vec![], hop("127.0.0.1", &host, "secret"));
    connected(&mut events).await;
    let files = handle.channel().await.unwrap();
    let another = handle.channel().await.unwrap();
    assert!(!files.is_same(&another));
    for files in [&files, &another] {
        let listing = files.list(&"/".into()).await.unwrap();
        assert_eq!(listing.entries[0].name, b"notes");
    }
    assert_eq!(host.logins(), 1);
    assert!(!handle.is_ended());

    handle.close();
    handle.ended().await;
    assert!(handle.is_ended());
    assert_eq!(
        end(&mut events).await,
        ended(Stop::Target, EndReason::ClosedByUser)
    );
    let lost = Some(RemoteFileError::ConnectionLost);
    assert_eq!(files.list(&"/".into()).await.err(), lost);
    assert_eq!(handle.channel().await.err(), lost);
}

#[tokio::test(flavor = "multi_thread")]
async fn ends_when_nobody_has_a_handle_any_more() {
    let folder = TempDir::new().unwrap();
    let host = FileHost::start(folder.path(), "secret");
    let (handle, mut events) = open(vec![], hop("127.0.0.1", &host, "secret"));
    connected(&mut events).await;
    let clone = handle.clone();
    drop(handle);
    assert!(clone.channel().await.is_ok());
    drop(clone);
    assert_eq!(
        end(&mut events).await,
        ended(Stop::Target, EndReason::ClosedByUser)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn asks_for_the_host_key_the_password_and_a_code_on_every_host() {
    let way = Way::new();
    way.jump_host.ask_for_code("111");
    way.target.ask_for_code("222");
    let mut jump_host = hop("127.0.0.1", &way.jump_host, "");
    let mut target = hop("target.internal", &way.target, "");
    for hop in [&mut jump_host, &mut target] {
        hop.known_host_keys.clear();
        hop.login.password = None;
    }
    let (_handle, mut events) = open(vec![jump_host], target);
    for (expected, host, password, code) in [
        (Stop::JumpHost(0), &way.jump_host, "jump", "111"),
        (Stop::Target, &way.target, "target", "222"),
    ] {
        let FilesEvent::HostKey { stop, prompt } = next(&mut events).await else {
            panic!("it asks for the host key");
        };
        assert_eq!((stop, prompt.host_key()), (expected, host.key()));
        prompt.accept();
        for answer in [password, code] {
            let FilesEvent::LoginQuestion { stop, prompt } = next(&mut events).await else {
                panic!("it asks for the login");
            };
            assert_eq!(stop, expected);
            let is_password = matches!(prompt.question(), LoginQuestion::Password(_));
            assert_eq!(is_password, answer == password);
            prompt.answer(vec![answer.to_owned().into()]);
        }
    }
    connected(&mut events).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn tells_where_and_why_it_did_not_connect() {
    let way = Way::new();
    let to = |jump: &str, password: &str| {
        let jump_host = hop("127.0.0.1", &way.jump_host, "jump");
        (vec![jump_host], hop(jump, &way.target, password))
    };
    let (jump_hosts, target) = to("elsewhere", "target");
    let (_handle, mut events) = open(jump_hosts, target);
    let unreachable = ended(Stop::JumpHost(0), EndReason::UnreachableFromJumpHost);
    assert_eq!(end(&mut events).await, unreachable);

    let (jump_hosts, mut target) = to("target.internal", "target");
    target.known_host_keys = vec![way.jump_host.key().clone()];
    let (_handle, mut events) = open(jump_hosts, target);
    assert_eq!(
        end(&mut events).await,
        ended(Stop::Target, EndReason::HostKeyChanged)
    );

    let (jump_hosts, target) = to("target.internal", "wrong");
    let (_handle, mut events) = open(jump_hosts, target);
    let FilesEvent::LoginQuestion { prompt, .. } = next(&mut events).await else {
        panic!("it asks for the password again");
    };
    prompt.cancel();
    assert_eq!(
        end(&mut events).await,
        ended(Stop::Target, EndReason::ClosedByUser)
    );

    way.target.without_sftp();
    let (jump_hosts, target) = to("target.internal", "target");
    let (_handle, mut events) = open(jump_hosts, target);
    assert_eq!(end(&mut events).await, FilesEnd::NotOffered);
}

#[tokio::test(flavor = "multi_thread")]
async fn tells_which_connection_broke() {
    for breaks_at_target in [true, false] {
        let way = Way::new();
        let (handle, mut events) = way.open();
        connected(&mut events).await;
        let files = handle.channel().await.unwrap();
        let (broken, stop) = match breaks_at_target {
            true => (&way.target, Stop::Target),
            false => (&way.jump_host, Stop::JumpHost(0)),
        };
        broken.hang_up();
        assert_eq!(
            end(&mut events).await,
            ended(stop, EndReason::ConnectionLost)
        );
        let listed = files.list(&"/".into()).await;
        assert_eq!(listed.err(), Some(RemoteFileError::ConnectionLost));
    }
}

/// Such as after the computer has slept.
#[tokio::test(flavor = "multi_thread")]
async fn ends_everything_when_the_host_falls_silent() {
    let way = Way::new();
    fs::write(way.folder.path().join("file"), vec![0; 5_000_000]).unwrap();
    let (handle, mut events) = way.open();
    connected(&mut events).await;
    let files = handle.channel().await.unwrap();
    let mut reader = files.read(&"/file".into(), 0).await.unwrap();
    way.jump_host.fall_silent();
    let read = async {
        let mut content = Vec::new();
        RemoteFileError::from(reader.read_to_end(&mut content).await.unwrap_err())
    };
    let root = "/".into();
    let (listed, read) = timeout(Duration::from_secs(10), async {
        tokio::join!(files.list(&root), read)
    })
    .await
    .expect("nothing waits forever");
    assert_eq!(listed.err(), Some(RemoteFileError::ConnectionLost));
    assert_eq!(read, RemoteFileError::ConnectionLost);
    let lost = ended(Stop::JumpHost(0), EndReason::ConnectionLost);
    assert_eq!(end(&mut events).await, lost);
}

/// In which nothing can be missing or in another place unnoticed.
fn content(length: usize) -> Vec<u8> {
    let numbers = (0..length as u64).step_by(8).flat_map(u64::to_be_bytes);
    numbers.take(length).collect()
}

async fn upload(files: &RemoteFiles, path: &str, content: &[u8]) {
    let mut file = files.write(&path.into(), WriteStart::New).await.unwrap();
    file.write_all(content).await.unwrap();
    file.finish().await.unwrap();
}

async fn download(files: &RemoteFiles, path: &str) -> Vec<u8> {
    let mut content = Vec::new();
    let mut file = files.read(&path.into(), 0).await.unwrap();
    file.read_to_end(&mut content).await.unwrap();
    content
}

/// Each connection on the way waits for the next, which must never become a circle.
#[tokio::test(flavor = "multi_thread")]
async fn copies_both_ways_at_once_over_a_jump_host_while_it_lists() {
    const SIZE: usize = 40_000_000;
    let way = Way::new();
    let expected = content(SIZE);
    for name in ["down-0", "down-1"] {
        fs::write(way.folder.path().join(name), &expected).unwrap();
    }
    let (handle, mut events) = way.open();
    connected(&mut events).await;
    let mut channels = Vec::new();
    for _ in 0..5 {
        channels.push(handle.channel().await.unwrap());
    }
    // Somebody reads a little and then no more.
    let mut lazy = channels[4].read(&"/down-0".into(), 0).await.unwrap();
    lazy.read_exact(&mut [0; 1000]).await.unwrap();

    let root = "/".into();
    let copies = async {
        let (one, two, (), ()) = tokio::join!(
            download(&channels[0], "/down-0"),
            download(&channels[1], "/down-1"),
            upload(&channels[2], "/up-0", &expected),
            upload(&channels[3], "/up-1", &expected),
        );
        assert!(one == expected && two == expected);
    };
    let listing = async {
        loop {
            let listed = timeout(Duration::from_secs(5), channels[4].list(&root)).await;
            listed.expect("it answers meanwhile").unwrap();
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::select! {
        copied = timeout(Duration::from_secs(90), copies) => copied.expect("it goes on"),
        () = listing => unreachable!("it never ends"),
    }
    for name in ["up-0", "up-1"] {
        assert!(fs::read(way.folder.path().join(name)).unwrap() == expected);
    }
}

/// The key pair that `just services` creates.
fn test_host() -> Hop {
    let key = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.dev/test-host");
    let key = cryterm_ssh::load_private_key(&key).expect("`just services` has run");
    Hop {
        host: "127.0.0.1".into(),
        port: 52222,
        login: Login {
            user: "dev".into(),
            key: Some(std::sync::Arc::new(key)),
            password: None,
        },
        known_host_keys: vec![],
    }
}

async fn connected_to_test_host(is_hidden: bool) -> (FilesHandle, FilesEvents) {
    let (handle, mut events) = match is_hidden {
        true => {
            let mut hidden = test_host();
            hidden.host = "hidden-host".into();
            hidden.port = 22;
            open(vec![test_host()], hidden)
        }
        false => open(vec![], test_host()),
    };
    loop {
        match next(&mut events).await {
            FilesEvent::HostKey { prompt, .. } => prompt.accept(),
            FilesEvent::Connected { home } => {
                assert_eq!(home, "/home/dev".into());
                return (handle, events);
            }
            event => panic!("{event:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the test host"]
async fn copies_to_and_from_a_real_host() {
    let expected = content(64 * 1024 * 1024);
    for is_hidden in [false, true] {
        let (handle, _events) = connected_to_test_host(is_hidden).await;
        let files = handle.channel().await.unwrap();
        let path = format!("/tmp/{:?}", std::thread::current().id());
        upload(&files, &path, &expected).await;
        assert!(download(&files, &path).await == expected);
        files.remove_file(&path[..].into()).await.unwrap();
        handle.close();
        handle.ended().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the test host"]
async fn shows_the_example_files_of_a_real_host() {
    use cryterm_ssh::EntryKind;

    for is_hidden in [false, true] {
        let (handle, _events) = connected_to_test_host(is_hidden).await;
        let files = handle.channel().await.unwrap();
        let home = files.list(&"/home/dev".into()).await.unwrap();
        let mut entries: Vec<_> = home
            .entries
            .iter()
            .map(|entry| (str::from_utf8(&entry.name).unwrap(), entry.kind))
            .filter(|(name, _)| !name.starts_with('.'))
            .collect();
        entries.sort_by_key(|(name, _)| *name);
        let expected = [
            ("backup.sh", EntryKind::File),
            ("current.conf", EntryKind::Link),
            ("many", EntryKind::Folder),
            ("nginx.conf", EntryKind::File),
            ("private", EntryKind::Folder),
            ("secret.txt", EntryKind::File),
        ];
        assert_eq!(entries, expected);
        let many = files.list(&"/home/dev/many".into()).await.unwrap();
        assert_eq!(many.entries.len(), 2000);
        let secret = files.read(&"/home/dev/secret.txt".into(), 0).await;
        assert_eq!(secret.err(), Some(RemoteFileError::NotAllowed));
        assert_eq!(
            files.names().await.user(many.entries[0].owner.unwrap()),
            Some("dev")
        );
    }
}
