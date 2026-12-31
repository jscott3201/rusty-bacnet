//! Which readings of a restart time tell of one restart (#3233).

use bacnet_encoding::primitives::encode_timestamp_choice;
use bacnet_types::primitives::{BACnetTimeStamp, Date, Time};
use bytes::BytesMut;

use super::Reading;

const NONE: u8 = 0xFF;

fn time(hour: u8, minute: u8, second: u8, hundredths: u8) -> Time {
    Time {
        hour,
        minute,
        second,
        hundredths,
    }
}

/// The day `month`-`day` of the year 1900 + `year`, its weekday not given.
fn date(year: u8, month: u8, day: u8) -> Date {
    Date {
        year,
        month,
        day,
        day_of_week: NONE,
    }
}

/// As the hub reads it: encoded, and decoded again.
fn read(at: BACnetTimeStamp) -> Reading {
    let mut raw = BytesMut::new();
    encode_timestamp_choice(&mut raw, &at).unwrap();
    let reading = Reading::of(&raw);
    assert_eq!(reading, Reading::At(at));
    reading
}

fn at(date: Date, time: Time) -> Reading {
    read(BACnetTimeStamp::DateTime { date, time })
}

fn clock(time: Time) -> Reading {
    read(BACnetTimeStamp::Time(time))
}

fn number(number: u16) -> Reading {
    read(BACnetTimeStamp::SequenceNumber(number))
}

/// Whether two agree, whichever is read first.
#[track_caller]
fn agree(one: &Reading, other: &Reading) -> bool {
    let agree = one.agrees(other);
    assert_eq!(other.agrees(one), agree, "{one:?} and {other:?}");
    agree
}

#[test]
fn dates_and_times_less_than_five_seconds_apart_agree() {
    let day = date(126, 12, 30);
    let first = at(day, time(8, 0, 58, 0));
    assert!(agree(&first, &first));
    assert!(agree(&first, &at(day, time(8, 1, 2, 99))));
    assert!(!agree(&first, &at(day, time(8, 1, 3, 0))));
    assert!(!agree(&first, &at(day, time(7, 59, 58, 0))));
    // The same time of another day is another restart.
    assert!(!agree(&first, &at(date(126, 12, 31), time(8, 0, 58, 0))));
}

#[test]
fn a_date_and_time_counts_on_across_midnight_and_the_year() {
    let last = at(date(126, 12, 31), time(23, 59, 58, 0));
    let next = date(127, 1, 1);
    assert!(agree(&last, &at(next, time(0, 0, 2, 0))));
    assert!(!agree(&last, &at(next, time(0, 0, 3, 0))));
    assert!(!agree(&last, &at(next, time(23, 59, 58, 0))));
}

#[test]
fn a_time_without_a_date_is_compared_across_midnight() {
    let last = clock(time(23, 59, 58, 50));
    assert!(agree(&last, &clock(time(0, 0, 3, 49))));
    assert!(!agree(&last, &clock(time(0, 0, 3, 50))));
    assert!(!agree(&last, &clock(time(11, 59, 58, 50))));
}

/// A device whose clock has no day yet gives the time with a date that says
/// nothing: as one without a date.
#[test]
fn a_date_that_names_no_day_counts_for_nothing() {
    let none = date(NONE, NONE, NONE);
    let last = at(none, time(23, 59, 58, 0));
    assert!(agree(&last, &at(none, time(0, 0, 1, 0))));
    assert!(!agree(&last, &at(none, time(0, 0, 3, 0))));
    // Its clock was set since: that is a change.
    assert!(!agree(&last, &at(date(126, 12, 30), time(23, 59, 58, 0))));
}

#[test]
fn a_time_that_says_nothing_agrees_with_itself_alone() {
    let none = time(NONE, NONE, NONE, NONE);
    assert!(agree(&clock(none), &clock(none)));
    assert!(!agree(&clock(none), &clock(time(0, 0, 0, 0))));
    let day = date(126, 12, 30);
    assert!(agree(&at(day, none), &at(day, none)));
    assert!(!agree(&at(day, none), &at(day, time(0, 0, 0, 0))));
}

/// A clock that gives no seconds, or no parts of them, is at their start.
#[test]
fn a_clock_without_seconds_is_at_the_minute() {
    let coarse = clock(time(8, 5, NONE, NONE));
    assert!(agree(&coarse, &clock(time(8, 5, 4, 99))));
    assert!(!agree(&coarse, &clock(time(8, 6, NONE, NONE))));
}

#[test]
fn any_other_sequence_number_is_another_restart() {
    assert!(agree(&number(7), &number(7)));
    assert!(!agree(&number(7), &number(8)));
    assert!(!agree(&number(u16::MAX), &number(0)));
}

#[test]
fn two_forms_are_two_restarts() {
    let clock_time = time(0, 0, 1, 0);
    assert!(!agree(&number(1), &clock(clock_time)));
    assert!(!agree(
        &clock(clock_time),
        &at(date(126, 12, 30), clock_time)
    ));
}

/// Octets of no form (an Unsigned with the tag of its type, or a time with
/// more behind it) tell of a restart only when they change.
#[test]
fn octets_of_no_form_are_compared_as_they_are() {
    let other = |raw: &[u8]| {
        let reading = Reading::of(raw);
        assert_eq!(reading, Reading::Other(raw.to_vec()));
        reading
    };
    let one = other(&[0x21, 1]);
    assert!(agree(&one, &other(&[0x21, 1])));
    assert!(!agree(&one, &other(&[0x21, 2])));
    assert!(!agree(&one, &number(1)));
    other(&[0x19, 1, 0]);
    other(&[]);
}
