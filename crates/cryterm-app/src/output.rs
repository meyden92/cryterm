//! Shows what programs write, without holding up the user interface.

use std::{
    rc::Rc,
    time::{Duration, Instant},
};

use cryterm_terminal::TerminalView;
use gpui_kit::{App, AsyncApp, Global, WeakEntity};
use tokio::{sync::Mutex, time::sleep};

use crate::runtime::RUNTIME;

/// Output is shown in pieces this small, between which the time is checked. A
/// few bytes can ask the terminal to do a lot of work.
const FEED_SIZE: usize = 256;

/// How many pieces one step shows at most, so that the terminals take turns often.
/// Tests also see the screen only between two steps, and would miss what scrolls
/// away within one.
const FEED_STEP: usize = 4;

/// How long all terminals together show output at a stretch before the rest of the
/// user interface gets its turn, and for how long.
const FEED_BUDGET: Duration = Duration::from_millis(4);
const FEED_PAUSE: Duration = Duration::from_millis(4);

/// How long the terminals have shown output since the last pause. Whoever feeds a
/// terminal holds the lock, also during the pause, and they take turns.
#[derive(Clone, Default)]
pub(crate) struct FeedTime(Rc<Mutex<Duration>>);

impl Global for FeedTime {}

impl FeedTime {
    pub fn shared(cx: &mut App) -> Self {
        cx.default_global::<Self>().clone()
    }

    /// Shows the output in the terminal. Fails when that is gone.
    pub async fn show(
        &self,
        output: &[u8],
        terminal: &WeakEntity<TerminalView>,
        cx: &mut AsyncApp,
    ) -> gpui_kit::Result<()> {
        let mut pieces = output.chunks(FEED_SIZE).peekable();
        while pieces.peek().is_some() {
            let mut busy = self.0.lock().await;
            if *busy >= FEED_BUDGET {
                // In real time like the output. In the time of GPUI, a test that skips
                // minutes would stop every 4 ms for as long as a program writes.
                let pause = RUNTIME.spawn(async { sleep(FEED_PAUSE).await });
                pause.await.expect("a pause cannot fail");
                *busy = Duration::ZERO;
            }
            let started = Instant::now();
            // Several pieces, because every update has a cost of its own.
            terminal.update(cx, |terminal, cx| {
                for piece in pieces.by_ref().take(FEED_STEP) {
                    terminal.feed(piece, cx);
                    if *busy + started.elapsed() >= FEED_BUDGET {
                        break;
                    }
                }
            })?;
            *busy += started.elapsed();
        }
        Ok(())
    }
}
