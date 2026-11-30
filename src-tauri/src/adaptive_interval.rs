//! Per-card background cadence, measured from the start of a real attempt.
use std::time::{Duration, Instant};

pub const TICK: Duration = Duration::from_secs(60);
const HEALTHY_MINUTES: [u64; 5] = [1, 1, 2, 4, 5];

#[derive(Default)]
pub struct Cadence {
    last_attempt: Option<Instant>,
    successes: usize,
    failures: u8,
}

impl Cadence {
    pub fn due(&self, now: Instant, maximum_minutes: u64) -> bool {
        let minutes = if self.successes == 0 {
            1
        } else {
            HEALTHY_MINUTES[self.successes - 1].min(maximum_minutes)
        };
        self.last_attempt.is_none_or(|last| now >= last + TICK * minutes as u32)
    }

    /// True once per uninterrupted sequence of three real failures.
    pub fn observe(&mut self, started: Instant, failed: bool) -> bool {
        self.last_attempt = Some(started);
        if failed {
            self.successes = 0;
            self.failures = (self.failures + 1).min(4);
            self.failures == 3
        } else {
            self.successes = (self.successes + 1).min(HEALTHY_MINUTES.len());
            self.failures = 0;
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn success_ramps_and_caps_per_card() {
        let mut card = Cadence::default();
        let mut now = Instant::now();
        assert!(card.due(now, 5));
        for minutes in [1, 1, 2, 4, 5, 5] {
            assert!(!card.observe(now, false));
            assert!(!card.due(now + TICK * minutes - Duration::from_millis(1), 5));
            now += TICK * minutes;
            assert!(card.due(now, 5));
        }
        card.observe(now, false);
        assert!(card.due(now + TICK * 3, 3));
    }

    #[test]
    fn retry_each_minute_and_notify_only_on_the_third_failure_until_recovery() {
        let mut card = Cadence::default();
        let mut now = Instant::now();
        for index in 1..=5 {
            assert_eq!(card.observe(now, true), index == 3);
            assert!(!card.due(now, 5));
            now += TICK;
            assert!(card.due(now, 5));
        }
        card.observe(now, false);
        assert!(card.due(now + TICK, 5));
        for index in 1..=3 {
            now += TICK;
            assert_eq!(card.observe(now, true), index == 3);
        }
    }
}
