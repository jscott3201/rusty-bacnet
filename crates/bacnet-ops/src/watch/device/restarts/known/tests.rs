//! What the readings of a time say, one after another (#3233): those of an
//! hour, or as long as said.

use bacnet_types::primitives::{BACnetTimeStamp, Date, Time};

use super::*;

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;

/// The time `seconds` after a midnight, with the date.
fn at(seconds: u64) -> Reading {
    let part = |of: u64| u8::try_from(of).unwrap();
    let day = part(1 + seconds / DAY);
    Reading::At(BACnetTimeStamp::DateTime {
        date: Date {
            year: 126,
            month: 12,
            day,
            day_of_week: 0xFF,
        },
        time: Time {
            hour: part(seconds / HOUR % 24),
            minute: part(seconds / 60 % 60),
            second: part(seconds % 60),
            hundredths: 0,
        },
    })
}

/// What readings of `time`, given when and the how many-th it is, say if they
/// follow each other by the `intervals` in turn, for `length` seconds: the
/// restarts told, and whether it moves by itself at the end.
fn told(intervals: &[u64], length: u64, time: impl Fn(u64, u64) -> u64) -> (usize, bool) {
    let start = Instant::now();
    let mut known = Known::first(start, at(time(0, 0)));
    let (mut when, mut told) = (0, 0);
    for (nth, every) in intervals.iter().cycle().enumerate() {
        when += every;
        if when > length {
            break;
        }
        let nth = u64::try_from(nth + 1).unwrap();
        let now = start + Duration::from_secs(when);
        let says = known.takes(now, at(time(when, nth)));
        told += usize::from(says == Says::Restarted);
        assert_eq!(says == Says::Nothing, known.moves());
    }
    (told, known.moves())
}

/// A time that is the device's clock: polls closer than what two times of one
/// restart may differ by find nothing, and all others four restarts.
#[test]
fn a_clock_tells_of_four_restarts_at_most() {
    for every in [1, 2, 4] {
        assert_eq!(told(&[every], HOUR, |at, _| at), (0, false), "{every}");
    }
    for intervals in [&[5][..], &[10], &[60], &[600], &[4, 6], &[6, 4], &[1, 9]] {
        assert_eq!(
            told(intervals, HOUR, |at, _| at),
            (4, true),
            "{intervals:?}"
        );
    }
}

/// One that is a second off now and then, and one that drifts, by a second an
/// answer or by some seconds a day.
#[test]
fn a_time_that_is_off_a_little_tells_nothing() {
    for every in [1, 5, 10, 60, 600] {
        let off = told(&[every], HOUR, |_, nth| 100 + nth * 7 % 3);
        assert_eq!(off, (0, false), "{every}");
        assert_eq!(told(&[every], HOUR, |_, nth| nth), (0, false), "{every}");
    }
    let drifts = |at, _| at / 20_000;
    assert_eq!(told(&[300], 30 * DAY, drifts), (0, false));
}

/// Real restarts, five minutes apart, are told each time, as the time stands
/// in between. Where no reading finds that it stands, they are as a clock.
#[test]
fn restarts_with_a_reading_between_them_are_all_told() {
    let restarts = |at, _| at / 300 * 300;
    for every in [1, 2, 5, 10, 60] {
        assert_eq!(told(&[every], HOUR, restarts), (12, false), "{every}");
    }
    assert_eq!(told(&[300], HOUR, restarts), (4, true));
}

/// Moving by itself, it says nothing until two readings since agree, however
/// long that takes: not the one before them, and not two that are close.
#[test]
fn a_time_that_moved_by_itself_says_something_once_it_stands() {
    let start = Instant::now();
    let mut known = Known::first(start, at(0));
    let mut take = |when: u64, time: u64| {
        let says = known.takes(start + Duration::from_secs(when), at(time));
        (says, known.moves())
    };
    let nothing = (Says::Nothing, true);
    for nth in 1..5 {
        assert_eq!(take(nth * 60, nth * 60), (Says::Restarted, false));
    }
    assert_eq!(take(300, 300), nothing);
    // It agrees with the one that said that it moves.
    assert_eq!(take(HOUR, 300), nothing);
    assert_eq!(take(2 * HOUR, 7000), nothing);
    assert_eq!(take(2 * HOUR + 9, 7000), nothing);
    assert_eq!(take(3 * HOUR, 7001), (Says::Same, false));
    // From there on it says as much as any.
    assert_eq!(take(3 * HOUR + 60, 9000), (Says::Restarted, false));
}

/// A run ends with the reading of the last change again, ten seconds later at
/// the least, and not with one that only agrees with the one before.
#[test]
fn a_run_ends_as_the_time_of_the_last_change_stands() {
    let start = Instant::now();
    let after = |last: &[(u64, u64)]| {
        let mut known = Known::first(start, at(0));
        for nth in 1..5 {
            known.takes(start + Duration::from_secs(nth * 60), at(nth * 60));
        }
        for (when, time) in last {
            known.takes(start + Duration::from_secs(*when), at(*time));
        }
        known.takes(start + Duration::from_secs(1000), at(1000));
        known.moves()
    };
    assert!(after(&[]));
    assert!(after(&[(249, 240)]), "too soon");
    assert!(!after(&[(250, 240)]));
    assert!(!after(&[(249, 240), (258, 244)]));
    assert!(after(&[(249, 244), (258, 248)]), "it moved on");
}

/// Points that come with what another scheduler knew are told of what is new,
/// but by no time that moves by itself, here or there.
#[test]
fn a_time_that_moves_by_itself_tells_no_arrival() {
    let start = Instant::now();
    let moves = |known: &mut Known| {
        for nth in 1..=5 {
            known.takes(start + Duration::from_secs(nth * 60), at(nth * 60));
        }
        assert!(known.moves());
    };
    let one = Known::first(start, at(0));
    let mut other = Known::first(start, at(1000));
    assert_eq!(one.since(&one), None);
    assert_eq!(other.since(&one), Some(&at(1000)));
    moves(&mut other);
    assert_eq!(other.since(&one), None);
    assert_eq!(one.since(&other), None);
}

/// Of what two schedulers know of a device, that counts which was read last,
/// whether the time was another by then or not.
#[test]
fn the_reading_taken_last_is_the_newer() {
    let start = Instant::now();
    let mut one = Known::first(start, at(0));
    let mut other = one.clone();
    assert!(!other.is_newer(&one) && !one.is_newer(&other), "the same");
    for (after, time) in [(10, 0), (20, 1000)] {
        other.takes(start + Duration::from_secs(after), at(time));
        assert!(other.is_newer(&one) && !one.is_newer(&other), "{after}");
    }
    one.takes(start + Duration::from_secs(21), at(1000));
    assert!(one.is_newer(&other));
}
