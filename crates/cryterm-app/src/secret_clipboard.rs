use std::time::Duration;

use cryterm_vault::SecretText;
use gpui_kit::{App, Global, Task};
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;

use crate::background::BackgroundQueue;

/// How long a secret stays in the clipboard.
const CLEAR_AFTER: Duration = Duration::from_secs(30);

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
    clearing: Task<()>,
    problem: Option<ClipboardProblem>,
}

impl Global for SecretClipboard {}

impl SecretClipboard {
    pub fn new(system: Box<dyn SystemClipboard>, cx: &App) -> Self {
        let clipboard = Clipboard {
            system,
            copied: None,
        };
        Self {
            clipboard: BackgroundQueue::new(clipboard, cx),
            clearing: Task::ready(()),
            problem: None,
        }
    }

    pub fn copy(&mut self, secret: SecretText, cx: &mut App) {
        let copy = move |clipboard: &mut Clipboard| clipboard.copy(&secret);
        self.run(copy, ClipboardProblem::NotCopied, cx);
        self.clearing = cx.spawn(async move |cx| {
            cx.background_executor().timer(CLEAR_AFTER).await;
            cx.update_global::<Self, _>(|clipboard, cx| clipboard.clear(cx));
        });
    }

    /// Clears the clipboard if it still holds the secret copied last. If that
    /// fails, the next call tries again.
    pub fn clear(&mut self, cx: &mut App) {
        self.run(Clipboard::clear, ClipboardProblem::NotCleared, cx);
    }

    /// Clears the clipboard if it holds this secret, which the user has pasted.
    pub fn clear_if(&mut self, secret: &SecretText, cx: &mut App) {
        let secret = Fingerprint::of(secret);
        let clear = move |clipboard: &mut Clipboard| clipboard.clear_if(&secret);
        self.run(clear, ClipboardProblem::NotCleared, cx);
    }

    pub(crate) fn problem(&self) -> Option<ClipboardProblem> {
        self.problem
    }

    pub(crate) fn dismiss_problem(&mut self) {
        self.problem = None;
    }

    fn run(
        &mut self,
        job: impl FnOnce(&mut Clipboard) -> Result<(), ClipboardUnreachable> + Send + 'static,
        problem: ClipboardProblem,
        cx: &mut App,
    ) {
        let (answer, answered) = oneshot::channel();
        let job = move |clipboard: &mut Clipboard| {
            // Fails when the app quits.
            let _ = answer.send(job(clipboard));
        };
        self.clipboard.push(job, cx);
        cx.spawn(async move |cx| {
            if let Ok(result) = answered.await {
                cx.update_global::<Self, _>(|clipboard, _| {
                    clipboard.problem = result.err().map(|ClipboardUnreachable| problem);
                });
            }
        })
        .detach();
    }
}

/// The part that stays in the background.
struct Clipboard {
    system: Box<dyn SystemClipboard>,
    /// The secret that may still be in there.
    copied: Option<Fingerprint>,
}

impl Clipboard {
    fn copy(&mut self, secret: &SecretText) -> Result<(), ClipboardUnreachable> {
        self.system.copy_secret(secret.as_str())?;
        self.copied = Some(Fingerprint::of(secret));
        Ok(())
    }

    fn clear(&mut self) -> Result<(), ClipboardUnreachable> {
        if let Some(copied) = &self.copied {
            let copied = copied.clone();
            self.clear_if(&copied)?;
            self.copied = None;
        }
        Ok(())
    }

    fn clear_if(&mut self, secret: &Fingerprint) -> Result<(), ClipboardUnreachable> {
        let text = self.system.text()?;
        if text.is_some_and(|text| Fingerprint::of(&text) == *secret) {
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
pub(crate) struct RealClipboard {
    /// Kept, because on Linux the text is gone together with it.
    open: Option<arboard::Clipboard>,
}

impl RealClipboard {
    fn reach<R>(
        &mut self,
        action: impl FnOnce(&mut arboard::Clipboard) -> Result<R, arboard::Error>,
    ) -> Result<R, ClipboardUnreachable> {
        let open = match &mut self.open {
            Some(open) => Ok(open),
            None => arboard::Clipboard::new().map(|clipboard| self.open.insert(clipboard)),
        };
        open.and_then(action).map_err(|error| {
            tracing::warn!("the clipboard cannot be reached: {error}");
            ClipboardUnreachable
        })
    }
}

impl SystemClipboard for RealClipboard {
    fn copy_secret(&mut self, secret: &str) -> Result<(), ClipboardUnreachable> {
        self.reach(|clipboard| hidden(clipboard.set()).text(secret))
    }

    fn text(&mut self) -> Result<Option<SecretText>, ClipboardUnreachable> {
        self.reach(|clipboard| match clipboard.get_text() {
            Ok(text) => Ok(Some(SecretText::new(text))),
            Err(arboard::Error::ContentNotAvailable) => Ok(None),
            Err(error) => Err(error),
        })
    }

    fn clear(&mut self) -> Result<(), ClipboardUnreachable> {
        self.reach(arboard::Clipboard::clear)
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
