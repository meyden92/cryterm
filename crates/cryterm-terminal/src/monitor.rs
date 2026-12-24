use std::time::Duration;

use alacritty_terminal::vte::ansi::Rgb;
use gpui_kit::{Context, Entity, SharedString, Subscription, Task};

use crate::{
    TerminalView,
    terminal::{Cursor, ScreenCell, Terminal, TerminalSize},
};

/// How long changes are collected before the picture is renewed.
const RENEW_INTERVAL: Duration = Duration::from_millis(200);

/// A small live picture of a [`TerminalView`], drawn by
/// [`MonitorElement`](crate::MonitorElement).
///
/// It keeps a copy of the screen, because a window is drawn again whenever an
/// entity changes that it has read, and the terminal changes with all output.
pub struct Monitor {
    picture: Picture,
    pending_renewal: Option<Task<()>>,
    _subscription: Subscription,
}

impl Monitor {
    pub fn new(view: &Entity<TerminalView>, cx: &mut Context<Self>) -> Self {
        Self {
            picture: Picture::of(view.read(cx).terminal()),
            pending_renewal: None,
            _subscription: cx.observe(view, Self::view_changed),
        }
    }

    fn view_changed(&mut self, view: Entity<TerminalView>, cx: &mut Context<Self>) {
        if self.pending_renewal.is_some() {
            return;
        }
        let view = view.downgrade();
        self.pending_renewal = Some(cx.spawn(async move |monitor, cx| {
            cx.background_executor().timer(RENEW_INTERVAL).await;
            // Either may be gone by now.
            monitor
                .update(cx, |monitor, cx| {
                    monitor.pending_renewal = None;
                    if let Some(view) = view.upgrade() {
                        monitor.picture = Picture::of(view.read(cx).terminal());
                        cx.notify();
                    }
                })
                .ok();
        }));
    }

    pub(crate) fn picture(&self) -> &Picture {
        &self.picture
    }
}

/// What the screen of a terminal shows at one moment.
pub(crate) struct Picture {
    pub(crate) size: TerminalSize,
    pub(crate) cells: Vec<ScreenCell>,
    pub(crate) cursor: Option<Cursor>,
    pub(crate) background: Rgb,
    pub(crate) font: SharedString,
}

impl Picture {
    fn of(terminal: &Terminal) -> Self {
        Self {
            size: terminal.size(),
            cells: terminal.cells().collect(),
            cursor: terminal.cursor(),
            background: terminal.background(),
            font: terminal.settings().font.clone(),
        }
    }
}
