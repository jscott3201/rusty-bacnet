//! Dependency-neutral clock data exposed to BACnet objects.

use bacnet_types::bitstring::DaysOfWeek;
use bacnet_types::calendar::SpecificDate;
use bacnet_types::primitives::{Date, Time};

/// One coherent sample of the Device clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockFrame {
    /// Device local date.
    pub local_date: Date,
    /// Device local time.
    pub local_time: Time,
    /// Signed minutes west of UTC.
    pub utc_offset: i16,
    /// Whether daylight-saving time is currently applied.
    pub daylight_savings_status: bool,
}

impl ClockFrame {
    /// Return this frame's day of the week as a single [`DaysOfWeek`] flag,
    /// or `None` for an unavailable/invalid day-of-week value.
    pub fn day_of_week(self) -> Option<DaysOfWeek> {
        (1..=7)
            .contains(&self.local_date.day_of_week)
            .then(|| DaysOfWeek::from_bits_truncate(1 << (self.local_date.day_of_week - 1)))
    }

    /// Whether this frame is a fully specified, internally consistent Device
    /// DateTime suitable for timestamping notifications.
    pub fn is_valid_actual_datetime(self) -> bool {
        SpecificDate::from_date(&self.local_date)
            .is_some_and(|day| day.weekday() == self.local_date.day_of_week)
            && self.local_time.is_specific()
    }
}

/// Synchronous read port for a coherent Device clock sample.
///
/// `None` means that no wall-clock frame is available. Implementations must
/// return all four fields from the same sample.
///
/// A host may also let peers write the Device's UTC_Offset and
/// Daylight_Savings_Status through it (#2395): an opt-in, off unless the
/// clock says so ([`takes_zone_writes`](Self::takes_zone_writes)). Clause
/// 12.11 doesn't require either to be writable.
pub trait ClockReader: Send + Sync {
    /// Read one coherent frame, or report that no wall clock is available.
    fn read_clock(&self) -> Option<ClockFrame>;

    /// Whether a peer may write the Device's UTC_Offset and
    /// Daylight_Savings_Status through this clock. `false` by default: both
    /// are then read-only to a peer.
    fn takes_zone_writes(&self) -> bool {
        false
    }

    /// Whether the clock takes the zone a peer's write leaves,
    /// `utc_offset` minutes west of UTC and `daylight_savings_status`, now,
    /// without moving it: the error the write is answered with when it
    /// doesn't. The Device asks before it saves the write, and only moves
    /// the clock ([`write_zone`](Self::write_zone)) once storage has it.
    /// The default refuses with PROPERTY / WRITE_ACCESS_DENIED.
    fn check_zone(
        &self,
        _utc_offset: i16,
        _daylight_savings_status: bool,
    ) -> Result<(), bacnet_types::error::Error> {
        Err(bacnet_types::error::Error::protocol(
            bacnet_types::enums::ErrorClass::PROPERTY,
            bacnet_types::enums::ErrorCode::WRITE_ACCESS_DENIED,
        ))
    }

    /// Move the clock to a zone [`check_zone`](Self::check_zone) took, as
    /// the host's own zone change does: the clock keeps its UTC instant, so
    /// local time moves by the difference between the zones, and a
    /// synchronized clock stays synchronized. The Device calls it only
    /// while [`takes_zone_writes`](Self::takes_zone_writes) is `true`, with
    /// the database held for writing since the check, so a reader holding
    /// the database guard sees the old zone or the new, never part of the
    /// change. Refused only by a clock that can't be reached; the default
    /// refuses with PROPERTY / WRITE_ACCESS_DENIED.
    fn write_zone(
        &self,
        _utc_offset: i16,
        _daylight_savings_status: bool,
    ) -> Result<(), bacnet_types::error::Error> {
        Err(bacnet_types::error::Error::protocol(
            bacnet_types::enums::ErrorClass::PROPERTY,
            bacnet_types::enums::ErrorCode::WRITE_ACCESS_DENIED,
        ))
    }
}

/// The local date and time to stamp on a BACnetDateTime property when an
/// object changes it: the Device clock's current frame, or a date and time
/// with every field unspecified when there is no clock or its frame is not a
/// valid actual date and time.
pub(crate) fn stamp_datetime(clock: Option<&dyn ClockReader>) -> (Date, Time) {
    current_datetime(clock).unwrap_or(UNSPECIFIED_DATE_TIME)
}

/// The Device clock's current local date and time, or `None` when there is
/// no clock or its frame is not a valid actual date and time.
pub(crate) fn current_datetime(clock: Option<&dyn ClockReader>) -> Option<(Date, Time)> {
    clock
        .and_then(ClockReader::read_clock)
        .filter(|frame| frame.is_valid_actual_datetime())
        .map(|frame| (frame.local_date, frame.local_time))
}

/// Hundredths of a second in a day.
const HUNDREDTHS_PER_DAY: i64 = 24 * 60 * 60 * 100;

/// The local moment `value` names, as hundredths of a second since
/// 1970-01-01 00:00 local time, or `None` when it names none.
///
/// A written BACnetDateTime names a moment when its date is a real day and
/// its hour and minute are set. Workstations often leave the seconds or the
/// hundredths unspecified, so each of those counts as zero. The weekday octet
/// may be unspecified or disagree with the date, but must be in range: it
/// never changes the day named. Anything else partly unspecified, and the
/// wholly unspecified value, name no moment.
pub(crate) fn local_moment(value: (Date, Time)) -> Option<i64> {
    let (day, of_day) = local_day_and_time(value)?;
    Some(day.days_since_1970() * HUNDREDTHS_PER_DAY + i64::from(of_day))
}

/// The day `value` names and the hundredths of a second into it, by
/// [`local_moment`]'s rule.
fn local_day_and_time((date, time): (Date, Time)) -> Option<(SpecificDate, u32)> {
    let weekday = date.day_of_week == Date::UNSPECIFIED || (1..=7).contains(&date.day_of_week);
    let day = SpecificDate::from_date(&date).filter(|_| weekday)?;
    let or_zero = |field: u8| if field == Time::UNSPECIFIED { 0 } else { field };
    let time = Time {
        second: or_zero(time.second),
        hundredths: or_zero(time.hundredths),
        ..time
    };
    if !time.is_specific() {
        return None;
    }
    let of_day =
        ((u32::from(time.hour) * 60 + u32::from(time.minute)) * 60 + u32::from(time.second)) * 100
            + u32::from(time.hundredths);
    Some((day, of_day))
}

/// The local date and time `age` before `now`, to the hundredth of a
/// second; `None` when `now` names no moment, the answer is a day outside
/// 1900 to 2154, or `age` is more seconds than 32 bits hold (136 years).
/// Plain local arithmetic: a zone or daylight-saving change in between is
/// not undone.
///
/// Every division here is of a 32-bit value: the firmware images link this
/// through the database, and their targets have no 64-bit divide
/// (`div64_functions` in `firmware/link/size-budget.toml`).
pub(crate) fn datetime_before(
    now: (Date, Time),
    age: core::time::Duration,
) -> Option<(Date, Time)> {
    const SECONDS_PER_DAY: u32 = 24 * 60 * 60;
    const PER_DAY: u32 = SECONDS_PER_DAY * 100;
    let (day, of_day) = local_day_and_time(now)?;
    let age_seconds = u32::try_from(age.as_secs()).ok()?;
    let age_days = age_seconds / SECONDS_PER_DAY;
    let age_of_day = (age_seconds % SECONDS_PER_DAY) * 100 + age.subsec_nanos() / 10_000_000;
    // The part of a day goes back first, borrowing a day when it must.
    let (of_day, borrowed) = match of_day.checked_sub(age_of_day) {
        Some(of_day) => (of_day, 0),
        None => (of_day + PER_DAY - age_of_day, 1),
    };
    let days = day.days_since_1970() - i64::from(age_days) - borrowed;
    let day = SpecificDate::from_days_since_1970(days)?;
    let field = |value: u32| u8::try_from(value).ok();
    Some((
        day.to_date(),
        Time {
            hour: field(of_day / 360_000)?,
            minute: field(of_day / 6_000 % 60)?,
            second: field(of_day / 100 % 60)?,
            hundredths: field(of_day % 100)?,
        },
    ))
}

// A BACnetDateTime with every field unspecified, the value of a timestamp
// that has never been set.
pub(crate) use bacnet_types::constructed::UNSPECIFIED_DATE_TIME;

#[cfg(test)]
mod tests {
    use super::*;

    fn leap_day_frame() -> ClockFrame {
        ClockFrame {
            local_date: Date {
                year: 124,
                month: 2,
                day: 29,
                day_of_week: 4,
            },
            local_time: Time {
                hour: 23,
                minute: 59,
                second: 59,
                hundredths: 99,
            },
            utc_offset: 0,
            daylight_savings_status: false,
        }
    }

    #[test]
    fn actual_datetime_validation_checks_calendar_weekday_and_time() {
        let valid = leap_day_frame();
        assert!(valid.is_valid_actual_datetime());

        for invalid in [
            ClockFrame {
                local_date: Date {
                    day: 30,
                    ..valid.local_date
                },
                ..valid
            },
            ClockFrame {
                local_date: Date {
                    day_of_week: 5,
                    ..valid.local_date
                },
                ..valid
            },
            ClockFrame {
                local_time: Time {
                    hour: Time::UNSPECIFIED,
                    ..valid.local_time
                },
                ..valid
            },
        ] {
            assert!(!invalid.is_valid_actual_datetime());
        }
    }

    /// An age is taken off across the hundredth, the midnight, the month
    /// and the leap day; a moment that names no day gives none.
    #[test]
    fn a_datetime_before_another_crosses_midnight_and_month_ends() {
        use core::time::Duration;
        let now = (
            Date {
                year: 124,
                month: 3,
                day: 1,
                day_of_week: 5,
            },
            Time {
                hour: 0,
                minute: 0,
                second: 1,
                hundredths: 5,
            },
        );
        assert_eq!(datetime_before(now, Duration::ZERO), Some(now));
        let before = |age| datetime_before(now, age).unwrap();
        let (date, time) = before(Duration::from_millis(1_060));
        assert_eq!((date.month, date.day, date.day_of_week), (2, 29, 4));
        assert_eq!(
            (time.hour, time.minute, time.second, time.hundredths),
            (23, 59, 59, 99)
        );
        let (date, time) = before(Duration::from_secs(366 * 86_400 + 3_600));
        assert_eq!((date.year, date.month, date.day), (123, 2, 28));
        assert_eq!((time.hour, time.second, time.hundredths), (23, 1, 5));
        assert_eq!(datetime_before(now, Duration::MAX), None);
        // Whole days, the same time of day; a century back is still a day
        // the calendar has, and more seconds than 32 bits hold is not.
        let (date, time) = before(Duration::from_secs(2 * 86_400));
        assert_eq!((date.month, date.day, time), (2, 28, now.1));
        let (date, time) = before(Duration::from_secs(36_525 * 86_400));
        assert_eq!((date.year, date.month, date.day, time), (24, 3, 1, now.1));
        let past_32_bits = Duration::from_secs(u64::from(u32::MAX) + 1);
        assert_eq!(datetime_before(now, past_32_bits), None);
        assert_eq!(
            datetime_before(now, Duration::from_secs(200 * 366 * 86_400)),
            None
        );
        assert_eq!(datetime_before(UNSPECIFIED_DATE_TIME, Duration::ZERO), None);
    }
}
