//! The other scheduled actions, through the server's pass with the counter
//! on AV-2 (#2853): the next midnight, a special event taking over and
//! handing back, leaving and re-entering Effective_Period, and Out_Of_Service
//! cleared. Under TRUE each new action reaches the target; under FALSE only
//! a change of value, or entering the period, does.

use bacnet_types::constructed::{
    BACnetCalendarEntry, BACnetDateRange, BACnetSpecialEvent, SpecialEventPeriod,
};
use bacnet_types::primitives::Date;

use super::*;

/// One pass: the day of September 2026 and the time the clock reads, and a
/// change made to the database before it.
type Step = (u8, u8, u8, Option<fn(&mut ObjectDatabase)>);

/// The writes AV-2 has counted after each of `steps`, made with
/// [`tick_schedules`], on a device whose Schedule is [`schedule`]`(every)`
/// with `adjust` made to it.
async fn counted(
    every: bool,
    adjust: impl FnOnce(&mut ScheduleObject),
    steps: &[Step],
) -> Vec<usize> {
    let writes = Arc::new(AtomicUsize::new(0));
    let (_, mut db) = device_with(every, &writes, adjust);
    let clock = SettableClock::at(2026, 9, steps[0].0, steps[0].1, steps[0].2);
    db.set_clock_reader(Some(clock.clone()));
    let db = Arc::new(RwLock::new(db));
    let mut counted = Vec::new();
    for &(day, hour, minute, change) in steps {
        if let Some(change) = change {
            change(&mut *db.write().await);
        }
        clock.set(2026, 9, day, hour, minute);
        tick_schedules(&db).await;
        counted.push(writes.load(Ordering::SeqCst));
    }
    counted
}

/// 14 September 2026, a Monday.
fn monday_14() -> Date {
    Date {
        year: 126,
        month: 9,
        day: 14,
        day_of_week: 1,
    }
}

fn schedule_1() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::SCHEDULE, 1).unwrap()
}

fn out_of_service(db: &mut ObjectDatabase, on: bool) {
    db.get_mut(&schedule_1())
        .unwrap()
        .write_property(
            PropertyIdentifier::OUT_OF_SERVICE,
            None,
            PropertyValue::Boolean(on),
            None,
        )
        .unwrap();
}

/// Schedule_Default all Tuesday, then again from Wednesday's midnight.
#[tokio::test]
async fn the_next_midnight_reaches_the_target_under_true_only() {
    for every in [false, true] {
        let steps: &[Step] = &[
            (14, 12, 30, None), // 21.0
            (15, 0, 0, None),   // Tuesday: Schedule_Default, 18.0
            (15, 12, 0, None),  // the same action
            (16, 0, 0, None),   // Wednesday: Schedule_Default again
        ];
        let expected: &[usize] = if every { &[1, 2, 2, 3] } else { &[1, 2, 2, 2] };
        assert_eq!(counted(every, |_| {}, steps).await, expected, "{every}");
    }
}

/// A special event for Monday 14 September at priority 5, with a
/// time-value from each `(hour, value)`.
fn monday_exception(entries: Vec<(u8, PropertyValue)>) -> impl FnOnce(&mut ScheduleObject) {
    move |schedule| {
        let list_of_time_values = entries
            .into_iter()
            .map(|(hour, value)| BACnetTimeValue {
                time: at(hour, 0),
                value,
            })
            .collect();
        schedule
            .add_exception(BACnetSpecialEvent {
                period: SpecialEventPeriod::CalendarEntry(BACnetCalendarEntry::Date(monday_14())),
                list_of_time_values,
                event_priority: 5,
            })
            .unwrap();
    }
}

/// A special event for Monday 14 September takes over at 09:00 with the
/// weekly entry's value, and at 10:00 its NULL hands control back to that
/// entry: two actions, neither changing the value.
#[tokio::test]
async fn an_exception_taking_over_and_ending_reaches_the_target_under_true_only() {
    for every in [false, true] {
        let exception = monday_exception(vec![
            (9, PropertyValue::Real(21.0)),
            (10, PropertyValue::Null),
        ]);
        let steps: &[Step] = &[
            (14, 8, 30, None), // the weekly 08:00 entry, 21.0
            (14, 9, 0, None),  // the exception takes over, 21.0
            (14, 9, 30, None), // the same action
            (14, 10, 0, None), // its NULL hands back to the 08:00 entry
            (14, 11, 0, None), // the same action
        ];
        let expected: &[usize] = if every {
            &[1, 2, 2, 3, 3]
        } else {
            &[1, 1, 1, 1, 1]
        };
        assert_eq!(counted(every, exception, steps).await, expected, "{every}");
    }
}

/// A special event made only of NULLs, at 09:00 and 10:00, never takes
/// control from the weekly 08:00 entry. Each NULL coming into effect hands
/// control back to that entry, and is an action of its own: TRUE writes
/// the weekly value again at both (lead decision, 2026-12-06).
#[tokio::test]
async fn an_exception_of_nulls_rewrites_the_weekly_value_under_true_only() {
    for every in [false, true] {
        let nulls = monday_exception(vec![(9, PropertyValue::Null), (10, PropertyValue::Null)]);
        let steps: &[Step] = &[
            (14, 8, 30, None), // the weekly 08:00 entry, 21.0
            (14, 9, 0, None),  // a NULL hands back to the 08:00 entry
            (14, 9, 30, None), // the same action
            (14, 10, 0, None), // another NULL hands back to it
            (14, 11, 0, None), // the same action
        ];
        let expected: &[usize] = if every {
            &[1, 2, 2, 3, 3]
        } else {
            &[1, 1, 1, 1, 1]
        };
        assert_eq!(counted(every, nulls, steps).await, expected, "{every}");
    }
}

/// Effective_Period is Monday 14 September alone. Tuesday is outside it and
/// writes nothing; the clock set back to Monday re-enters it, which writes
/// once under either setting, the new action included.
#[tokio::test]
async fn leaving_and_reentering_the_period_writes_once_on_the_way_in() {
    let monday_only = |schedule: &mut ScheduleObject| {
        schedule
            .set_effective_period(BACnetDateRange {
                start_date: monday_14(),
                end_date: monday_14(),
            })
            .unwrap();
    };
    for every in [false, true] {
        let steps: &[Step] = &[
            (14, 8, 30, None), // 21.0
            (15, 8, 30, None), // outside the period
            (14, 8, 31, None), // back in
            (14, 8, 32, None), // the same action
        ];
        assert_eq!(
            counted(every, monday_only, steps).await,
            [1, 1, 2, 2],
            "{every}"
        );
    }
}

/// The 12:00 entry comes into effect while the Schedule is out of service;
/// back in service, it is a new action, written under TRUE only, the value
/// being the one already written.
#[tokio::test]
async fn an_entry_that_came_in_out_of_service_reaches_the_target_under_true_only() {
    for every in [false, true] {
        let steps: &[Step] = &[
            (14, 8, 30, None),                                 // 21.0
            (14, 12, 0, Some(|db| out_of_service(db, true))),  // no calculation
            (14, 12, 1, Some(|db| out_of_service(db, false))), // the 12:00 entry
            (14, 12, 2, None),                                 // the same action
        ];
        let expected: &[usize] = if every { &[1, 1, 2, 2] } else { &[1, 1, 1, 1] };
        assert_eq!(counted(every, |_| {}, steps).await, expected, "{every}");
    }
}
