use std::{
    collections::VecDeque,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

/// How far a transfer is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub files: usize,
    pub bytes: u64,
    /// `None` until everything has been counted.
    pub total: Option<(usize, u64)>,
    /// Over the last seconds.
    pub bytes_per_second: u64,
    /// The name of a file that is being copied.
    pub current: Option<String>,
    /// Whether it does nothing else than to wait for an answer.
    pub is_waiting_for_answer: bool,
}

#[derive(Default)]
pub(super) struct Measure(Mutex<Values>);

#[derive(Default)]
struct Values {
    files: usize,
    bytes: u64,
    total: Option<(usize, u64)>,
    speed: Speed,
    running: Vec<(usize, String)>,
    is_waiting_for_answer: bool,
}

impl Measure {
    pub(super) fn progress(&self) -> Progress {
        let mut values = self.values();
        Progress {
            files: values.files,
            bytes: values.bytes,
            total: values.total,
            bytes_per_second: values.speed.at(Instant::now()),
            current: values.running.first().map(|(_, name)| name.clone()),
            is_waiting_for_answer: values.is_waiting_for_answer,
        }
    }

    pub(super) fn count(&self, total: Option<(usize, u64)>) {
        self.values().total = total;
    }

    /// One less is to be copied.
    pub(super) fn leave_out(&self, bytes: u64) {
        if let Some((files, total)) = &mut self.values().total {
            *files -= 1;
            *total = total.saturating_sub(bytes);
        }
    }

    /// A file has another size than it was counted with.
    pub(super) fn correct_total(&self, before: u64, now: u64) {
        if let Some((_, total)) = &mut self.values().total {
            *total = (*total + now).saturating_sub(before);
        }
    }

    pub(super) fn begin(&self, index: usize, name: String) {
        self.values().running.push((index, name));
    }

    pub(super) fn end_one(&self, index: usize) {
        self.values()
            .running
            .retain(|(running, _)| *running != index);
    }

    /// Nothing runs any more.
    pub(super) fn end(&self) {
        let mut values = self.values();
        values.running.clear();
        values.speed = Speed::default();
        values.is_waiting_for_answer = false;
    }

    pub(super) fn wait_for_answer(&self, is_waiting: bool) {
        self.values().is_waiting_for_answer = is_waiting;
    }

    pub(super) fn done(&self) {
        self.values().files += 1;
    }

    pub(super) fn moved(&self, bytes: u64) {
        let mut values = self.values();
        values.bytes += bytes;
        values.speed.add(bytes, Instant::now());
    }

    /// So much of a file is there already, instead of so much.
    pub(super) fn correct(&self, before: u64, now: u64) {
        let mut values = self.values();
        values.bytes = values.bytes - before + now;
    }

    fn values(&self) -> MutexGuard<'_, Values> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Over which time the speed is measured, and how many times in it.
const WINDOW: Duration = Duration::from_secs(5);
const STEP: Duration = Duration::from_millis(250);

#[derive(Default)]
struct Speed {
    moved: u64,
    /// How much had been moved at some moments.
    samples: VecDeque<(Instant, u64)>,
}

impl Speed {
    fn add(&mut self, bytes: u64, now: Instant) {
        let last = self.samples.back();
        if last.is_none_or(|(time, _)| now.duration_since(*time) >= STEP) {
            self.samples.push_back((now, self.moved));
        }
        self.moved += bytes;
    }

    fn at(&mut self, now: Instant) -> u64 {
        // The newest one stays, so that the speed falls to zero and not to nothing at once.
        while self.samples.len() > 1 && now.duration_since(self.samples[0].0) > WINDOW {
            self.samples.pop_front();
        }
        let Some((time, moved)) = self.samples.front() else {
            return 0;
        };
        // At the very beginning, any speed would be a guess.
        let elapsed = now.duration_since(*time).max(STEP);
        ((self.moved - moved) as f64 / elapsed.as_secs_f64()) as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_speed_of_the_last_seconds() {
        let start = Instant::now();
        let at = |tenths: u64| start + Duration::from_millis(tenths * 100);
        let mut speed = Speed::default();
        assert_eq!(speed.at(at(0)), 0);
        for tenth in 0..200 {
            speed.add(100, at(tenth));
        }
        let steady = speed.at(at(200));
        assert!((950..=1050).contains(&steady), "{steady}");
        // Then ten times as fast.
        for tenth in 200..260 {
            speed.add(1000, at(tenth));
        }
        let fast = speed.at(at(260));
        assert!((9_000..=10_500).contains(&fast), "{fast}");
        // Then nothing.
        let (soon, later) = (speed.at(at(300)), speed.at(at(1000)));
        assert!(soon < fast / 2 + 1000 && later < 200, "{soon} {later}");
    }
}
