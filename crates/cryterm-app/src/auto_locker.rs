use std::{
    mem,
    time::{Duration, Instant, SystemTime},
};

use cryterm_vault::AutoLock;
use gpui_kit::{
    App, Context, DispatchPhase, Entity, EventEmitter, IntoElement, MouseDownEvent, MouseEvent,
    MouseMoveEvent, Pixels, Point, ScrollEvent, Styled, Subscription, Task, Window, canvas,
};

use crate::{VaultPhase, VaultState};

/// Locks the Vault when the user has not touched CryTerm for the time chosen in
/// the settings, and when the computer sleeps. Without such a time it does
/// neither. A Backup that is being restored while the Vault is not open gets the
/// time that a new Vault has.
pub struct AutoLocker {
    vault: Entity<VaultState>,
    /// While there is something to lock and such a time.
    countdown: Option<Countdown>,
    /// The computer went to sleep while the Vault was being opened, which nobody
    /// can stop. It has to lock right after that.
    slept_while_busy: bool,
    /// Until the computer wakes up.
    is_asleep: bool,
    /// Where the mouse was last seen.
    pointer: Option<Point<Pixels>>,
    _subscriptions: [Subscription; 4],
}

/// The computer goes to sleep or, with [`AutoLocker::is_asleep`] being over, wakes up.
pub(crate) struct Slept;

impl EventEmitter<Slept> for AutoLocker {}

struct Countdown {
    limit: Duration,
    last_input: Instant,
    /// The same moment. Unlike [`Instant`], the time of the system also goes on
    /// while the computer sleeps, but it can be changed.
    last_input_system: SystemTime,
    _timer: Task<()>,
}

impl Countdown {
    /// How long there may still be no input. A changed time of the system can
    /// only make it shorter.
    fn remaining(&self, now: Instant, system_now: SystemTime) -> Duration {
        let by_system = system_now.duration_since(self.last_input_system);
        let passed = now.duration_since(self.last_input);
        self.limit
            .saturating_sub(passed.max(by_system.unwrap_or_default()))
    }
}

impl AutoLocker {
    pub fn new(vault: Entity<VaultState>, cx: &mut Context<Self>) -> Self {
        let locker = cx.weak_entity();
        let (sleeping, waking) = (locker.clone(), locker.clone());
        Self {
            _subscriptions: [
                cx.observe(&vault, |locker, _, cx| locker.follow_vault(cx)),
                // Both fail when the window is gone.
                cx.on_system_sleep(move |cx| {
                    let _ = sleeping.update(cx, |locker, cx| locker.handle_sleep(cx));
                }),
                cx.on_system_wake(move |cx| {
                    let _ = waking.update(cx, |locker, cx| locker.handle_wake(cx));
                }),
                // Unlike a listener for keys, it also gets those of shortcuts.
                cx.intercept_keystrokes(move |_, _, cx| {
                    // Fails when the window is gone.
                    let _ = locker.update(cx, |locker, cx| {
                        locker.handle_input(SystemTime::now(), cx);
                    });
                }),
            ],
            vault,
            countdown: None,
            slept_while_busy: false,
            is_asleep: false,
            pointer: None,
        }
    }

    fn follow_vault(&mut self, cx: &mut Context<Self>) {
        self.follow_settings(cx);
        if !matches!(self.vault.read(cx).phase(), VaultPhase::Busy)
            && mem::take(&mut self.slept_while_busy)
        {
            self.lock_for_sleep(cx);
        }
    }

    fn follow_settings(&mut self, cx: &mut Context<Self>) {
        let vault = self.vault.read(cx);
        let minutes = match vault.contents().map(|contents| contents.settings.auto_lock) {
            Some(AutoLock::AfterMinutes(minutes)) => Some(minutes),
            Some(AutoLock::WhenQuitting | AutoLock::Never) => None,
            None => vault.is_restoring().then_some(AutoLock::DEFAULT_MINUTES),
        };
        let limit = minutes.map(|minutes| Duration::from_secs(60 * u64::from(minutes)));
        if limit != self.countdown.as_ref().map(|countdown| countdown.limit) {
            // The user has just unlocked the Vault or changed the setting.
            self.countdown = limit.map(|limit| Countdown {
                limit,
                last_input: cx.background_executor().now(),
                last_input_system: SystemTime::now(),
                _timer: Self::start_timer(limit, cx),
            });
        }
    }

    /// The only timer. Input does not touch it: when it is up, it goes on for
    /// what remains since the last input.
    fn start_timer(limit: Duration, cx: &Context<Self>) -> Task<()> {
        cx.spawn(async move |locker, cx| {
            let mut remaining = limit;
            while !remaining.is_zero() {
                cx.background_executor().timer(remaining).await;
                let updated =
                    locker.update(cx, |locker, cx| locker.lock_if_due(SystemTime::now(), cx));
                let Ok(Some(still_remaining)) = updated else {
                    return;
                };
                remaining = still_remaining;
            }
        })
    }

    /// Returns how long there may still be no input, if there is a limit.
    fn lock_if_due(&mut self, system_now: SystemTime, cx: &mut Context<Self>) -> Option<Duration> {
        let now = cx.background_executor().now();
        let remaining = self.countdown.as_ref()?.remaining(now, system_now);
        if remaining.is_zero() {
            self.vault.update(cx, |vault, cx| vault.lock(cx));
        }
        Some(remaining)
    }

    /// While the computer sleeps, the system may end every question to the user.
    pub(crate) fn is_asleep(&self) -> bool {
        self.is_asleep
    }

    /// The computer goes to sleep.
    pub fn handle_sleep(&mut self, cx: &mut Context<Self>) {
        self.is_asleep = true;
        cx.emit(Slept);
        match self.vault.read(cx).phase() {
            VaultPhase::Busy => self.slept_while_busy = true,
            VaultPhase::Open(_) | VaultPhase::Missing | VaultPhase::Locked(_) => {
                self.lock_for_sleep(cx);
            }
        }
    }

    /// The computer has been asleep. This locks as well, also without a look at the
    /// time: the system may not have told before that it goes to sleep.
    pub fn handle_wake(&mut self, cx: &mut Context<Self>) {
        self.handle_sleep(cx);
        self.is_asleep = false;
    }

    fn lock_for_sleep(&mut self, cx: &mut Context<Self>) {
        if self.countdown.is_some() {
            self.vault.update(cx, |vault, cx| vault.lock(cx));
        }
    }

    /// The user has touched the keyboard or the mouse at this time of the system.
    /// If that was too late, because the computer has slept without telling, it
    /// locks and nobody else gets the input.
    pub fn handle_input(&mut self, system_now: SystemTime, cx: &mut Context<Self>) {
        if self.lock_if_due(system_now, cx) == Some(Duration::ZERO) {
            return cx.stop_propagation();
        }
        // This happens for every move of the mouse.
        if let Some(countdown) = &mut self.countdown {
            countdown.last_input = cx.background_executor().now();
            countdown.last_input_system = system_now;
        }
    }

    /// Notices the mouse in the whole window, also above dialogs. It has to be
    /// the first element of the window, or others could keep something from it.
    pub(crate) fn mouse_listener(locker: &Entity<Self>) -> impl IntoElement + use<> {
        let locker = locker.clone();
        canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                notice(&locker, window, |locker, event: &MouseMoveEvent| {
                    // Windows also sends one when it draws a window under a mouse
                    // that rests.
                    locker.pointer.replace(event.position) != Some(event.position)
                });
                notice(&locker, window, |_, _: &MouseDownEvent| true);
                notice(&locker, window, |_, _: &ScrollEvent| true);
            },
        )
        .absolute()
    }
}

/// `is_input` tells whether the event comes from the user.
fn notice<Event: MouseEvent>(
    locker: &Entity<AutoLocker>,
    window: &mut Window,
    is_input: fn(&mut AutoLocker, &Event) -> bool,
) {
    let locker = locker.clone();
    window.on_mouse_event(move |event: &Event, phase, _, cx: &mut App| {
        if phase == DispatchPhase::Capture {
            locker.update(cx, |locker, cx| {
                if is_input(locker, event) {
                    locker.handle_input(SystemTime::now(), cx);
                }
            });
        }
    });
}
