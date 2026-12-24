//! Hosts with files for tests: an SSH server in the test itself that shows a folder of
//! this device over SFTP. It can break in any way, and be hostile.
//!
//! It keeps the rights and the owners itself and insists on them as Linux does, so that
//! they are the same on every system and for every user that runs the tests.

mod disk;
mod sftp;
mod ssh;
mod stream;

use std::{
    net,
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use cryterm_ssh::{EntryKind, HostKey, RemoteFiles, generate_private_key};
use russh::server;
use tokio::{
    net::TcpListener,
    runtime::{self, Runtime},
    sync::watch,
};

use disk::Disk;
use sftp::Sftp;
use ssh::Connection;
use stream::{Fragile, ReadsOn};

/// Who logs in, and the numbers of this user and their group.
pub const USER: &str = "alice";
pub const USER_ID: u32 = 1000;
pub const GROUP_ID: u32 = 1000;

/// An SSH server on this device that serves a folder over SFTP, as its topmost one. User
/// `alice`. Stops when it is dropped.
pub struct FileHost {
    port: u16,
    key: HostKey,
    shared: Arc<Shared>,
    /// Apart from the test, which may have no runtime. Only `None` while it is dropped.
    runtime: Option<Runtime>,
}

/// What all connections know.
struct Shared {
    password: &'static str,
    behavior: Mutex<Behavior>,
    disk: Mutex<Disk>,
    /// How often all connections were broken.
    hang_ups: watch::Sender<u64>,
}

#[derive(Default)]
struct Behavior {
    is_silent: bool,
    delay: Duration,
    without_sftp: bool,
    without_replace: bool,
    /// A second secret after the password.
    code: Option<&'static str>,
    logins: usize,
    /// Where to break, counted as `transferred` is.
    hang_up_at: Option<u64>,
    /// How many bytes of files have been read and written.
    transferred: u64,
    /// The names of the Hosts this one leads to, and their ports on this device.
    leads_to: Vec<(&'static str, u16)>,
}

impl Shared {
    fn behavior(&self) -> MutexGuard<'_, Behavior> {
        self.behavior.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn disk(&self) -> MutexGuard<'_, Disk> {
        self.disk.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn hang_up(&self) {
        self.hang_ups.send_modify(|count| *count += 1);
    }

    /// Counts bytes of a file. False if the connection breaks before them.
    fn transfer(&self, bytes: usize) -> bool {
        let mut behavior = self.behavior();
        let transferred = behavior.transferred + bytes as u64;
        if behavior.hang_up_at.is_some_and(|limit| transferred > limit) {
            behavior.hang_up_at = None;
            drop(behavior);
            self.hang_up();
            return false;
        }
        behavior.transferred = transferred;
        true
    }
}

impl FileHost {
    pub fn start(folder: &Path, password: &'static str) -> Self {
        let runtime = runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("a runtime starts");
        let listener = net::TcpListener::bind("127.0.0.1:0").expect("a port is free");
        let port = listener.local_addr().expect("it has an address").port();
        listener
            .set_nonblocking(true)
            .expect("it can be waited for");

        let private = generate_private_key();
        let public = private.public_key().to_openssh();
        let public = public.expect("a key can be written");
        let config = Arc::new(server::Config {
            keys: vec![private],
            auth_rejection_time: Duration::ZERO,
            ..server::Config::default()
        });
        let shared = Arc::new(Shared {
            password,
            behavior: Mutex::default(),
            disk: Mutex::new(Disk::new(folder)),
            hang_ups: watch::Sender::new(0),
        });
        let serving = Arc::clone(&shared);
        runtime.spawn(async move {
            let listener = TcpListener::from_std(listener).expect("the runtime takes it");
            while let Ok((stream, _)) = listener.accept().await {
                let _ = stream.set_nodelay(true);
                let stream = Fragile::new(ReadsOn::new(stream), &serving);
                let connection = Connection::new(Arc::clone(&serving));
                let config = Arc::clone(&config);
                tokio::spawn(async move {
                    if let Ok(session) = server::run_stream(config, stream, connection).await {
                        // Fails when the connection breaks.
                        let _ = session.await;
                    }
                });
            }
        });
        Self {
            port,
            key: HostKey::from_openssh(&public).expect("a key can be read"),
            shared,
            runtime: Some(runtime),
        }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn key(&self) -> &HostKey {
        &self.key
    }

    /// A channel without SSH.
    pub async fn files(&self) -> RemoteFiles {
        let (near, far) = tokio::io::duplex(64 * 1024);
        let stream = Fragile::new(far, &self.shared);
        russh_sftp::server::run(stream, Sftp::new(Arc::clone(&self.shared))).await;
        RemoteFiles::over(near).await.expect("it speaks SFTP")
    }

    /// Wants this as well after the password.
    pub fn ask_for_code(&self, code: &'static str) {
        self.shared.behavior().code = Some(code);
    }

    /// How many logins it has accepted.
    pub fn logins(&self) -> usize {
        self.shared.behavior().logins
    }

    /// Lets it be a Jump Host to a port of this device.
    pub fn lead_to(&self, name: &'static str, port: u16) {
        self.shared.behavior().leads_to.push((name, port));
    }

    /// Breaks every connection. New ones work.
    pub fn hang_up(&self) {
        self.shared.hang_up();
    }

    /// The same once this many more bytes of files have been read and written.
    pub fn hang_up_after(&self, bytes: u64) {
        let mut behavior = self.shared.behavior();
        behavior.hang_up_at = Some(behavior.transferred + bytes);
    }

    /// How many bytes of files have been read and written, over all connections.
    pub fn transferred(&self) -> u64 {
        self.shared.behavior().transferred
    }

    /// Stays connected, but answers nothing any more.
    pub fn fall_silent(&self) {
        self.shared.behavior().is_silent = true;
    }

    pub fn delay(&self, each_answer: Duration) {
        self.shared.behavior().delay = each_answer;
    }

    /// Answers with "permission denied" for this path and below it.
    pub fn refuse(&self, path: &str) {
        self.shared.disk().refused.push(path.to_owned());
    }

    /// Lists an entry that may not be there, and that no disk may be able to hold, such as
    /// `../evil`. It comes first. A link leads to `../outside`.
    pub fn invent(&self, folder: &str, name: &[u8], kind: EntryKind) {
        let mut disk = self.shared.disk();
        disk.invented.push((folder.to_owned(), name.to_vec(), kind));
    }

    /// Without this, everything belongs to the user.
    pub fn set_owner(&self, path: &str, owner: u32, group: u32) {
        self.shared.disk().set_owner(path, owner, group);
    }

    pub fn owner(&self, path: &str) -> (u32, u32) {
        self.shared.disk().owner_of(path)
    }

    pub fn set_mode(&self, path: &str, mode: u32) {
        self.shared.disk().set_mode(path, mode);
    }

    pub fn mode(&self, path: &str) -> u32 {
        self.shared.disk().mode_of(path)
    }

    /// Lets the user do everything that `root` can.
    pub fn allow_chown(&self) {
        self.shared.disk().is_root = true;
    }

    /// Like most disks of a Mac, finds `readme` as `README`.
    pub fn ignore_case(&self) {
        self.shared.disk().ignores_case = true;
    }

    /// Does not tell when a file was changed.
    pub fn without_times(&self) {
        self.shared.disk().has_no_times = true;
    }

    /// Accepts the login, but has no SFTP.
    pub fn without_sftp(&self) {
        self.shared.behavior().without_sftp = true;
    }

    /// Cannot put one file in the place of another in one step. For new channels.
    pub fn without_replace(&self) {
        self.shared.behavior().without_replace = true;
    }
}

impl Drop for FileHost {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            // The test may run on a runtime of its own, which must not wait for this one.
            runtime.shutdown_background();
        }
    }
}
