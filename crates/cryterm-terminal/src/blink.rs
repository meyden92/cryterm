use std::time::Duration;

use gpui_kit::{Context, Task};

const INTERVAL: Duration = Duration::from_millis(500);

/// Shows and hides a cursor in turn, as long as it is drawn.
///
/// It is an entity of its own, because everything that observes the view would
/// take each turn for a change of the terminal.
#[derive(Default)]
pub(crate) struct Blink {
    is_hidden: bool,
    next_turn: Option<Task<()>>,
}

impl Blink {
    /// Shows the cursor for a whole turn.
    pub(crate) fn restart(&mut self) {
        *self = Self::default();
    }

    /// Whether to draw a cursor now that blinks. Only drawing it starts the next
    /// turn, so a view that is not drawn has no timer.
    pub(crate) fn draw(&mut self, cx: &mut Context<Self>) -> bool {
        if self.next_turn.is_none() {
            self.next_turn = Some(cx.spawn(async move |blink, cx| {
                cx.background_executor().timer(INTERVAL).await;
                // The view may be gone by now.
                blink
                    .update(cx, |blink, cx| {
                        blink.is_hidden = !blink.is_hidden;
                        blink.next_turn = None;
                        cx.notify();
                    })
                    .ok();
            }));
        }
        !self.is_hidden
    }
}
