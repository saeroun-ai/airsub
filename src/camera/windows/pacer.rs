//! Drops pictures that come faster than wanted. Also compiled into the filter (`native/windows`).

use std::time::{Duration, Instant};

pub struct Pacer {
    interval: Duration,
    next: Option<Instant>,
}

impl Pacer {
    pub fn new(interval: Duration) -> Self {
        Self {
            interval,
            next: None,
        }
    }

    /// Whether to show a picture that arrives `now`. Keeps the wanted rate on average, also if it is no divisor of the
    /// rate at which pictures arrive, and tolerates that they do not arrive at regular intervals.
    pub fn is_due(&mut self, now: Instant) -> bool {
        let Some(next) = self.next else {
            self.next = Some(now + self.interval);
            return true;
        };
        if now + self.interval / 4 < next {
            return false;
        }
        let planned = next + self.interval;
        // After a pause, it does not catch up.
        self.next = Some(if planned > now {
            planned
        } else {
            now + self.interval
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pictures shown in ten seconds, with arrivals up to `jitter` ms late.
    fn shown(arriving: u32, wanted: u32, jitter: u64) -> usize {
        let mut pacer = Pacer::new(Duration::from_secs(1) / wanted);
        let start = Instant::now();
        (0..arriving * 10)
            .filter(|&i| {
                let late = Duration::from_millis(u64::from(i) * 7 % (jitter + 1));
                pacer.is_due(start + Duration::from_secs(1) * i / arriving + late)
            })
            .count()
    }

    #[test]
    fn keeps_the_rate() {
        for (arriving, wanted, expected) in [
            (30, 30, 300),
            (60, 30, 300),
            (30, 25, 250),
            (30, 60, 300),
            (60, 24, 240),
            (15, 30, 150),
        ] {
            for jitter in [0, 5] {
                let shown = shown(arriving, wanted, jitter);
                assert!(
                    shown.abs_diff(expected) <= 5,
                    "{arriving} -> {wanted}, {jitter} ms: {shown}"
                );
            }
        }
    }

    #[test]
    fn does_not_catch_up_after_a_pause() {
        let mut pacer = Pacer::new(Duration::from_millis(40));
        let start = Instant::now();
        assert!(pacer.is_due(start));
        let later = start + Duration::from_secs(5);
        assert!(pacer.is_due(later));
        assert!(!pacer.is_due(later + Duration::from_millis(10)));
        assert!(pacer.is_due(later + Duration::from_millis(40)));
    }
}
