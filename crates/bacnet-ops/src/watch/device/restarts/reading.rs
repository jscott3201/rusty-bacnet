//! A device's Time_Of_Device_Restart as it was read, and whether two of them
//! tell of one restart (#3233).

use bacnet_encoding::primitives::decode_timestamp_choice;
use bacnet_types::calendar::SpecificDate;
use bacnet_types::primitives::{BACnetTimeStamp, Date, Time};

/// Two times of one form that are this much apart, in hundredths of a
/// second, are of two restarts. A device that works the time out from how
/// long it runs, each time it is asked, is a second or two off now and then.
const APART: i64 = 5 * 100;

/// A day in hundredths of a second.
const DAY: i64 = 24 * 60 * 60 * 100;

/// A device's Time_Of_Device_Restart, as it was read.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::watch) enum Reading {
    /// In one of the property's three forms.
    At(BACnetTimeStamp),
    /// Its octets, which are none of them. Others tell of a restart all the
    /// same, but not when it was.
    Other(Vec<u8>),
}

impl Reading {
    /// The encoded value `raw`.
    pub(super) fn of(raw: &[u8]) -> Self {
        match decode_timestamp_choice(raw, 0) {
            Ok((at, end)) if end == raw.len() => Self::At(at),
            _ => Self::Other(raw.to_vec()),
        }
    }

    /// Whether this and `other` tell of the same restart.
    pub(super) fn agrees(&self, other: &Self) -> bool {
        use BACnetTimeStamp::{DateTime, Time};
        match (self, other) {
            (Self::At(Time(one)), Self::At(Time(other))) => same_time(one, other),
            (
                Self::At(DateTime { date, time }),
                Self::At(DateTime {
                    date: other_date,
                    time: other_time,
                }),
            ) => match (day(date), day(other_date)) {
                (Some(one), Some(other)) => same_instant((one, time), (other, other_time)),
                // As good as none: it can't be counted from.
                _ => date == other_date && same_time(time, other_time),
            },
            // A sequence number, and what is of no form or of two.
            _ => self == other,
        }
    }
}

/// The days up to `date`, if it names one.
fn day(date: &Date) -> Option<i64> {
    Some(SpecificDate::from_date(date)?.days_since_1970())
}

/// How far into its day `time` is, in hundredths of a second, if it says so.
/// A clock without seconds, or without parts of them, is at their start.
fn hundredths(time: &Time) -> Option<i64> {
    let or_none = |part: u8| match part {
        Time::UNSPECIFIED => 0,
        part => i64::from(part),
    };
    let (hour, minute) = (time.hour, time.minute);
    (hour < 24 && minute < 60).then(|| {
        let minutes = i64::from(hour) * 60 + i64::from(minute);
        (minutes * 60 + or_none(time.second)) * 100 + or_none(time.hundredths)
    })
}

/// The same of two times without a day: the shorter way round, which may be
/// across midnight.
fn same_time(one: &Time, other: &Time) -> bool {
    match (hundredths(one), hundredths(other)) {
        (Some(one), Some(other)) => {
            let apart = (one - other).abs();
            apart.min(DAY - apart) < APART
        }
        _ => one == other,
    }
}

fn same_instant(one: (i64, &Time), other: (i64, &Time)) -> bool {
    match (hundredths(one.1), hundredths(other.1)) {
        (Some(into_one), Some(into_other)) => {
            let (one, other) = (one.0 * DAY + into_one, other.0 * DAY + into_other);
            (one - other).abs() < APART
        }
        _ => one == other,
    }
}

#[cfg(test)]
mod tests;
