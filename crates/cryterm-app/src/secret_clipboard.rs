use std::{sync::mpsc, thread, time::Duration};

use cryterm_vault::SecretText;
use gpui_kit::{App, Global, Task};
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;

use crate::background::BackgroundQueue;

/// How long a secret stays in the clipboard.
const CLEAR_AFTER: Duration = Duration::from_secs(30);

/// How long the system may take for one access. It may have to ask the program
/// that has copied last, and that one may hang.
const ACCESS_LIMIT: Duration = Duration::from_secs(2);

/// Another program may keep it to itself, or the system has none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipboardUnreachable;

/// What [`SecretClipboard`] needs of the clipboard of the system. Every call may
/// block.
pub trait SystemClipboard: Send {
    /// Asks the system and other programs to keep the text out of histories and
    /// off other devices.
    fn copy_secret(&mut self, secret: &str) -> Result<(), ClipboardUnreachable>;

    /// `None` if there is something else than text, or nothing.
    fn text(&mut self) -> Result<Option<SecretText>, ClipboardUnreachable>;

    fn clear(&mut self) -> Result<(), ClipboardUnreachable>;
}

/// What the user has to know about the last attempt.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClipboardProblem {
    NotCopied,
    NotCleared,
}

/// The only place that copies secrets. It takes them away again after 30 seconds,
/// when the Vault locks and when the app quits, unless something else has been
/// copied since.
pub struct SecretClipboard {
    clipboard: BackgroundQueue<Clipboard>,
    /// Runs since the last secret was copied.
    clearing: Option<Task<()>>,
    problem: Option<ClipboardProblem>,
}

impl Global for SecretClipboard {}

impl SecretClipboard {
    pub fn new(system: Box<dyn SystemClipboard>, cx: &App) -> Self {
        let clipboard = Clipboard {
            system,
            copied: Vec::new(),
        };
        Self {
            clipboard: BackgroundQueue::new(clipboard, cx),
            clearing: None,
            problem: None,
        }
    }

    pub fn copy(&mut self, secret: SecretText, cx: &mut App) {
        let copied = self.run(move |clipboard| clipboard.copy(&secret), cx);
        cx.spawn(async move |cx| {
            let Ok(result) = copied.await else { return };
            cx.update_global::<Self, _>(|clipboard, cx| {
                clipboard.report(result, ClipboardProblem::NotCopied);
                // A failure leaves the secret copied before no more time.
                if result.is_ok() || clipboard.clearing.is_none() {
                    clipboard.clear_later(cx);
                }
            });
        })
        .detach();
    }

    /// Clears the clipboard if it still holds a secret that was copied. If that
    /// fails, the next call tries again.
    pub fn clear(&mut self, cx: &mut App) {
        drop(self.cleared(cx));
    }

    /// Like [`Self::clear`], and tells when it is done.
    pub(crate) fn cleared(&mut self, cx: &mut App) -> oneshot::Receiver<()> {
        self.run_clearing(Clipboard::clear, cx)
    }

    /// Clears the clipboard if it holds this secret, which the user has pasted.
    pub fn clear_if(&mut self, secret: &SecretText, cx: &mut App) {
        let secret = Fingerprint::of(secret);
        let clear = move |clipboard: &mut Clipboard| clipboard.clear_if(&[secret]);
        drop(self.run_clearing(clear, cx));
    }

    pub(crate) fn problem(&self) -> Option<ClipboardProblem> {
        self.problem
    }

    pub(crate) fn dismiss_problem(&mut self) {
        self.problem = None;
    }

    fn report(&mut self, result: Result<(), ClipboardUnreachable>, problem: ClipboardProblem) {
        self.problem = result.err().map(|ClipboardUnreachable| problem);
    }

    fn clear_later(&mut self, cx: &App) {
        self.clearing = Some(cx.spawn(async move |cx| {
            cx.background_executor().timer(CLEAR_AFTER).await;
            cx.update_global::<Self, _>(|clipboard, cx| {
                clipboard.clear(cx);
                // Drops this task, so nothing may come after it.
                clipboard.clearing = None;
            });
        }));
    }

    fn run_clearing(
        &mut self,
        clear: impl FnOnce(&mut Clipboard) -> Result<(), ClipboardUnreachable> + Send + 'static,
        cx: &mut App,
    ) -> oneshot::Receiver<()> {
        let (done, is_done) = oneshot::channel();
        let cleared = self.run(clear, cx);
        cx.spawn(async move |cx| {
            if let Ok(result) = cleared.await {
                cx.update_global::<Self, _>(|clipboard, _| {
                    clipboard.report(result, ClipboardProblem::NotCleared);
                });
            }
            // Nobody has to wait for it.
            let _ = done.send(());
        })
        .detach();
        is_done
    }

    fn run<R: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Clipboard) -> R + Send + 'static,
        cx: &mut App,
    ) -> oneshot::Receiver<R> {
        let (answer, answered) = oneshot::channel();
        let job = move |clipboard: &mut Clipboard| {
            // Fails when the app quits.
            let _ = answer.send(job(clipboard));
        };
        self.clipboard.push(job, cx);
        answered
    }
}

/// The part that stays in the background.
struct Clipboard {
    system: Box<dyn SystemClipboard>,
    /// The secrets of which one may still be in there. Several only after a
    /// failure.
    copied: Vec<Fingerprint>,
}

impl Clipboard {
    fn copy(&mut self, secret: &SecretText) -> Result<(), ClipboardUnreachable> {
        let secret_copied = Fingerprint::of(secret);
        if let Err(error) = self.system.copy_secret(secret.as_str()) {
            // The secret may be there all the same.
            self.copied.push(secret_copied);
            // If this fails as well, it is tried again later.
            let _ = self.clear();
            return Err(error);
        }
        self.copied = vec![secret_copied];
        Ok(())
    }

    fn clear(&mut self) -> Result<(), ClipboardUnreachable> {
        if self.copied.is_empty() {
            return Ok(());
        }
        self.clear_if(&self.copied.clone())?;
        self.copied.clear();
        Ok(())
    }

    fn clear_if(&mut self, secrets: &[Fingerprint]) -> Result<(), ClipboardUnreachable> {
        let text = self.system.text()?;
        if text.is_some_and(|text| secrets.contains(&Fingerprint::of(&text))) {
            self.system.clear()?;
        }
        Ok(())
    }
}

/// Recognizes a text without keeping it.
#[derive(Clone, PartialEq, Eq)]
struct Fingerprint([u8; 32]);

impl Fingerprint {
    /// How lines end does not matter: a text field may change that when a text
    /// is pasted.
    fn of(text: &SecretText) -> Self {
        let mut hash = Sha256::new();
        for part in text.as_str().split('\r') {
            hash.update(part);
        }
        Self(hash.finalize().into())
    }
}

/// The real clipboard, reached only once it is needed.
#[derive(Default)]
pub(crate) struct RealClipboard(Worker<Connection>);

/// Kept, because on Linux the text is gone together with it.
type Connection = Option<arboard::Clipboard>;

impl RealClipboard {
    fn reach<R: Send + 'static>(
        &mut self,
        action: impl FnOnce(&mut arboard::Clipboard) -> Result<R, arboard::Error> + Send + 'static,
        undo: fn(&mut Connection),
    ) -> Result<R, ClipboardUnreachable> {
        let action = |connection: &mut Connection| {
            let clipboard = match connection {
                Some(clipboard) => clipboard,
                None => connection.insert(arboard::Clipboard::new()?),
            };
            action(clipboard)
        };
        match self.0.run(ACCESS_LIMIT, action, undo) {
            Some(Ok(result)) => return Ok(result),
            Some(Err(error)) => tracing::warn!("the clipboard cannot be reached: {error}"),
            None => tracing::warn!("the clipboard does not answer"),
        }
        Err(ClipboardUnreachable)
    }
}

impl SystemClipboard for RealClipboard {
    fn copy_secret(&mut self, secret: &str) -> Result<(), ClipboardUnreachable> {
        let secret = SecretText::new(secret.to_owned());
        // Nobody would clear a secret that arrives late.
        let undo = |connection: &mut Connection| {
            let _ = connection.as_mut().map(arboard::Clipboard::clear);
        };
        self.reach(
            move |clipboard| hidden(clipboard.set()).text(secret.as_str()),
            undo,
        )
    }

    fn text(&mut self) -> Result<Option<SecretText>, ClipboardUnreachable> {
        let read = |clipboard: &mut arboard::Clipboard| match clipboard.get_text() {
            Ok(text) => Ok(Some(SecretText::new(text))),
            Err(arboard::Error::ContentNotAvailable) => Ok(None),
            Err(error) => Err(error),
        };
        self.reach(read, |_| {})
    }

    fn clear(&mut self) -> Result<(), ClipboardUnreachable> {
        self.reach(arboard::Clipboard::clear, |_| {})
    }
}

type Action<S> = Box<dyn FnOnce(&mut S) + Send>;

/// A thread for calls that may hang. One that does is left behind with its state.
struct Worker<S>(Option<mpsc::Sender<Action<S>>>);

impl<S> Default for Worker<S> {
    fn default() -> Self {
        Self(None)
    }
}

impl<S: Default + 'static> Worker<S> {
    /// `None` if the action takes longer. Should it still end, `undo` follows.
    fn run<R: Send + 'static>(
        &mut self,
        limit: Duration,
        action: impl FnOnce(&mut S) -> R + Send + 'static,
        undo: fn(&mut S),
    ) -> Option<R> {
        let actions = self.0.get_or_insert_with(|| {
            let (actions, waiting) = mpsc::channel::<Action<S>>();
            thread::spawn(move || {
                let mut state = S::default();
                for action in waiting {
                    action(&mut state);
                }
            });
            actions
        });
        // Without a buffer, so that no answer gets lost in there.
        let (answer, answered) = mpsc::sync_channel(0);
        let action = Box::new(move |state: &mut S| {
            if answer.send(action(state)).is_err() {
                undo(state);
            }
        });
        // Fails if the thread has panicked, and then there is no answer either.
        let _ = actions.send(action);
        let result = answered.recv_timeout(limit).ok();
        if result.is_none() {
            self.0 = None;
        }
        result
    }
}

#[cfg(target_os = "macos")]
fn hidden(copy: arboard::Set) -> arboard::Set {
    use arboard::SetExtApple;
    copy.exclude_from_history()
}

#[cfg(target_os = "linux")]
fn hidden(copy: arboard::Set) -> arboard::Set {
    use arboard::SetExtLinux;
    copy.exclude_from_history()
}

#[cfg(windows)]
fn hidden(copy: arboard::Set) -> arboard::Set {
    use arboard::SetExtWindows;
    copy.exclude_from_history()
        .exclude_from_cloud()
        .exclude_from_monitoring()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(60);

    /// The clipboard for the tests of the window cannot hang, because GPUI's tests
    /// have only one thread.
    #[test]
    fn gives_up_on_a_call_that_hangs_and_undoes_it_when_it_ends() {
        let mut worker = Worker::<Option<mpsc::Sender<()>>>::default();
        let (release, hangs) = mpsc::channel::<()>();
        let (undone, is_undone) = mpsc::channel();
        let hanging = move |state: &mut Option<mpsc::Sender<()>>| {
            let _ = hangs.recv();
            *state = Some(undone);
        };
        let undo = |state: &mut Option<mpsc::Sender<()>>| {
            let _ = state.take().unwrap().send(());
        };
        let result = worker.run(Duration::from_millis(50), hanging, undo);
        assert!(result.is_none());

        // The next call does not have to wait for it.
        let next = worker.run(LONG, |state| state.is_none(), |_| {});
        assert_eq!(next, Some(true));
        assert!(is_undone.try_recv().is_err());
        drop(release);
        assert_eq!(is_undone.recv_timeout(LONG), Ok(()));
    }
}
