use std::time::Duration;

/// How long to wait before connecting again. Doubles with every failure.
const FIRST_WAIT: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_secs(60);

/// How long a connection has to last to count as one that works. Something on the way
/// may accept every connection and drop it at once.
const STEADY: Duration = Duration::from_secs(10);

/// Spaces the attempts to connect again after a connection was lost, for the sync as
/// well as for connections to Hosts.
#[derive(Debug)]
pub struct Backoff {
    /// How long to wait after the next failure.
    wait: Duration,
}

impl Backoff {
    pub fn new() -> Self {
        Self { wait: FIRST_WAIT }
    }

    /// Up to half shorter by chance. Otherwise all that have lost their connection
    /// together would come back at the same moment.
    pub fn next_wait(&mut self) -> Duration {
        let random = getrandom::u32().expect("the operating system has randomness");
        let share = f64::from(random) / f64::from(u32::MAX);
        let wait = self.wait.mul_f64(0.5 + share / 2.);
        self.wait = (self.wait * 2).min(LONGEST_WAIT);
        wait
    }

    /// Starts over if the connection that has just ended has worked.
    pub fn connected_for(&mut self, time: Duration) {
        if time >= STEADY {
            *self = Self::new();
        }
    }
}

impl Default for Backoff {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_next(backoff: &mut Backoff, seconds: u64) {
        let longest = Duration::from_secs(seconds);
        let wait = backoff.next_wait();
        assert!(wait <= longest && wait >= longest / 2, "{wait:?}");
    }

    #[test]
    fn doubles_the_wait_until_a_connection_has_lasted() {
        let mut backoff = Backoff::new();
        for seconds in [1, 2, 4, 8, 16, 32, 60, 60] {
            assert_next(&mut backoff, seconds);
        }
        backoff.connected_for(Duration::from_millis(9_999));
        assert_next(&mut backoff, 60);
        backoff.connected_for(Duration::from_secs(10));
        assert_next(&mut backoff, 1);
        assert_next(&mut backoff, 2);
    }
}
