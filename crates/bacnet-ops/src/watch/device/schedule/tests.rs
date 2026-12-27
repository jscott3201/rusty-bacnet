//! The instants alone, without a device; `watch/schedule_tests.rs` has them
//! in a hub.

use super::*;

const EVERY: Duration = Duration::from_secs(5);

/// A schedule, and the instant its times count from.
struct Times {
    schedule: Schedule,
    from: Instant,
}

impl Times {
    fn new() -> Self {
        let (schedule, from) = (Schedule::default(), Instant::now());
        Self { schedule, from }
    }

    fn at(&self, seconds: f64) -> Instant {
        self.from + Duration::from_secs_f64(seconds)
    }

    /// A poll from `from` to `to`, `anew` after a silence: the instant it
    /// was for, and the one the next is due at, in seconds.
    fn poll(&mut self, from: f64, to: f64, anew: bool) -> (f64, f64) {
        assert!(self.schedule.is_due(self.at(from)), "due at {from} s");
        let due = self.schedule.started(self.at(from), EVERY, anew);
        self.schedule.ended(self.at(to), EVERY);
        (due.duration_since(self.from).as_secs_f64(), self.next())
    }

    fn next(&self) -> f64 {
        let due = self.schedule.due.expect("a poll went");
        due.duration_since(self.from).as_secs_f64()
    }
}

/// The interval counts from a poll's start, and a poll sent late, by a
/// tick or by longer than the interval, moves no instant.
#[test]
fn a_poll_is_due_one_interval_after_the_last_one_was() {
    let mut times = Times::new();
    assert_eq!(times.poll(0.0, 1.0, false), (0.0, 5.0));
    assert!(!times.schedule.is_due(times.at(4.9)));
    assert_eq!(times.poll(5.2, 6.2, false), (5.0, 10.0));
    assert_eq!(times.poll(13.0, 14.0, false), (10.0, 15.0));
    assert_eq!(times.poll(27.0, 28.0, false), (25.0, 30.0));
}

/// A poll out at an instant skips it, also one that ends right on it: the
/// next always waits.
#[test]
fn a_poll_skips_the_instants_it_runs_past() {
    for (took, next) in [(4.9, 5.0), (5.0, 10.0), (6.0, 10.0), (24.0, 25.0)] {
        assert_eq!(Times::new().poll(0.0, took, false), (0.0, next));
    }
}

/// The first poll after a silence starts the instants again, and so does
/// the first after an instant with nothing to read.
#[test]
fn a_silence_and_an_idle_device_start_the_instants_again() {
    let mut times = Times::new();
    times.poll(0.0, 1.0, false);
    assert_eq!(times.poll(37.0, 38.0, true), (37.0, 42.0));
    times.schedule.idle();
    assert_eq!(times.poll(53.0, 54.0, false), (53.0, 58.0));
}

/// A first read stands in for a poll while there are no instants, and
/// moves none there are.
#[test]
fn a_first_read_stands_in_for_the_first_poll() {
    let mut times = Times::new();
    times.schedule.read_first(times.at(1.0), EVERY);
    assert_eq!(times.next(), 6.0);
    times.schedule.read_first(times.at(4.0), EVERY);
    assert_eq!(times.next(), 6.0);
}
