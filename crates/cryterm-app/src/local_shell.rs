//! A shell on this computer in a pseudoterminal. It has the shape of
//! [`cryterm_ssh::open`], so that a terminal can treat both the same.

#[cfg(unix)]
use std::process::{Command, Stdio};
use std::{
    ffi::OsString,
    future::pending,
    io::{Read, Write},
    pin::pin,
    sync::{Mutex, mpsc as blocking},
    time::Duration,
};

use cryterm_terminal::TerminalSize;
#[cfg(unix)]
use portable_pty::SlavePty;
use portable_pty::{
    ChildKiller, CommandBuilder, ExitStatus, MasterPty, PtySize, native_pty_system,
};
use tokio::{
    runtime, select,
    sync::{mpsc, oneshot, watch},
    task::spawn_blocking,
    time::{sleep, timeout},
};

/// Events that wait for the owner.
const EVENT_BUFFER: usize = 1;

/// How many bytes of output to collect for the next event.
const OUTPUT_BUFFER: usize = 32 * 1024;

/// How many bytes to read at once, and how many such pieces wait. When they do, nobody
/// reads any more, which stops the program that writes.
const READ_SIZE: usize = 4096;
const READ_BUFFER: usize = 8;

/// Inputs that wait for the program. A paste is a single one.
const INPUT_BUFFER: usize = 4096;

/// Replies that wait for the program.
const REPLY_BUFFER: usize = 1024;

/// How long the shell has to end by itself.
const GOODBYE_TIMEOUT: Duration = Duration::from_secs(1);

/// After the end of the shell, a program that it leaves behind in the background may
/// keep the terminal open and go on writing. What the shell has written comes within
/// this time and is not longer than this.
const LAST_OUTPUT_TIMEOUT: Duration = Duration::from_millis(200);
const LAST_OUTPUT: usize = 1024 * 1024;

pub(crate) struct ShellOptions {
    /// With its arguments. Without any, the shell that the user has chosen in the
    /// system.
    pub program: Option<Vec<OsString>>,
    pub size: TerminalSize,
    /// The byte that Backspace sends. Windows does not need to know.
    pub erase: u8,
}

pub(crate) enum ShellEvent {
    /// The shell runs.
    Started,
    Output(Vec<u8>),
    /// Always the last event.
    Ended(ShellEnd),
}

#[derive(Clone, Debug)]
pub(crate) enum ShellEnd {
    ClosedByUser,
    Exited(ExitStatus),
    /// With the reason for the user, which may contain paths.
    NotStarted(String),
}

/// Controls a shell. Dropping it closes the shell.
pub(crate) struct ShellHandle {
    input: mpsc::Sender<Vec<u8>>,
    replies: mpsc::Sender<Vec<u8>>,
    wishes: watch::Sender<Wishes>,
}

/// What the owner wants, of which only the latest state counts.
#[derive(Clone, Copy)]
struct Wishes {
    size: TerminalSize,
    closed: bool,
}

impl ShellHandle {
    /// Sends input to the shell. It is discarded when the shell has ended, or when
    /// it has not taken in thousands of earlier ones.
    pub fn send(&self, bytes: Vec<u8>) {
        if let Err(mpsc::error::TrySendError::Full(_)) = self.input.try_send(bytes) {
            tracing::warn!("discarded input, because the local shell does not read it");
        }
    }

    /// Sends what the terminal answers to a program. Input goes first, and replies
    /// are discarded when more than a thousand are waiting.
    pub fn reply(&self, bytes: Vec<u8>) {
        let _ = self.replies.try_send(bytes);
    }

    pub fn resize(&self, size: TerminalSize) {
        self.wishes.send_modify(|wishes| wishes.size = size);
    }

    /// Asks the shell to end, and forces it after a second.
    pub fn close(&self) {
        self.wishes.send_modify(|wishes| wishes.closed = true);
    }

    pub fn is_ended(&self) -> bool {
        self.input.is_closed()
    }

    /// Resolves once the shell is gone.
    pub fn ended(&self) -> impl Future<Output = ()> + use<> {
        let input = self.input.clone();
        async move { input.closed().await }
    }
}

pub(crate) struct ShellEvents(mpsc::Receiver<ShellEvent>);

impl ShellEvents {
    /// The next event, or `None` after the last one.
    pub async fn next(&mut self) -> Option<ShellEvent> {
        self.0.recv().await
    }
}

/// Starts a shell, which `runtime` looks after, and returns at once.
pub(crate) fn open(options: ShellOptions, runtime: &runtime::Handle) -> (ShellHandle, ShellEvents) {
    let (input, input_receiver) = mpsc::channel(INPUT_BUFFER);
    let (replies, reply_receiver) = mpsc::channel(REPLY_BUFFER);
    let (wishes, wishes_receiver) = watch::channel(Wishes {
        size: options.size,
        closed: false,
    });
    let (events, event_receiver) = mpsc::channel(EVENT_BUFFER);
    runtime.spawn(async move {
        let end = run(
            options,
            input_receiver,
            reply_receiver,
            wishes_receiver,
            &events,
        )
        .await;
        tracing::info!("local shell ended");
        // Fails when the owner is gone.
        let _ = events.send(ShellEvent::Ended(end)).await;
    });
    let handle = ShellHandle {
        input,
        replies,
        wishes,
    };
    (handle, ShellEvents(event_receiver))
}

async fn run(
    options: ShellOptions,
    // Lives as long as this function, which `ShellHandle::ended` relies on.
    mut input: mpsc::Receiver<Vec<u8>>,
    mut replies: mpsc::Receiver<Vec<u8>>,
    wishes: watch::Receiver<Wishes>,
    events: &mpsc::Sender<ShellEvent>,
) -> ShellEnd {
    let known = options.size;
    let started = spawn_blocking(move || Shell::start(options)).await;
    let mut shell = match started.expect("starting a shell does not panic") {
        Ok(shell) => shell,
        Err(error) => return ShellEnd::NotStarted(format!("{error:#}")),
    };

    // Fails when the owner is gone, which also closes the shell.
    let _ = events.send(ShellEvent::Started).await;

    let mut closing = wishes.clone();
    let closed = pin!(async move {
        // An error means that the handle was dropped.
        let _ = closing.wait_for(|wishes| wishes.closed).await;
    });
    let end = select! {
        biased;
        () = closed => None,
        status = forward_output(&mut shell.output, &mut shell.exited, events) => Some(status),
        () = forward_input(&shell.input, &mut input, &mut replies) => unreachable!("runs until it is dropped"),
        () = forward_size(&shell.terminal, known, wishes) => unreachable!("runs until it is dropped"),
    };
    match end {
        Some(status) => {
            // On Windows this waits for the system.
            spawn_blocking(move || drop(shell.terminal));
            ShellEnd::Exited(status)
        }
        None => {
            shell.end().await;
            ShellEnd::ClosedByUser
        }
    }
}

/// A shell that runs. Reading, writing and waiting for its end block, so each has a
/// thread of its own.
struct Shell {
    terminal: Terminal,
    input: mpsc::Sender<Vec<u8>>,
    output: mpsc::Receiver<Vec<u8>>,
    exited: oneshot::Receiver<ExitStatus>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    id: Option<u32>,
}

type Terminal = Mutex<Box<dyn MasterPty + Send>>;

impl Shell {
    fn start(options: ShellOptions) -> anyhow::Result<Self> {
        let pty = native_pty_system().openpty(pty_size(options.size))?;
        #[cfg(unix)]
        set_erase(&*pty.slave, options.erase);
        let mut child = pty.slave.spawn_command(command(options.program))?;
        // Otherwise the terminal would never count as closed.
        drop(pty.slave);
        let mut reader = pty.master.try_clone_reader()?;
        let mut writer = pty.master.take_writer()?;
        let killer = child.clone_killer();
        let id = child.process_id();

        let (output, output_receiver) = mpsc::channel(READ_BUFFER);
        spawn_blocking(move || {
            let mut buffer = [0; READ_SIZE];
            while let Ok(length @ 1..) = reader.read(&mut buffer) {
                if output.blocking_send(buffer[..length].to_vec()).is_err() {
                    break;
                }
            }
        });

        let (alive, gone) = blocking::channel::<()>();
        let (exit, exited) = oneshot::channel();
        spawn_blocking(move || {
            let status = child.wait();
            drop(alive);
            let _ = exit.send(status.unwrap_or_else(|_| ExitStatus::with_exit_code(1)));
        });

        let (input, mut waiting) = mpsc::channel::<Vec<u8>>(1);
        spawn_blocking(move || {
            while let Some(bytes) = waiting.blocking_recv() {
                if writer.write_all(&bytes).is_err() {
                    break;
                }
            }
            // Dropping the writer presses Enter, which must not run what the user has
            // typed so far. An error means that the shell is gone.
            let _ = gone.recv();
        });

        Ok(Self {
            terminal: Mutex::new(pty.master),
            input,
            output: output_receiver,
            exited,
            killer,
            id,
        })
    }

    /// Ends the shell and returns when it is gone. Its output is read on, because it
    /// may wait for that.
    async fn end(self) {
        let mut output = self.output;
        let discard = async {
            while output.recv().await.is_some() {}
            pending().await
        };
        select! {
            () = end_process(self.killer, self.id, self.terminal, self.exited) => {}
            () = discard => {}
        }
    }
}

/// Kills a group of processes unless it ends within a second.
#[cfg(unix)]
const KILL_LATER: &str = r#"
for _ in 1 2 3 4 5 6 7 8 9 10; do
    kill -0 "$@" || exit 0
    sleep 0.1
done
kill -KILL "$@"
"#;

/// Hangs up, like closing the window of any terminal does.
#[cfg(unix)]
async fn end_process(
    mut killer: Box<dyn ChildKiller + Send + Sync>,
    id: Option<u32>,
    terminal: Terminal,
    mut exited: oneshot::Receiver<ExitStatus>,
) {
    let foreground = || {
        let terminal = terminal.lock().expect("nothing panics with it");
        terminal.process_group_leader().map(i64::from)
    };
    let id = id.map(i64::from);
    let program = foreground().filter(|group| Some(*group) != id);
    let _ = killer.kill();
    let is_gone = timeout(GOODBYE_TIMEOUT, &mut exited).await.is_ok();
    // The shell and what runs in it, each with all processes of its group. The program
    // can outlive the shell and gets the same time to end.
    let (script, groups) = match is_gone {
        true => (KILL_LATER, [None, program]),
        false => (r#"kill -KILL "$@""#, [id, foreground()]),
    };
    let groups: Vec<_> = groups
        .into_iter()
        .flatten()
        .map(|group| format!("-{group}"))
        .collect();
    if groups.is_empty() {
        return;
    }
    let mut kill = Command::new("/bin/sh");
    kill.args(["-c", script, "sh"]).args(groups);
    let kill = spawn_blocking(move || kill.stderr(Stdio::null()).status());
    let end = async {
        let _ = kill.await;
        if !is_gone {
            let _ = exited.await;
        }
    };
    if timeout(2 * GOODBYE_TIMEOUT, end).await.is_err() {
        tracing::error!("a local shell does not end");
    }
}

/// The system tells the programs that their window closes.
#[cfg(windows)]
async fn end_process(
    mut killer: Box<dyn ChildKiller + Send + Sync>,
    _id: Option<u32>,
    terminal: Terminal,
    mut exited: oneshot::Receiver<ExitStatus>,
) {
    // Waits until the last output is read.
    spawn_blocking(move || drop(terminal));
    if timeout(GOODBYE_TIMEOUT, &mut exited).await.is_err() {
        let _ = killer.kill();
        let _ = timeout(GOODBYE_TIMEOUT, exited).await;
    }
}

/// Passes on output until the shell has ended and everything it has written is on its
/// way.
async fn forward_output(
    output: &mut mpsc::Receiver<Vec<u8>>,
    exited: &mut oneshot::Receiver<ExitStatus>,
    events: &mpsc::Sender<ShellEvent>,
) -> ExitStatus {
    let mut status = None;
    let mut is_open = true;
    let mut left = LAST_OUTPUT;
    loop {
        select! {
            bytes = output.recv(), if is_open => match bytes {
                Some(mut bytes) => {
                    while bytes.len() + READ_SIZE <= OUTPUT_BUFFER
                        && let Ok(more) = output.try_recv()
                    {
                        bytes.extend(more);
                    }
                    if status.is_some() {
                        left = left.saturating_sub(bytes.len());
                        is_open = left > 0;
                    }
                    // Fails when the owner is gone, which also closes the shell.
                    let _ = events.send(ShellEvent::Output(bytes)).await;
                }
                None => is_open = false,
            },
            result = &mut *exited, if status.is_none() => {
                status = Some(result.expect("somebody waits for the shell"));
            }
            () = sleep(LAST_OUTPUT_TIMEOUT), if is_open && status.is_some() => is_open = false,
        }
        if let Some(status) = status.take_if(|_| !is_open) {
            return status;
        }
    }
}

/// Passes on input until it is dropped.
async fn forward_input(
    shell: &mpsc::Sender<Vec<u8>>,
    input: &mut mpsc::Receiver<Vec<u8>>,
    replies: &mut mpsc::Receiver<Vec<u8>>,
) {
    loop {
        let bytes = select! {
            biased;
            Some(bytes) = input.recv() => bytes,
            Some(bytes) = replies.recv() => bytes,
            else => break,
        };
        if shell.send(bytes).await.is_err() {
            break;
        }
    }
    pending().await
}

/// Passes on size changes until it is dropped.
async fn forward_size(
    terminal: &Terminal,
    mut known: TerminalSize,
    mut wishes: watch::Receiver<Wishes>,
) {
    loop {
        let size = wishes.borrow_and_update().size;
        if size != known {
            known = size;
            let terminal = terminal.lock().expect("nothing panics with it");
            if let Err(error) = terminal.resize(pty_size(size)) {
                tracing::warn!(%error, "the local shell does not know its new size");
            }
        }
        if wishes.changed().await.is_err() {
            break;
        }
    }
    pending().await
}

fn pty_size(size: TerminalSize) -> PtySize {
    PtySize {
        rows: size.rows,
        cols: size.columns,
        pixel_width: size.pixel_width,
        pixel_height: size.pixel_height,
    }
}

/// Runs in the home folder of the user with the environment of the app.
fn command(program: Option<Vec<OsString>>) -> CommandBuilder {
    let mut command = match program {
        Some(program) => CommandBuilder::from_argv(program),
        None if cfg!(windows) => CommandBuilder::new("powershell.exe"),
        None => CommandBuilder::new_default_prog(),
    };
    command.env("TERM", "xterm-256color");
    command.env("TERM_PROGRAM", "CryTerm");
    // The Finder starts apps without a language.
    let languages = ["LC_ALL", "LC_CTYPE", "LANG"];
    if cfg!(target_os = "macos") && languages.iter().all(|name| command.get_env(name).is_none()) {
        command.env("LC_CTYPE", "UTF-8");
    }
    command
}

/// Tells the terminal which byte erases a character, and that a character can have
/// several bytes.
#[cfg(unix)]
fn set_erase(terminal: &dyn SlavePty, erase: u8) {
    let mut stty = CommandBuilder::new("stty");
    stty.args(["erase", &format!("^{}", char::from(erase ^ 0x40)), "iutf8"]);
    // Only the shell itself may be controlled by the terminal.
    stty.set_controlling_tty(false);
    let status = terminal.spawn_command(stty).map(|mut stty| stty.wait());
    if !matches!(status, Ok(Ok(status)) if status.success()) {
        tracing::warn!("the local shell does not know what Backspace sends");
    }
}
