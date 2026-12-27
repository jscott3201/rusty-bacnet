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

    /// `at` milliseconds in.
    fn at(&self, at: u64) -> Instant {
        self.from + Duration::from_millis(at)
    }

    /// A poll from `from` to `to`, `anew` after a silence: the instant it
    /// was for, and the one the next is due at, in milliseconds.
    fn poll(&mut self, from: u64, to: u64, anew: bool) -> (u128, u128) {
        assert!(self.schedule.is_due(self.at(from)), "due at {from} ms");
        let due = self.schedule.started(self.at(from), anew);
        self.schedule.ended(self.at(to), EVERY);
        (due.duration_since(self.from).as_millis(), self.next())
    }

    fn next(&self) -> u128 {
        let due = self.schedule.due.expect("a poll went");
        due.duration_since(self.from).as_millis()
    }
}

/// The interval counts from a poll's start, and a poll that starts up to a
/// tick late moves no instant: the scheduler's wake-ups never add up.
#[test]
fn a_poll_is_due_one_interval_after_the_last_one_was() {
    let mut times = Times::new();
    assert_eq!(times.poll(0, 1_000, false), (0, 5_000));
    assert!(!times.schedule.is_due(times.at(4_900)));
    assert_eq!(times.poll(5_200, 6_200, false), (5_000, 10_000));
    assert_eq!(times.poll(10_250, 11_000, false), (10_000, 15_000));
}

/// A poll that starts later than a tick has the instants counted from its
/// start: the next is a whole interval away, however late it was.
#[test]
fn a_poll_that_starts_late_moves_the_instants() {
    for late in [5_251, 5_500, 9_900, 13_000, 27_000] {
        let mut times = Times::new();
        times.poll(0, 1_000, false);
        let next = late + 5_000;
        let went = times.poll(late, late + 50, false);
        assert_eq!(went, (late.into(), next.into()));
        // What it runs past, it skips.
        let went = times.poll(next, next + 6_000, false);
        assert_eq!(went, (next.into(), (next + 10_000).into()));
    }
}

/// The scheduler wakes at the instant the next poll is due, and at none
/// once it is.
#[test]
fn the_next_instant_is_one_to_wake_at_until_it_comes() {
    let mut times = Times::new();
    assert_eq!(times.schedule.next(times.from), None, "due at once");
    times.poll(0, 1_000, false);
    assert_eq!(times.schedule.next(times.at(1_000)), Some(times.at(5_000)));
    assert_eq!(times.schedule.next(times.at(5_000)), None);
}

/// A poll out at an instant skips it, also one that ends right on it: the
/// next always waits.
#[test]
fn a_poll_skips_the_instants_it_runs_past() {
    for (took, next) in [
        (4_900, 5_000),
        (5_000, 10_000),
        (6_000, 10_000),
        (24_000, 25_000),
    ] {
        assert_eq!(Times::new().poll(0, took, false), (0, next));
    }
}

/// The first poll after a silence starts the instants again, and so does
/// the first after an instant with nothing to read.
#[test]
fn a_silence_and_an_idle_device_start_the_instants_again() {
    let mut times = Times::new();
    times.poll(0, 1_000, false);
    assert_eq!(times.poll(37_000, 38_000, true), (37_000, 42_000));
    times.schedule.idle();
    assert_eq!(times.poll(53_000, 54_000, false), (53_000, 58_000));
}

/// A first read stands in for a poll while there are no instants, and
/// moves none there are.
#[test]
fn a_first_read_stands_in_for_the_first_poll() {
    let mut times = Times::new();
    times.schedule.read_first(times.at(1_000), EVERY);
    assert_eq!(times.next(), 6_000);
    times.schedule.read_first(times.at(4_000), EVERY);
    assert_eq!(times.next(), 6_000);
}
